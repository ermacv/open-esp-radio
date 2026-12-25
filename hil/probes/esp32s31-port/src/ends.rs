//! What the engine is lent at each section beside the port: a network that sends what the host asked
//! for and reads what came, a policy of one rate, which counts the chains, and what is told.

use core::{num::NonZeroU8, task::Context};

use oer_hil_services_wifi_port::{self as service, Received, Settled};
use oer_portable_memory_dma::arena::Loan;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, KeyWritten, PortRate, Protection, Received as Heard, RetryPlan,
    RetryStage, RxMetadata, Signal,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        ClientEvent, CopyPermit, EmptyKeyRoom, EthernetSpan, FrameOf, LendPermit, Peer, Rates,
        Room, Told, Turn,
    },
    events::DataEvent,
    network::{Answer, Grant, More, Receives, Sends},
    plane::{AggregateRates, PpduPlan, RateLesson},
    queues::{QueueId, QueueSet},
};
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::{qos::WmmUserPriority, sequence::SequenceNumber};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::TxRoom;

use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room as Lendable;

use crate::memory::{BUFFERS, Caps, Lent as Home, ProbePort, RX_BYTES, TX_BYTES};
use crate::role::{LENT, MSDU, PEERS};

/// A buffer as the port lends it.
type Buffer = Lendable<TxRoom<BUFFERS, TX_BYTES>, BUFFERS>;
/// The one priority of the frames.
pub(crate) const PRIORITY: WmmUserPriority = WmmUserPriority::UP0;
/// An Ethernet header's octets.
const ETHERNET: usize = 14;

/// What a section is lent.
pub(crate) type Lent<'t, 'e, 'p, 'id> =
    Turn<'t, ProbePort<'e, 'p, 'id>, Net, Steady<'id>, Losses, Controller, NoBackoff>;

/// Everybody beside the port and the engine.
pub(crate) struct Ends<'id> {
    pub(crate) net: Net,
    pub(crate) rates: Steady<'id>,
    pub(crate) losses: Losses,
    pub(crate) told: Controller,
    draws: NoBackoff,
}

impl<'id> Ends<'id> {
    pub(crate) fn new(own: [u8; 6], rate: PortRate<'id, Caps>, key: EmptyKeyRoom) -> Self {
        Self {
            net: Net::new(own),
            rates: Steady {
                rate,
                ends_before: 0,
                chains: 0,
                seen: 0,
                settled: Settled::default(),
            },
            losses: Losses(0),
            told: Controller::Home(key),
            draws: NoBackoff,
        }
    }

    /// A section's turn over `port`.
    pub(crate) const fn turn<'t, 'e, 'p>(
        &'t mut self,
        port: &'t mut ProbePort<'e, 'p, 'id>,
        now: Instant,
    ) -> Lent<'t, 'e, 'p, 'id> {
        Turn {
            port,
            network: &mut self.net,
            rates: &mut self.rates,
            events: &mut self.losses,
            told: &mut self.told,
            draws: &mut self.draws,
            now,
        }
    }
}

/// A peer of the network's.
#[derive(Clone, Copy)]
enum Correspondent {
    Absent,
    /// It is linked.
    Linked {
        address: [u8; 6],
        /// The frames that wait for it, and the number of the next.
        waiting: u16,
        next: u16,
    },
}

/// The network, on the engine's own task: it answers a grant as it comes and keeps no received
/// frame.
pub(crate) struct Net {
    own: [u8; 6],
    peers: [Correspondent; service::PEERS],
    raised: QueueSet<PEERS>,
    answers: heapless::Deque<Answer<Buffer, PEERS, MSDU>, LENT>,
    pub(crate) received: Received,
}

/// The Ethernet header of a frame.
fn header(destination: [u8; 6], source: [u8; 6]) -> impl Iterator<Item = u8> {
    destination
        .into_iter()
        .chain(source)
        .chain(service::ETHERTYPE)
}

impl Net {
    const fn new(own: [u8; 6]) -> Self {
        Self {
            own,
            peers: [Correspondent::Absent; service::PEERS],
            raised: QueueSet::EMPTY,
            answers: heapless::Deque::new(),
            received: Received {
                from: [service::FromPeer {
                    whole: 0,
                    mismatched: 0,
                    last: None,
                }; service::PEERS],
                lent: 0,
                copied: 0,
                earlier_key: 0,
                refused: 0,
                needs_stop: false,
            },
        }
    }

    /// `frames` frames wait for `peer`, numbered from `first`.
    pub(crate) fn offer(&mut self, peer: Peer<PEERS>, first: u16, frames: u16) {
        if let Some(Correspondent::Linked { waiting, next, .. }) =
            self.peers.get_mut(usize::from(peer.to_u8()))
        {
            *waiting = frames;
            *next = first;
            self.raised.insert(QueueId::new(peer, PRIORITY));
        }
    }

    /// The address of `peer`, while it is linked.
    pub(crate) fn address(&self, peer: Peer<PEERS>) -> Option<[u8; 6]> {
        match self.peers.get(usize::from(peer.to_u8())) {
            Some(Correspondent::Linked { address, .. }) => Some(*address),
            Some(Correspondent::Absent) | None => None,
        }
    }

    /// Whether any peer is linked.
    pub(crate) fn any_linked(&self) -> bool {
        self.peers
            .iter()
            .any(|peer| matches!(peer, Correspondent::Linked { .. }))
    }

    /// Nothing waits any more.
    pub(crate) fn withdraw(&mut self) {
        for peer in &mut self.peers {
            if let Correspondent::Linked { waiting, .. } = peer {
                *waiting = 0;
            }
        }
    }

    /// A frame of `peer` came.
    fn read(&mut self, peer: Peer<PEERS>, frame: &[u8]) {
        let from = self.address(peer);
        let Some(of) = self.received.from.get_mut(usize::from(peer.to_u8())) else {
            return;
        };
        let payload = frame.get(ETHERNET..).unwrap_or(&[]);
        let number = match payload.first_chunk() {
            Some(number) => u16::from_le_bytes(*number),
            None => 0,
        };
        let sent = from.is_some_and(|address| {
            frame
                .iter()
                .copied()
                .take(ETHERNET)
                .eq(header(self.own, address))
        }) && payload == service::payload(number);
        if sent {
            of.whole = of.whole.saturating_add(1);
            of.last = Some(number);
        } else {
            of.mismatched = of.mismatched.saturating_add(1);
        }
    }
}

impl NetworkWake for Net {
    /// It raises on the engine's own task, before the task waits: nobody is to be woken.
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> NetworkReady {
        NetworkReady {
            sends: if self.raised == QueueSet::EMPTY && self.answers.is_empty() {
                Signal::Quiet
            } else {
                Signal::Raised
            },
            // There is always room.
            receives: Signal::Quiet,
        }
    }
}

impl Receives<Loan<Home, RX_BYTES>, PEERS> for Net {
    fn round_begins(&mut self) {}

    /// A frame is read as it comes, so neither room ever fills.
    fn room(&self, _peer: Peer<PEERS>) -> Room {
        Room::new(4, 8)
    }

    fn lent(
        &mut self,
        peer: Peer<PEERS>,
        _: LendPermit,
        unit: Loan<Home, RX_BYTES>,
        EthernetSpan { offset, length }: EthernetSpan,
    ) {
        self.received.lent = self.received.lent.saturating_add(1);
        let start = usize::from(offset);
        let frame = unit
            .bytes()
            .get(start..start.saturating_add(usize::from(length)))
            .unwrap_or(&[]);
        self.read(peer, frame);
    }

    fn copied(&mut self, peer: Peer<PEERS>, _: CopyPermit, frame: &[u8]) {
        self.received.copied = self.received.copied.saturating_add(1);
        self.read(peer, frame);
    }
}

impl Sends<Buffer, PEERS, MSDU> for Net {
    const GROUP_FRAMES: u8 = 0;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48) {
        if let Some(linked) = self.peers.get_mut(usize::from(peer.to_u8())) {
            *linked = Correspondent::Linked {
                address: station.octets(),
                waiting: 0,
                next: 0,
            };
        }
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        if let Some(left) = self.peers.get_mut(usize::from(peer.to_u8())) {
            *left = Correspondent::Absent;
        }
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        core::mem::replace(&mut self.raised, QueueSet::EMPTY)
    }

    fn grant(&mut self, mut grant: Grant<Buffer, PEERS, MSDU>) {
        let answer = match self.peers.get_mut(usize::from(grant.peer().to_u8())) {
            Some(Correspondent::Linked {
                address,
                waiting,
                next,
            }) if *waiting > 0 => {
                let octets = header(*address, self.own).chain(service::payload(*next));
                for (to, octet) in grant.frame().iter_mut().zip(octets) {
                    *to = octet;
                }
                *waiting = waiting.saturating_sub(1);
                *next = next.wrapping_add(1);
                let more = match *waiting {
                    0 => More::No,
                    _ => More::Yes,
                };
                grant.written(Length::constant::<{ service::PAYLOAD }>(), more)
            }
            Some(Correspondent::Linked { .. } | Correspondent::Absent) | None => grant.unused(),
        };
        // A place for each of the buffers that are out.
        let _full = self.answers.push_back(answer);
    }

    fn answer(&mut self) -> Option<Answer<Buffer, PEERS, MSDU>> {
        self.answers.pop_front()
    }
}

/// One rate, one transmission a frame, and the chains counted.
pub(crate) struct Steady<'id> {
    rate: PortRate<'id, Caps>,
    /// The handler's count of ends as the run began.
    ends_before: u32,
    /// The chains that settled in the run.
    chains: u32,
    /// The handler's count of ends before the section that runs.
    seen: u32,
    /// What settled since it was asked last.
    pub(crate) settled: Settled,
}

impl Steady<'_> {
    /// A run begins, the handler having counted `ends`.
    pub(crate) const fn begins(&mut self, ends: u32) {
        self.ends_before = ends;
        self.chains = 0;
        self.seen = ends;
    }

    /// A section begins, the handler having counted `ends`.
    pub(crate) const fn section(&mut self, ends: u32) {
        self.seen = ends;
    }
}

impl<'id> Rates<'id, Caps> for Steady<'id> {
    fn single<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> RetryPlan<PortRate<'id, Caps>> {
        RetryPlan::new(RetryStage {
            rate: self.rate,
            transmissions: NonZeroU8::MIN,
            protection: Protection::None,
        })
    }

    fn aggregate<const PEERS: usize>(
        &mut self,
        _plan: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'id, Caps>> {
        None
    }

    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        _peer: Peer<PEERS>,
        lesson: RateLesson<A, B, D>,
        _now: Instant,
    ) {
        self.chains = self.chains.wrapping_add(1);
        // The run's chains go one behind another from one hardware queue, and each has one end:
        // this one's was counted when as many ends were as there are chains.
        let settled = &mut self.settled;
        let way = if self.seen.wrapping_sub(self.ends_before) >= self.chains {
            &mut settled.by_interrupt
        } else {
            &mut settled.otherwise
        };
        *way = way.saturating_add(1);
        let end = match lesson {
            RateLesson::Single(outcome) if outcome.is_delivered() => &mut settled.acknowledged,
            RateLesson::Single(_) | RateLesson::Aggregate { .. } => &mut settled.unanswered,
        };
        *end = end.saturating_add(1);
    }
}

/// No backoff is drawn: one board sends at a time.
pub(crate) struct NoBackoff;

impl BackoffSource for NoBackoff {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// The frames that the engine told as lost.
pub(crate) struct Losses(pub(crate) u16);

impl EventSink<DataEvent> for Losses {
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::DataLost(_) | DataEvent::MsduRefused(_) => {
                self.0 = self.0.saturating_add(1);
            }
            DataEvent::AggregateSettled(_) => {}
        }
    }
}

/// The controller's end: where the place in which a key crosses to the engine is.
pub(crate) enum Controller {
    /// Here, empty.
    Home(EmptyKeyRoom),
    /// With the engine, a key in it that waits to be written.
    Away,
}

impl Controller {
    /// The place, for a key: the engine gives it back once the key is written.
    pub(crate) fn key_place(&mut self) -> Result<EmptyKeyRoom, service::Refusal> {
        match core::mem::replace(self, Self::Away) {
            Self::Home(room) => Ok(room),
            Self::Away => Err(service::Refusal::KeyWaits),
        }
    }
}

impl<'id> Told<'id> for Controller {
    fn gate_closed(&mut self) {}
    fn key_ended<const PEERS: usize>(&mut self, _peer: Peer<PEERS>, _end: KeyWritten) {}
    fn key_room<const PEERS: usize>(&mut self, _peer: Peer<PEERS>, room: EmptyKeyRoom) {
        *self = Self::Home(room);
    }
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        _of: FrameOf<PEERS>,
        _frame: &Heard<'_, M>,
    ) {
    }
    fn client<const PEERS: usize>(&mut self, _event: ClientEvent<PEERS>) {}
    fn tid_named<const PEERS: usize>(
        &mut self,
        _peer: Peer<PEERS>,
        _tid: WmmUserPriority,
        _number: SequenceNumber,
    ) {
    }
}
