//! What the engine is lent at each section beside the port: a network that sends what the host asked
//! for and reads what came, and what is told; and the rate controller of its links, of one rate, which
//! counts the chains.

use core::{
    cell::Cell,
    mem::MaybeUninit,
    num::{NonZeroU8, NonZeroU16},
    task::Context,
};

use oer_hil_services_wifi_port::{self as service, Forwarded, Queues, Received, Settled};
use oer_portable_memory_dma::arena::Loan;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateOutcome, BackoffDraw, BackoffSource, BlockAckSnr, LinkMetric, PhyRate, RateSupport,
    Received as Heard, RetryPlan, RetryStage, RxEvidence, RxHead, Signal, SignalMetadata, VifRole,
    Width,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{CopyPermit, EmptyKeyRoom, FrameOf, LendPermit, Peer, Readers, Room, Told, Turn},
    events::{AloneEnd, DataEvent},
    heard::{Heard as HeardUnit, Shares, Stranger, UnitDesk, UnitTicket},
    lent::LentData,
    network::{Answer, Grant, More, Receives, Sends},
    queues::{QueueId, QueueSet},
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{
    BlockAckTally, MpduOutcome, RateControl, RatePeer, SoundingReport,
};
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::block_ack::{
    BlockAckAction,
    frame::{BlockAckWindow, BufferSize},
    parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::power::Snr;
use oer_protocols_ieee80211_wire::status::StatusCode;
use oer_protocols_ieee80211_wire::{
    data::MsduParts,
    element::{Element, ElementId},
    frame::ManagementSubtype,
    management::MANAGEMENT_HEADER_LEN,
    phy::{HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth},
    qos::WmmUserPriority,
    tsf::TimestampField,
};

use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room as Lendable;

use crate::memory::{BUFFERS, Lent as Home, PLACE, ProbePort, STAGING, TxBuffer, Words};
use crate::radio::Identity;
use crate::role::{self, LENT, MSDU, PEERS};

/// A buffer as the port lends it.
type Buffer = Lendable<TxBuffer, BUFFERS>;
/// The one priority of the frames.
pub(crate) const PRIORITY: WmmUserPriority = WmmUserPriority::UP0;
/// A measure: of each kind of pass the cycles and the count: ends, units, both, answers alone, else; then
/// what is beside the engine, and the polls.
pub(crate) static KINDS: [[core::sync::atomic::AtomicU32; 2]; 7] =
    [const { [const { core::sync::atomic::AtomicU32::new(0) }; 2] }; 7];
pub(crate) fn clock() -> u32 {
    oer_portable_machine_riscv::cycle32().count()
}
pub(crate) fn kind(at: usize, since: u32) {
    use core::sync::atomic::Ordering::SeqCst;
    KINDS[at][0].fetch_add(clock().wrapping_sub(since), SeqCst);
    KINDS[at][1].fetch_add(1, SeqCst);
}
/// The priority of a frame of `category`.
pub(crate) const fn priority_of(category: service::Category) -> WmmUserPriority {
    match category {
        service::Category::BestEffort => PRIORITY,
        service::Category::Background => WmmUserPriority::UP1,
        service::Category::Video => WmmUserPriority::UP5,
        service::Category::Voice => WmmUserPriority::UP6,
    }
}
/// The address of a group's frames.
const EVERYBODY: [u8; 6] = [0xff; 6];
/// An Ethernet header's octets.
const ETHERNET: usize = 14;

/// What a section is lent.
pub(crate) type Lent<'t, 'e, 'p, 'id> =
    Turn<'t, ProbePort<'e, 'p, 'id>, (Net, Losses, Controller, Draws)>;

/// Everybody beside the port and the engine, in one place for the program's life: each installation finds
/// them as the first did ([`Self::anew`]).
pub(crate) struct Ends {
    pub(crate) net: &'static mut Net,
    /// What every link's controller goes by.
    pub(crate) rates: &'static Steady,
    pub(crate) losses: Losses,
    pub(crate) told: Controller,
    /// The places in which words cross to an engine.
    pub(crate) words: Crossings,
    draws: Draws,
}

impl Ends {
    /// They, made in their place, where they stay.
    pub(crate) fn place<'p>(
        into: &'p mut MaybeUninit<Self>,
        own: Identity,
        (room, key): (&'static mut MaybeUninit<(Net, Steady)>, EmptyKeyRoom),
        words: Words,
    ) -> &'p mut Self {
        let (net, rates) = room.write((Net::new(own), Steady::new()));
        into.write(Self {
            net,
            rates,
            losses: Losses {
                lost: 0,
                steady: rates,
            },
            told: Controller {
                desk: desk(),
                key: Crossing::Home(key),
                probe_responses: 0,
                beacons: service::Beacons::NONE,
                granted: Granted::Waits,
            },
            words: Crossings {
                #[cfg(any(feature = "access-point", feature = "both"))]
                bss: Crossing::Home(words.bss),
                #[cfg(any(feature = "access-point", feature = "both"))]
                bss_key: Crossing::Home(words.bss_key),
                #[cfg(not(feature = "access-point"))]
                group: Crossing::Home(words.group),
            },
            draws: Draws::of(own),
        })
    }

    /// An installation of the board `own` begins, with no count of the last one's. The places of the words
    /// and the tickets of what was lent came home as that one ended.
    pub(crate) fn anew(&mut self, own: Identity) {
        self.rates.anew();
        self.losses.lost = 0;
        self.told.probe_responses = 0;
        self.told.beacons = service::Beacons::NONE;
        self.told.granted = Granted::Waits;
        self.draws = Draws::of(own);
    }

    /// A section's turn over `port`.
    pub(crate) const fn turn<'t, 'e, 'p, 'id>(
        &'t mut self,
        port: &'t mut ProbePort<'e, 'p, 'id>,
        now: Instant,
    ) -> Lent<'t, 'e, 'p, 'id> {
        Turn {
            port,
            network: self.net,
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
    forwarding: Forwarding,
    /// The queues by which frames go.
    over: Queues,
    pub(crate) received: Received,
}

/// The received units that the network holds at the most, of one peer: with the other's, fewer than
/// the staging places that the receive window leaves.
const HELD: usize = 2;

/// Whether the frames of the first two peers go on to each other.
enum Forwarding {
    Off,
    On([OneWay; 2]),
}

/// The frames of one of the two that wait for the other's grants.
struct OneWay {
    waiting: heapless::Deque<LentData<Loan<Home, PLACE>, PEERS>, HELD>,
    counts: Forwarded,
}

impl OneWay {
    const fn new() -> Self {
        Self {
            waiting: heapless::Deque::new(),
            counts: Forwarded {
                came: 0,
                exchanged: 0,
                copied: 0,
                dropped: 0,
            },
        }
    }

    /// Answer the grant for the other peer, at `address`, with the oldest frame here, out of the
    /// buffer it came in where that can be.
    fn forward(
        &mut self,
        mut grant: Grant<Buffer, PEERS, MSDU>,
        (address, own): ([u8; 6], [u8; 6]),
    ) -> Answer<Buffer, PEERS, MSDU> {
        let Some(data) = self.waiting.pop_front() else {
            return grant.unused();
        };
        // What is left goes home: its place, and the buffer that the grant had.
        let payload = match grant.forward(data) {
            Ok((payload, _left)) => {
                self.counts.exchanged = self.counts.exchanged.saturating_add(1);
                payload
            }
            Err(data) => {
                self.counts.copied = self.counts.copied.saturating_add(1);
                let payload = data.msdus().next().map_or(&[][..], |msdu| msdu.payload);
                let room = grant.frame().get_mut(ETHERNET..).unwrap_or_default();
                Length::clamped(oer_portable_values_bounded::copy(room, payload))
            }
        };
        for (to, octet) in grant.frame().iter_mut().zip(header(address, own)) {
            *to = octet;
        }
        let more = match self.waiting.is_empty() {
            true => More::No,
            false => More::Yes,
        };
        grant.written(payload, more)
    }
}

/// The peer that frames of `peer` go on to, with whose they are, both numbers of two.
fn other(peer: Peer<PEERS>) -> Option<(usize, usize)> {
    match peer.to_u8() {
        0 => Some((0, 1)),
        1 => Some((1, 0)),
        _ => None,
    }
}

/// The address of `peer` among `peers`, while it is linked.
fn address_of(peers: &[Correspondent; PEERS], peer: Peer<PEERS>) -> Option<[u8; 6]> {
    match peers.get(usize::from(peer.to_u8())) {
        Some(Correspondent::Linked { address, .. }) => Some(*address),
        Some(Correspondent::Absent) | None => None,
    }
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
            forwarding: Forwarding::Off,
            over: Queues::One,
            received: Received {
                from: [service::FromPeer {
                    whole: 0,
                    mismatched: 0,
                    last: None,
                    behind: 0,
                }; service::PEERS],
                group: service::FromPeer {
                    whole: 0,
                    mismatched: 0,
                    last: None,
                    behind: 0,
                },
                probe_responses: 0,
                beacons: service::Beacons::NONE,
                lent: 0,
                copied: 0,
                earlier_key: 0,
                refused: 0,
                taken_back: service::TakenBack {
                    timed_out: 0,
                    edge_missed: 0,
                    gate_closed: 0,
                    rts_unnamed: 0,
                },
                needs_stop: false,
            },
        }
    }

    /// `frames` frames of `priority` wait for `peer`, numbered from `first`.
    pub(crate) fn offer(
        &mut self,
        (peer, priority): (Peer<PEERS>, WmmUserPriority),
        first: u16,
        frames: u16,
    ) {
        if let Some(Correspondent::Linked { waiting, next, .. }) =
            self.peers.get_mut(usize::from(peer.to_u8()))
        {
            *waiting = frames;
            *next = first;
            self.raised.insert(QueueId::new(peer, priority));
        }
    }

    /// The address of `peer`, while it is linked.
    pub(crate) fn address(&self, peer: Peer<PEERS>) -> Option<[u8; 6]> {
        address_of(&self.peers, peer)
    }

    /// The access point's group, while it is linked.
    pub(crate) fn group(&self) -> Option<Peer<PEERS>> {
        let at = self.peers.iter().position(
            |peer| matches!(peer, Correspondent::Linked { address, .. } if *address == EVERYBODY),
        )?;
        Peer::new(u8::try_from(at).ok()?)
    }

    /// The priority of a frame that is forwarded to `peer`.
    pub(crate) fn priority(&self, peer: Peer<PEERS>) -> WmmUserPriority {
        match (self.over, peer.to_u8()) {
            (Queues::Two, 0) => WmmUserPriority::UP6,
            (Queues::Two, _) => WmmUserPriority::UP5,
            (Queues::One, _) => PRIORITY,
        }
    }

    /// Frames of the first two peers go on to each other from now on, by the queues of `over`.
    pub(crate) fn relay(&mut self, over: Queues) {
        self.over = over;
        self.forwarding = Forwarding::On([const { OneWay::new() }; 2]);
    }

    /// What was forwarded, once none waits here nor on its way to the engine; it ends then.
    pub(crate) fn relayed(&mut self) -> Option<[Forwarded; 2]> {
        let Forwarding::On(ways) = &self.forwarding else {
            return None;
        };
        if !self.answers.is_empty() || ways.iter().any(|way| !way.waiting.is_empty()) {
            return None;
        }
        let counts = ways.each_ref().map(|way| way.counts);
        self.forwarding = Forwarding::Off;
        self.over = Queues::One;
        Some(counts)
    }

    /// Whether it forwards.
    pub(crate) const fn relays(&self) -> bool {
        matches!(self.forwarding, Forwarding::On(_))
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
        // The units that waited go home.
        self.forwarding = Forwarding::Off;
        self.over = Queues::One;
    }

    /// A frame of `peer` came.
    fn read(&mut self, peer: Peer<PEERS>, msdu: MsduParts<'_>) {
        let from = self.address(peer);
        let own = role::own(&self.own, peer.to_u8()).get().octets();
        let to = msdu.destination.octets();
        let (of, destination) = if to == EVERYBODY {
            (&mut self.received.group, EVERYBODY)
        } else {
            match self.received.from.get_mut(usize::from(peer.to_u8())) {
                Some(of) => (of, own),
                None => return,
            }
        };
        let number = match msdu.payload.first_chunk() {
            Some(number) => u16::from_le_bytes(*number),
            None => 0,
        };
        let sent = to == destination
            && from == Some(msdu.source.octets())
            && msdu.ether_type.value().to_be_bytes() == service::ETHERTYPE
            && msdu.payload == service::payload(number);
        if sent {
            of.whole = of.whole.saturating_add(1);
            if of.last.is_some_and(|last| number <= last) {
                of.behind = of.behind.saturating_add(1);
            }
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

    /// A frame is read as it comes, so neither room ever fills. One that is forwarded waits in the
    /// buffer it came in.
    fn room(&self, peer: Peer<PEERS>) -> Room {
        let held = match (&self.forwarding, other(peer)) {
            (Forwarding::On(ways), Some((from, _))) => {
                ways.get(from).map_or(0, |way| way.waiting.len())
            }
            (Forwarding::On(_) | Forwarding::Off, _) => return Room::new(4, 8),
        };
        Room::new(u8::try_from(HELD.saturating_sub(held)).unwrap_or(0), 8)
    }

    fn lent(&mut self, _: LendPermit, data: LentData<Loan<Home, PLACE>, PEERS>) {
        let peer = data.peer();
        if let (Forwarding::On(ways), Some((from, to))) = (&mut self.forwarding, other(peer)) {
            let Some(way) = ways.get_mut(from) else {
                return;
            };
            way.counts.came = way.counts.came.saturating_add(1);
            match way.waiting.push_back(data) {
                Ok(()) => {
                    if let Ok(to) = role::numbered(u8::try_from(to).unwrap_or(u8::MAX)) {
                        self.raised.insert(QueueId::new(to, self.priority(to)));
                    }
                }
                Err(_) => way.counts.dropped = way.counts.dropped.saturating_add(1),
            }
            return;
        }
        self.received.lent = self.received.lent.saturating_add(1);
        for msdu in data.msdus() {
            self.read(peer, msdu);
        }
    }

    /// While frames are forwarded one is copied where [`HELD`] of its peer's wait: it goes no further.
    fn copied(&mut self, peer: Peer<PEERS>, _: CopyPermit, msdu: MsduParts<'_>) {
        if let (Forwarding::On(ways), Some((from, _))) = (&mut self.forwarding, other(peer)) {
            if let Some(way) = ways.get_mut(from) {
                way.counts.came = way.counts.came.saturating_add(1);
                way.counts.dropped = way.counts.dropped.saturating_add(1);
            }
            return;
        }
        self.received.copied = self.received.copied.saturating_add(1);
        self.read(peer, msdu);
    }
}

impl Sends<Buffer, PEERS, MSDU> for Net {
    const BUFFERS: usize = LENT;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, _sleeps: Duration) {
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
        let own = role::own(&self.own, grant.peer().to_u8()).get().octets();
        if let (Forwarding::On(ways), Some((_, from)), Some(address)) = (
            &mut self.forwarding,
            other(grant.peer()),
            address_of(&self.peers, grant.peer()),
        ) {
            let answer = match ways.get_mut(from) {
                Some(way) => way.forward(grant, (address, own)),
                None => grant.unused(),
            };
            let _full = self.answers.push_back(answer);
            return;
        }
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

/// One rate, the attempts of a frame, and the chains counted: of every link's controller together.
///
/// It is shared by what lies on one task, the engine's links and this probe's run.
pub(crate) struct Steady {
    /// The rate that the frames go at.
    pub(crate) at: Cell<service::Rate>,
    pub(crate) attempts: Cell<NonZeroU8>,
    /// The handler's count of ends as the run began.
    ends_before: Cell<u32>,
    /// The chains that settled in the run.
    chains: Cell<u32>,
    /// The handler's count of ends before the section that runs.
    seen: Cell<u32>,
    /// What settled since it was asked last.
    pub(crate) settled: Cell<Settled>,
}

impl Steady {
    fn new() -> Self {
        Self {
            at: Cell::new(service::Rate::default()),
            attempts: Cell::new(NonZeroU8::MIN),
            ends_before: Cell::new(0),
            chains: Cell::new(0),
            seen: Cell::new(0),
            settled: Cell::new(Settled::default()),
        }
    }

    /// All as it is at first.
    fn anew(&self) {
        self.at.set(service::Rate::default());
        self.attempts.set(NonZeroU8::MIN);
        self.begins(0);
        self.settled.set(Settled::default());
    }

    /// A run begins, the handler having counted `ends`.
    pub(crate) fn begins(&self, ends: u32) {
        self.ends_before.set(ends);
        self.chains.set(0);
        self.seen.set(ends);
    }

    /// `ends` of those that the handler counted are of chains that nobody learns of: the group's, and
    /// a controller's frames.
    pub(crate) fn apart(&self, ends: u32) {
        self.ends_before
            .set(self.ends_before.get().wrapping_add(ends));
    }

    /// A section begins, the handler having counted `ends`.
    pub(crate) fn section(&self, ends: u32) {
        self.seen.set(ends);
    }

    /// A chain of one frame ended so.
    fn ended(&self, end: AloneEnd) {
        if end == AloneEnd::Withdrawn {
            // No end of the handler's is its own.
            let mut settled = self.settled.get();
            settled.withdrawn = settled.withdrawn.saturating_add(1);
            self.settled.set(settled);
            return;
        }
        self.settles(|settled| match end {
            AloneEnd::Acknowledged => &mut settled.acknowledged,
            AloneEnd::Collided => &mut settled.collided,
            AloneEnd::Unanswered | AloneEnd::NoAir | AloneEnd::Withdrawn | AloneEnd::Unknown => {
                &mut settled.unanswered
            }
        });
    }

    /// A chain settled, its end of the kind that `of` names.
    fn settles(&self, of: impl FnOnce(&mut Settled) -> &mut u16) {
        self.chains.set(self.chains.get().wrapping_add(1));
        // The chains of one hardware queue go one behind another, and each has one end: this one's
        // was counted when as many ends were as there are chains. Of two queues two ends may be in
        // one sample of the handler's, so there the count says less.
        let mut settled = self.settled.get();
        let way = if self.seen.get().wrapping_sub(self.ends_before.get()) >= self.chains.get() {
            &mut settled.by_interrupt
        } else {
            &mut settled.otherwise
        };
        *way = way.saturating_add(1);
        let end = of(&mut settled);
        *end = end.saturating_add(1);
        self.settled.set(settled);
    }
}

/// A link's controller: the probe's one, whoever the peer is.
pub(crate) struct Steadily(&'static Steady);

impl RateControl for Steadily {
    type Config = &'static Steady;

    fn new(steady: &'static Steady, _: &RatePeer, _: &RateSupport, _: LinkMetric) -> Self {
        Self(steady)
    }

    fn alone(&self, _: Width) -> RetryPlan<PhyRate> {
        RetryPlan::new(RetryStage {
            rate: match self.0.at.get() {
                service::Rate::Ofdm24M => PhyRate::Legacy(LegacyRate::Ofdm24M),
                service::Rate::HtMcs7 => PhyRate::Ht(HT),
                service::Rate::HtMcs0 => PhyRate::Ht(SLOW_HT),
                service::Rate::Dsss1M => PhyRate::Legacy(LegacyRate::Dsss1M),
            },
            transmissions: self.0.attempts.get(),
        })
    }

    /// Of a link with an agreement ([`service::Agree`]).
    fn aggregate(&self, _: Width) -> PhyRate {
        PhyRate::Ht(match self.0.at.get() {
            service::Rate::HtMcs0 => SLOW_HT,
            service::Rate::Ofdm24M | service::Rate::HtMcs7 | service::Rate::Dsss1M => HT,
        })
    }

    fn report(&self) -> SoundingReport {
        SoundingReport::Ofdm6M
    }

    fn alone_ended(&mut self, _: Instant, _: NonZeroU16, _: MpduOutcome, _: Option<Snr>) {}

    fn aggregate_ended(&mut self, _: Instant, _: BlockAckTally, _: Option<Snr>) {}

    fn aggregate_settled<B: BlockAckSnr, D>(
        &mut self,
        _: Instant,
        tally: BlockAckTally,
        _: &AggregateOutcome<B, D>,
    ) {
        self.0.settles(|settled| &mut settled.aggregates);
        let mut settled = self.0.settled.get();
        settled.acknowledged = settled.acknowledged.saturating_add(tally.acknowledged());
        settled.longest = settled.longest.max(tally.attempted().get());
        self.0.settled.set(settled);
    }
}

/// MCS 7 at 20 MHz.
const HT: HtRate = match HtMcs::new(7) {
    Some(mcs) => match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    },
    None => panic!("HT has MCS 7"),
};

/// MCS 0 at 20 MHz.
const SLOW_HT: HtRate = match HtMcs::new(0) {
    Some(mcs) => match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    },
    None => panic!("HT has MCS 0"),
};

/// The backoff of a station is drawn, so that two that send at once do not meet at each frame. An
/// access point's is none: it sends as often as all its stations together where it forwards.
pub(crate) struct Draws(u32);

impl Draws {
    /// Those of the board `own`: two stations of one image draw apart.
    fn of(own: Identity) -> Self {
        let [_, _, c, d, e, f] = own.station.get().octets();
        Self(u32::from_le_bytes([c, d, e, f]) | 1)
    }
}

impl BackoffSource for Draws {
    fn draw(&mut self) -> BackoffDraw {
        if cfg!(feature = "access-point") {
            return BackoffDraw(0);
        }
        // Marsaglia's xorshift with 13, 17 and 5: every word but zero in turn.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        BackoffDraw(self.0)
    }
}

/// The frames that the engine told as lost, and how each chain of one frame ended.
pub(crate) struct Losses {
    pub(crate) lost: u16,
    steady: &'static Steady,
}

impl EventSink<DataEvent> for Losses {
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::DataLost(_) | DataEvent::MsduRefused(_) => {
                self.lost = self.lost.saturating_add(1);
            }
            DataEvent::AloneSettled { end, .. } => self.steady.ended(end),
            DataEvent::AggregateSettled(_)
            | DataEvent::BlockAckOverstated { .. }
            | DataEvent::BlockAckStartsAhead { .. } => {}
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
    pub(crate) bss:
        Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyBssRoom<crate::memory::Caps>>,
    #[cfg(any(feature = "access-point", feature = "both"))]
    pub(crate) bss_key: Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyBssKeyRoom>,
    #[cfg(not(feature = "access-point"))]
    pub(crate) group: Crossing<oer_protocols_ieee80211_core_datapath::engine::EmptyGroupRoom>,
}

/// The Timestamp of a beacon of `octets`, in microseconds.
fn timestamp_of(octets: &[u8]) -> Option<u64> {
    let field = octets.get(MANAGEMENT_HEADER_LEN..)?.first_chunk()?;
    Some(TimestampField::from_bytes(*field).instant().as_micros())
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
    desk: Desk,
    /// The Probe Responses that the station's interface was given of the scenario's network.
    pub(crate) probe_responses: u16,
    /// Its beacons.
    pub(crate) beacons: service::Beacons,
    /// A peer's answer to the last ADDBA Request.
    pub(crate) granted: Granted,
}

/// What a peer answered to an ADDBA Request.
#[derive(Clone, Copy)]
pub(crate) enum Granted {
    /// Nothing since it was asked.
    Waits,
    /// An agreement of this window.
    Window(BlockAckWindow),
    /// None.
    None,
}

/// The tickets of what it is lent, the product's numbers. It stands on the engine's task and reads a
/// unit as it comes.
type Desk = UnitDesk<(), 4>;

/// Every ticket home.
fn desk() -> Desk {
    UnitDesk::new::<{ role::WINDOW }, STAGING>([(); 4], Shares::constant::<2, 3, 4>())
}

impl Controller {
    /// Keep the answer of a peer to an ADDBA Request.
    fn answered<M>(&mut self, of: FrameOf<PEERS>, frame: &Heard<'_, M>) {
        let action = match (of, &frame.head) {
            (FrameOf::Peer(_), RxHead::Frame(header))
                if header.control.is_management_frame()
                    && header.control.management_subtype() == ManagementSubtype::Action =>
            {
                frame.bytes.get(MANAGEMENT_HEADER_LEN..)
            }
            _ => None,
        };
        if let Some(BlockAckAction::AddbaResponse {
            status, parameters, ..
        }) = action.and_then(parse_block_ack_action)
        {
            self.granted = match (status, parameters.buffer_size()) {
                (StatusCode::SUCCESS, BufferSize::Window(window)) => Granted::Window(window),
                _ => Granted::None,
            };
        }
    }

    /// Count what the station's interface hears of the scenario's network.
    fn hears<M: SignalMetadata>(&mut self, of: FrameOf<PEERS>, frame: &Heard<'_, M>) {
        let RxHead::Frame(header) = frame.head else {
            return;
        };
        if !matches!(of, FrameOf::Stranger(Readers::One(VifRole::Station)))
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
                    let kbps = match frame.meta.common().rate {
                        RxEvidence::HardwareObserved(rate)
                        | RxEvidence::ProtocolValidated(rate) => Some(rate.data_rate().kbps()),
                        RxEvidence::Unavailable => None,
                    };
                    let over = frame.meta.link_metric().snr().db();
                    self.beacons.heard(micros, over, kbps);
                }
            }
            _ => {}
        }
    }
}

impl<'id, L: AsRef<[u8]>, M: SignalMetadata> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.desk
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn heard(&mut self, unit: HeardUnit<L, M, UnitTicket<(), 4>, PEERS>) {
        self.hears(unit.of(), &unit.frame());
        self.answered(unit.of(), &unit.frame());
        self.desk.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 4>>) {
        self.desk.back(stranger.read());
    }
}
