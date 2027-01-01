#![forbid(unsafe_code)]

//! One shared medium with several peers (see the crate's README).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, EthernetFrameView, FramePort, FrameSource, Lent, More, PortWakes, Priority,
    Slot, Way,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::arp::{self, Arp, Operation};
use oer_protocols_network_wire::ip::Dscp;

/// One peer's rate and addresses.
#[derive(Clone, Copy, Debug)]
pub struct PeerSpec {
    pub hardware: Eui48,
    pub address: Ipv4Address,
    /// The cost of any frame.
    pub overhead: Duration,
    /// The cost of each octet.
    pub octet: Duration,
}

#[derive(Debug)]
struct Peer {
    spec: PeerSpec,
    /// The frames it had.
    carried: u64,
}

#[derive(Debug)]
struct Flight {
    to: Eui48,
    ends_at: Instant,
}

#[derive(Debug)]
struct State {
    local: Eui48,
    address: Ipv4Address,
    peers: Vec<Peer>,
    /// The frames that went to no peer in particular.
    to_everyone: u64,
    flights: VecDeque<Flight>,
    now: Instant,
    busy_until: Instant,
    /// How many frames the port holds at once.
    depth: usize,
    refusals: u32,
    refused: u64,
    received: VecDeque<Vec<u8>>,
    /// How many frames landed whose buffers are not free yet: a batch of them is at once.
    landed: usize,
    /// Buffers that come free together: one, or a Block Ack's.
    batch: usize,
    /// Something waits, by the network's word, since a buffer was lent last.
    raised: Raised,
    waker: Option<Waker>,
    /// A peer fell asleep or woke since the last registration: what the
    /// policy may choose changed, as a link change would.
    changed: bool,
}

impl State {
    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }

    /// Whether it lends nothing yet, as [`Medium::refuse`] asked.
    fn is_out(&self) -> bool {
        self.refusals > 0 && !self.flights.is_empty()
    }

    /// The buffers that hold a frame: on the air, or landed and not free yet.
    fn held(&self) -> usize {
        self.flights.len().saturating_add(self.landed)
    }

    /// Whether a buffer holds no frame, and is lent.
    fn is_free(&self) -> bool {
        !self.is_out() && self.held() < self.depth
    }

    fn peer_of(&mut self, hardware: Eui48) -> Option<&mut Peer> {
        self.peers
            .iter_mut()
            .find(|peer| peer.spec.hardware == hardware)
    }

    /// What `frame` costs, one to everyone at the slowest peer's rate.
    fn cost(&mut self, to: Eui48, frame: &[u8]) -> Duration {
        let slowest = self
            .peers
            .iter()
            .map(|peer| peer.spec)
            .max_by_key(|spec| spec.octet);
        let spec = self.peer_of(to).map(|peer| peer.spec).or(slowest);
        spec.map_or(Duration::from_micros(1), |spec| {
            let octets = u64::try_from(frame.len()).unwrap_or(u64::MAX);
            spec.overhead
                .saturating_add(spec.octet.saturating_mul(octets))
        })
    }

    /// Answer an ARP request for a peer's address, as that peer.
    fn answer(&mut self, payload: &[u8]) {
        let Some(request) = Arp::parse(payload).ok().flatten() else {
            return;
        };
        if request.operation != Operation::Request {
            return;
        }
        let peer = self
            .peers
            .iter()
            .find(|peer| peer.spec.address == request.target_protocol);
        let Some(peer) = peer.map(|peer| peer.spec) else {
            return;
        };
        let header = EthernetHeader {
            destination: self.local,
            source: peer.hardware,
            ether_type: EtherType::ARP,
        };
        let mut packet = [0; arp::PACKET_LEN];
        let reply = Arp {
            operation: Operation::Reply,
            sender_hardware: peer.hardware,
            sender_protocol: peer.address,
            target_hardware: self.local,
            target_protocol: self.address,
        };
        if reply.write(&mut packet).is_ok() {
            let mut frame = header.to_bytes().to_vec();
            frame.extend_from_slice(&packet);
            self.received.push_back(frame);
        }
    }

    fn fly(&mut self, frame: &[u8]) {
        let header = EthernetHeader::parse(frame).ok();
        if let Some((header, payload)) = &header
            && header.ether_type == EtherType::ARP
        {
            self.answer(payload);
        }
        let to = header.map_or(Eui48::BROADCAST, |(header, _)| header.destination);
        let start = self.now.max(self.busy_until);
        let ends_at = start.saturating_add(self.cost(to, frame));
        self.busy_until = ends_at;
        self.flights.push_back(Flight { to, ends_at });
    }

    fn land(&mut self, flight: &Flight) {
        let carried = match self.peer_of(flight.to) {
            Some(peer) => &mut peer.carried,
            None => &mut self.to_everyone,
        };
        *carried = carried.saturating_add(1);
        self.landed = self.landed.saturating_add(1);
    }

    /// Free the buffers that landed once a batch of them did or the air is idle:
    /// whether any came free.
    fn frees(&mut self) -> bool {
        if self.landed == 0 || (self.landed < self.batch && !self.flights.is_empty()) {
            return false;
        }
        self.landed = 0;
        true
    }
}

/// The port and the radio's view of its peers. Clones are one medium.
#[derive(Clone, Debug)]
pub struct Medium(Rc<RefCell<State>>);

impl Medium {
    /// A medium for a station of `local` and `address`, with `depth` frames at
    /// the port at most.
    #[must_use]
    pub fn new(local: Eui48, address: Ipv4Address, depth: usize, peers: &[PeerSpec]) -> Self {
        Self(Rc::new(RefCell::new(State {
            local,
            address,
            peers: peers
                .iter()
                .map(|spec| Peer {
                    spec: *spec,
                    carried: 0,
                })
                .collect(),
            to_everyone: 0,
            flights: VecDeque::new(),
            now: Instant::from_micros(0),
            busy_until: Instant::from_micros(0),
            depth,
            refusals: 0,
            refused: 0,
            received: VecDeque::new(),
            landed: 0,
            batch: 1,
            raised: Raised::Nothing,
            waker: None,
            changed: false,
        })))
    }

    /// Move to `now`: frames that have ended land, and the port's waker hears.
    pub fn advance(&self, now: Instant) {
        let mut state = self.0.borrow_mut();
        state.now = now;
        while state
            .flights
            .front()
            .is_some_and(|flight| flight.ends_at <= state.now)
        {
            if let Some(flight) = state.flights.pop_front() {
                state.land(&flight);
                state.refusals = state.refusals.saturating_sub(1);
            }
        }
        if state.frees() {
            state.wake();
        }
    }

    /// From now on, the buffers of `frames` landed frames come free together,
    /// or fewer once the air is idle: a Block Ack's.
    pub fn batch(&self, frames: usize) {
        self.0.borrow_mut().batch = frames.max(1);
    }

    /// When the frame on the air ends.
    #[must_use]
    pub fn next_landing(&self) -> Option<Instant> {
        let state = self.0.borrow();
        let flight = state.flights.front()?;
        Some(flight.ends_at)
    }

    /// A peer fell asleep or woke: a registration hears it. The model's air does not depend on sleep.
    pub fn peer_changed(&self, peer: Eui48) {
        let mut state = self.0.borrow_mut();
        if state.peer_of(peer).is_none() {
            return;
        }
        state.changed = true;
        state.wake();
    }

    /// Frames that the port still holds.
    pub fn unsettled(&self) -> usize {
        self.0.borrow().held()
    }

    /// Have no buffer until `count` more frames landed, or none is on the air.
    pub fn refuse(&self, count: u32) {
        self.0.borrow_mut().refusals = count;
    }

    /// How many frames each peer had, in peer order.
    #[must_use]
    pub fn carried(&self) -> Vec<u64> {
        let state = self.0.borrow();
        state.peers.iter().map(|peer| peer.carried).collect()
    }

    /// How many frames went to everyone, or to nobody it knows.
    #[must_use]
    pub fn carried_to_everyone(&self) -> u64 {
        self.0.borrow().to_everyone
    }

    /// The times it had none so far.
    #[must_use]
    pub fn refused(&self) -> u64 {
        self.0.borrow().refused
    }
}

/// Whether the network said that something waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Raised {
    Nothing,
    Something,
}

/// The octets of a buffer: a whole Ethernet frame.
const BUFFER: usize = 1514;

impl FramePort for Medium {
    const STATIONS: usize = 0;
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.0.borrow_mut().raised = Raised::Something;
        Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let mut state = self.0.borrow_mut();
        if state.raised == Raised::Nothing {
            return Lent::None;
        }
        if state.is_out() {
            state.refused = state.refused.saturating_add(1);
            return Lent::None;
        }
        if !state.is_free() {
            return Lent::None;
        }
        state.raised = Raised::Nothing;
        let mut buffer = vec![0; BUFFER];
        if let Answer::Written { frame, more } = write(Asked::ANY, &mut Slot::new(&mut buffer)) {
            buffer.truncate(frame.octets());
            state.fly(&buffer);
            if more != More::NONE {
                state.raised = Raised::Something;
            }
        }
        Lent::One
    }
}

impl PortWakes for Medium {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.0.borrow_mut();
        state.waker = Some(cx.waker().clone());
        let changed = core::mem::take(&mut state.changed);
        let lends = state.raised == Raised::Something && state.is_free();
        if changed || !state.received.is_empty() || lends {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl FrameSource for Medium {
    const BRINGER: oer_protocols_network_contracts_ethernet::Bringer =
        oer_protocols_network_contracts_ethernet::Bringer::TakesTheHart;
    /// The medium lends no buffer: each frame is its copy.
    type Held = oer_protocols_network_contracts_ethernet::NeverHeld;
    type CopyPlace = oer_protocols_network_contracts_ethernet::NoPlace;

    fn take_places(&mut self, _: impl FnMut() -> Option<Self::CopyPlace>) {}

    fn poll_home(&mut self, _: &mut Context<'_>, _: impl FnMut(Self::CopyPlace)) -> Poll<()> {
        Poll::Ready(())
    }

    fn take_frame(
        &mut self,
        read: impl FnOnce(
            EthernetFrameView<'_>,
            oer_protocols_network_contracts_ethernet::Holding,
        ) -> oer_protocols_network_contracts_ethernet::Keep,
    ) -> oer_protocols_network_contracts_ethernet::Taken<Self::Held> {
        use oer_protocols_network_contracts_ethernet::{CopyReason, Holding, Taken};
        let Some(frame) = self.0.borrow_mut().received.pop_front() else {
            return Taken::Empty;
        };
        if let Ok((header, payload)) = EthernetHeader::parse(&frame) {
            let _copied = read(
                EthernetFrameView {
                    destination: header.destination,
                    source: header.source,
                    ether_type: header.ether_type,
                    payload,
                },
                Holding::Copied(CopyReason::Format),
            );
        }
        Taken::Read
    }

    /// The model's medium is up from the start, at one epoch.
    fn link(&self) -> oer_protocols_network_contracts_ethernet::LinkSnapshot {
        oer_protocols_network_contracts_ethernet::LinkSnapshot {
            state: oer_protocols_network_contracts_ethernet::LinkState::Up,
            epoch: 1,
            changes: 0,
        }
    }
}
