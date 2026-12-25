//! What the engine is lent at each section beside the port: a network that sends what the host asked
//! for and reads what came, a policy of one rate, which counts the chains, and what is told.

use core::{num::NonZeroU8, task::Context};

use oer_hil_services_wifi_port::{self as service, Received, Settled};
use oer_portable_memory_dma::arena::Loan;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, KeyWritten, PortRate, Protection, Received as Heard, RetryPlan,
    RetryStage, RxHead, RxMetadata, Signal, VifRole,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        CopyPermit, EmptyKeyRoom, EthernetSpan, FrameOf, LendPermit, Peer, Rates, Room, Told, Turn,
    },
    events::DataEvent,
    network::{Answer, Grant, More, Receives, Sends},
    plane::{AggregateRates, PpduPlan, RateLesson},
    queues::{QueueId, QueueSet},
};
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::{
    element::{Element, ElementId},
    frame::ManagementSubtype,
    management::MANAGEMENT_HEADER_LEN,
    qos::WmmUserPriority,
    sequence::SequenceNumber,
    tsf::TimestampField,
};

use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room as Lendable;

use crate::memory::{BUFFERS, Caps, Lent as Home, PLACE, ProbePort, TxBuffer, Words};
use crate::radio::Identity;
use crate::role::{self, LENT, MSDU, PEERS};

/// A buffer as the port lends it.
type Buffer = Lendable<TxBuffer, BUFFERS>;
/// The one priority of the frames.
pub(crate) const PRIORITY: WmmUserPriority = WmmUserPriority::UP0;
/// The address of a group's frames.
const EVERYBODY: [u8; 6] = [0xff; 6];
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
    pub(crate) words: Crossings,
    draws: NoBackoff,
}

impl<'id> Ends<'id> {
    pub(crate) fn new(
        own: Identity,
        rate: PortRate<'id, Caps>,
        key: EmptyKeyRoom,
        words: Words,
    ) -> Self {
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
            told: Controller {
                key: Crossing::Home(key),
                probe_responses: 0,
                beacons: service::Beacons::NONE,
            },
            words: Crossings {
                #[cfg(any(feature = "access-point", feature = "both"))]
                bss: Crossing::Home(words.bss),
                #[cfg(any(feature = "access-point", feature = "both"))]
                bss_key: Crossing::Home(words.bss_key),
                #[cfg(not(feature = "access-point"))]
                group: Crossing::Home(words.group),
            },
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
    own: Identity,
    peers: [Correspondent; PEERS],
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
    const fn new(own: Identity) -> Self {
        Self {
            own,
            peers: [Correspondent::Absent; PEERS],
            raised: QueueSet::EMPTY,
            answers: heapless::Deque::new(),
            received: Received {
                from: [service::FromPeer {
                    whole: 0,
                    mismatched: 0,
                    last: None,
                }; service::PEERS],
                group: service::FromPeer {
                    whole: 0,
                    mismatched: 0,
                    last: None,
                },
                probe_responses: 0,
                beacons: service::Beacons::NONE,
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

    /// The access point's group, while it is linked.
    pub(crate) fn group(&self) -> Option<Peer<PEERS>> {
        let at = self.peers.iter().position(
            |peer| matches!(peer, Correspondent::Linked { address, .. } if *address == EVERYBODY),
        )?;
        Peer::new(u8::try_from(at).ok()?)
    }

    /// Whether nothing waits here for `peer`, nor on its way to the engine.
    pub(crate) fn is_drained(&self, peer: Peer<PEERS>) -> bool {
        let waits = match self.peers.get(usize::from(peer.to_u8())) {
            Some(Correspondent::Linked { waiting, .. }) => *waiting > 0,
            Some(Correspondent::Absent) | None => false,
        };
        !waits && self.answers.is_empty()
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
        let own = role::own(&self.own, peer.to_u8());
        let (of, destination) = if frame.starts_with(&EVERYBODY) {
            (&mut self.received.group, EVERYBODY)
        } else {
            match self.received.from.get_mut(usize::from(peer.to_u8())) {
                Some(of) => (of, own),
                None => return,
            }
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
                .eq(header(destination, address))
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

impl Receives<Loan<Home, PLACE>, PEERS> for Net {
    fn round_begins(&mut self) {}

    /// A frame is read as it comes, so neither room ever fills.
    fn room(&self, _peer: Peer<PEERS>) -> Room {
        Room::new(4, 8)
    }

    fn lent(
        &mut self,
        peer: Peer<PEERS>,
        _: LendPermit,
        unit: Loan<Home, PLACE>,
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
    const GROUP_FRAMES: u8 = 1;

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
        let own = role::own(&self.own, grant.peer().to_u8());
        let answer = match self.peers.get_mut(usize::from(grant.peer().to_u8())) {
            Some(Correspondent::Linked {
                address,
                waiting,
                next,
            }) if *waiting > 0 => {
                let octets = header(*address, own).chain(service::payload(*next));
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

    /// `ends` of those that the handler counted are of chains that nobody learns of: the group's, and
    /// a controller's frames.
    pub(crate) const fn apart(&mut self, ends: u32) {
        self.ends_before = self.ends_before.wrapping_add(ends);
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

/// The place `T` in which a word crosses to the engine.
pub(crate) enum Crossing<T> {
    /// Here, empty.
    Home(T),
    /// With the engine, a word in it.
    Away,
}

impl<T> Crossing<T> {
    /// The place, for a word: the engine gives it back once the word is taken.
    pub(crate) fn take(&mut self) -> Result<T, service::Refusal> {
        match core::mem::replace(self, Self::Away) {
            Self::Home(room) => Ok(room),
            Self::Away => Err(service::Refusal::KeyWaits),
        }
    }
}

/// The places of the words that go through the lanes.
pub(crate) struct Crossings {
    #[cfg(any(feature = "access-point", feature = "both"))]
    pub(crate) bss: Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyBssRoom<Caps>>,
    #[cfg(any(feature = "access-point", feature = "both"))]
    pub(crate) bss_key: Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyBssKeyRoom>,
    #[cfg(not(feature = "access-point"))]
    pub(crate) group: Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyGroupRoom>,
}

/// The Timestamp of a beacon of `octets`, in microseconds.
fn timestamp_of(octets: &[u8]) -> Option<u64> {
    let field = octets.get(MANAGEMENT_HEADER_LEN..)?.first_chunk()?;
    Some(TimestampField::from_bytes(*field).micros())
}

/// The network that a beacon or a Probe Response of `octets` names.
fn ssid_of(octets: &[u8]) -> Option<&[u8]> {
    /// What lies before the elements of either: its header and its fixed fields.
    const FIXED: usize = 36;
    let (first, _) = Element::split(octets.get(FIXED..)?)?;
    (first.id == ElementId::SSID).then_some(first.body)
}

/// The controller's end: where the place in which a pairwise key crosses is, and what it is told.
pub(crate) struct Controller {
    pub(crate) key: Crossing<EmptyKeyRoom>,
    /// The Probe Responses that the station's interface was given of the scenario's network.
    pub(crate) probe_responses: u16,
    /// Its beacons.
    pub(crate) beacons: service::Beacons,
}

impl<'id> Told<'id> for Controller {
    fn gate_closed(&mut self) {}
    fn key_ended<const PEERS: usize>(&mut self, _peer: Peer<PEERS>, _end: KeyWritten) {}
    fn key_room<const PEERS: usize>(&mut self, _peer: Peer<PEERS>, room: EmptyKeyRoom) {
        self.key = Crossing::Home(room);
    }
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        of: FrameOf<PEERS>,
        frame: &Heard<'_, M>,
    ) {
        let RxHead::Frame(header) = frame.head else {
            return;
        };
        if !matches!(of, FrameOf::Stranger(VifRole::Station))
            || !header.control.is_management_frame()
            || ssid_of(frame.bytes) != Some(service::SSID)
        {
            return;
        }
        match header.control.management_subtype() {
            ManagementSubtype::ProbeResponse => {
                self.probe_responses = self.probe_responses.saturating_add(1);
            }
            ManagementSubtype::Beacon => {
                if let Some(micros) = timestamp_of(frame.bytes) {
                    self.beacons.heard(micros);
                }
            }
            _ => {}
        }
    }
    fn stranger(&mut self, _: IndividualAddress) {}
    fn tid_named<const PEERS: usize>(
        &mut self,
        _peer: Peer<PEERS>,
        _tid: WmmUserPriority,
        _number: SequenceNumber,
    ) {
    }
}
