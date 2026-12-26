#![forbid(unsafe_code)]

//! One shared medium with several peers (see the crate's README).

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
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
use oer_protocols_network_wire::ip::{Dscp, Ipv4Header};
use oer_protocols_network_wire::transport::UdpHeader;

/// One peer's rate and addresses.
#[derive(Clone, Copy, Debug)]
pub struct PeerSpec {
    pub hardware: Eui48,
    pub address: Ipv4Address,
    /// The cost of any frame.
    pub overhead_micros: u32,
    /// The cost of each octet.
    pub micros_per_octet: u32,
    /// Extra attempts each frame takes, at full cost each.
    pub retries: u32,
}

/// What the air carried.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spent {
    pub air_micros: u64,
    pub frames: u64,
}

impl Spent {
    fn add(&mut self, air_micros: u32) {
        self.air_micros = self.air_micros.saturating_add(u64::from(air_micros));
        self.frames = self.frames.saturating_add(1);
    }

    /// What was spent since `earlier`.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Self {
        Self {
            air_micros: self.air_micros.saturating_sub(earlier.air_micros),
            frames: self.frames.saturating_sub(earlier.frames),
        }
    }
}

#[derive(Debug)]
struct Peer {
    spec: PeerSpec,
    spent: Spent,
}

#[derive(Debug)]
struct Flight {
    /// Its buffer.
    place: usize,
    ends_at: u64,
    cost: u32,
    peer: Option<usize>,
    port: Option<u16>,
}

#[derive(Debug)]
struct State {
    local: Eui48,
    address: Ipv4Address,
    peers: Vec<Peer>,
    broadcast: Spent,
    flows: BTreeMap<u16, Spent>,
    flights: VecDeque<Flight>,
    now: u64,
    busy_until: u64,
    /// Which buffers hold a frame, one for each frame the port holds at once.
    held: Vec<bool>,
    refusals: u32,
    refused: u64,
    received: VecDeque<Vec<u8>>,
    /// The buffers of frames that landed, until a batch of them is free at once.
    landing: Vec<usize>,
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

    /// A buffer that holds no frame.
    fn free(&self) -> Option<usize> {
        if self.is_out() {
            return None;
        }
        self.held.iter().position(|held| !*held)
    }

    fn peer_of(&self, hardware: Eui48) -> Option<usize> {
        self.peers
            .iter()
            .position(|peer| peer.spec.hardware == hardware)
    }

    /// A frame to everyone goes once, at the slowest peer's rate.
    fn slowest(&self) -> PeerSpec {
        let slowest = self
            .peers
            .iter()
            .map(|peer| peer.spec)
            .max_by_key(|spec| spec.micros_per_octet);
        slowest.unwrap_or(PeerSpec {
            hardware: Eui48::BROADCAST,
            address: Ipv4Address::UNSPECIFIED,
            overhead_micros: 1,
            micros_per_octet: 1,
            retries: 0,
        })
    }

    fn spec(&self, peer: Option<usize>) -> PeerSpec {
        let spec = peer.and_then(|peer| self.peers.get(peer));
        spec.map_or_else(
            || PeerSpec {
                retries: 0,
                ..self.slowest()
            },
            |peer| peer.spec,
        )
    }

    /// What one attempt at `per_octet` costs.
    fn attempt(spec: &PeerSpec, per_octet: u32, length: usize) -> u32 {
        let octets = u32::try_from(length).unwrap_or(u32::MAX);
        spec.overhead_micros
            .saturating_add(octets.saturating_mul(per_octet))
    }

    /// What a frame really costs, its retries included.
    fn cost(&self, peer: Option<usize>, length: usize) -> u32 {
        let spec = self.spec(peer);
        Self::attempt(&spec, spec.micros_per_octet, length)
            .saturating_mul(spec.retries.saturating_add(1))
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

    /// The source port of a UDP frame: its flow.
    fn port_of(frame: &[u8]) -> Option<u16> {
        let (_, payload) = EthernetHeader::parse(frame).ok()?;
        let packet = Ipv4Header::parse(payload).ok()?;
        let (header, _) = UdpHeader::parse(packet.payload()).ok()?;
        Some(header.ports.source)
    }

    fn fly(&mut self, place: usize, frame: &[u8]) {
        let header = EthernetHeader::parse(frame).ok();
        let destination = header.as_ref().map(|(header, _)| header.destination);
        let peer = destination
            .filter(|hardware| *hardware != Eui48::BROADCAST)
            .and_then(|hardware| self.peer_of(hardware));
        if let Some((header, payload)) = header
            && header.ether_type == EtherType::ARP
        {
            self.answer(payload);
        }
        let cost = self.cost(peer, frame.len());
        let start = self.now.max(self.busy_until);
        let ends_at = start.saturating_add(u64::from(cost));
        self.busy_until = ends_at;
        if let Some(held) = self.held.get_mut(place) {
            *held = true;
        }
        self.flights.push_back(Flight {
            place,
            ends_at,
            cost,
            peer,
            port: Self::port_of(frame),
        });
    }

    fn land(&mut self, flight: Flight) {
        match flight.peer.and_then(|peer| self.peers.get_mut(peer)) {
            Some(peer) => peer.spent.add(flight.cost),
            None => self.broadcast.add(flight.cost),
        }
        if let Some(port) = flight.port {
            self.flows.entry(port).or_default().add(flight.cost);
        }
        self.landing.push(flight.place);
    }

    /// Free the buffers that landed once a batch of them did or the air is idle:
    /// whether any came free.
    fn frees(&mut self) -> bool {
        if self.landing.is_empty() || (self.landing.len() < self.batch && !self.flights.is_empty())
        {
            return false;
        }
        for place in self.landing.drain(..) {
            if let Some(held) = self.held.get_mut(place) {
                *held = false;
            }
        }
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
                    spent: Spent::default(),
                })
                .collect(),
            broadcast: Spent::default(),
            flows: BTreeMap::new(),
            flights: VecDeque::new(),
            now: 0,
            busy_until: 0,
            held: vec![false; depth],
            refusals: 0,
            refused: 0,
            received: VecDeque::new(),
            landing: Vec::new(),
            batch: 1,
            raised: Raised::Nothing,
            waker: None,
            changed: false,
        })))
    }

    /// Move to `now`: frames that have ended land, and the port's waker hears.
    pub fn advance(&self, now: Instant) {
        let mut state = self.0.borrow_mut();
        state.now = now.as_micros();
        while state
            .flights
            .front()
            .is_some_and(|flight| flight.ends_at <= state.now)
        {
            if let Some(flight) = state.flights.pop_front() {
                state.land(flight);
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
        Some(Instant::from_micros(flight.ends_at))
    }

    /// A peer fell asleep or woke: a registration hears it. The model's air does not depend on sleep.
    pub fn peer_changed(&self, peer: usize) {
        let mut state = self.0.borrow_mut();
        if state.peers.get(peer).is_none() {
            return;
        }
        state.changed = true;
        state.wake();
    }

    /// Frames that the port still holds.
    pub fn unsettled(&self) -> usize {
        self.0.borrow().held.iter().filter(|held| **held).count()
    }

    /// Have no buffer until `count` more frames landed, or none is on the air.
    pub fn refuse(&self, count: u32) {
        self.0.borrow_mut().refusals = count;
    }

    /// What each peer's frames spent, in peer order.
    #[must_use]
    pub fn spent(&self) -> Vec<Spent> {
        let state = self.0.borrow();
        state.peers.iter().map(|peer| peer.spent).collect()
    }

    /// What frames to everyone spent.
    #[must_use]
    pub fn spent_on_everyone(&self) -> Spent {
        self.0.borrow().broadcast
    }

    /// What the frames of a source port spent.
    #[must_use]
    pub fn spent_by_flow(&self, port: u16) -> Spent {
        let state = self.0.borrow();
        state.flows.get(&port).copied().unwrap_or_default()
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
        let Some(place) = state.free() else {
            return Lent::None;
        };
        state.raised = Raised::Nothing;
        let mut buffer = vec![0; BUFFER];
        if let Answer::Written { frame, more } =
            write(Asked::ANY, &mut Slot::new(&mut buffer, None))
        {
            buffer.truncate(frame.octets());
            state.fly(place, &buffer);
            if more == More::Yes {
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
        let lends = state.raised == Raised::Something && state.free().is_some();
        if changed || !state.received.is_empty() || lends {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl FrameSource for Medium {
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
        }
    }
}
