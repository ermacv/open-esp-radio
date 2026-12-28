//! What the engine is lent at each section beside the port: the radio's end of the bridge to the network
//! ([`crate::network`]), and what is told; and the rate controller of its links, of one rate, which counts
//! the chains.

use core::{
    cell::Cell,
    mem::MaybeUninit,
    num::{NonZeroU8, NonZeroU16},
    task::{Context, Poll},
};

use oer_hil_services_wifi_port::{self as service, Settled};
use oer_portable_memory_dma::arena::Loan;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_bridges_ieee80211_ethernet::RadioEnd as _;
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
    network::{Answer, Grant, Receives, Sends},
    queues::QueueSet,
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

use crate::memory::{BUFFERS, Lent as Home, NetEnd, PLACE, ProbePort, STAGING, TxBuffer, Words};
use crate::radio::Identity;
use crate::role::{self, LENT, MSDU, PEERS};

/// A buffer as the port lends it.
type Buffer = Lendable<TxBuffer, BUFFERS>;
/// The one priority of the frames.
pub(crate) const PRIORITY: WmmUserPriority = WmmUserPriority::UP0;
/// The address of a group's frames.
pub(crate) const EVERYBODY: [u8; 6] = [0xff; 6];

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
        (own, bridge): (Identity, NetEnd),
        (room, key): (&'static mut MaybeUninit<(Net, Steady)>, EmptyKeyRoom),
        words: Words,
    ) -> &'p mut Self {
        let (net, rates) = room.write((Net::new(bridge), Steady::new()));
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
        self.net.needs_stop = false;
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

/// A measure: the cycles from one mark to the next, their sum in microseconds, the longest, the count.
pub(crate) struct Span(pub(crate) [core::sync::atomic::AtomicU32; 4]);
impl Span {
    const fn new() -> Self {
        Self([const { core::sync::atomic::AtomicU32::new(0) }; 4])
    }
    pub(crate) fn begins(&self) {
        let now = oer_portable_machine_riscv::cycle32().count() | 1;
        self.0[0].store(now, core::sync::atomic::Ordering::SeqCst);
    }
    pub(crate) fn ends(&self) {
        use core::sync::atomic::Ordering::SeqCst;
        let began = self.0[0].swap(0, SeqCst);
        if began != 0 {
            let took = oer_portable_machine_riscv::cycle32()
                .count()
                .wrapping_sub(began)
                / 320;
            self.0[1].fetch_add(took, SeqCst);
            self.0[2].fetch_max(took, SeqCst);
            self.0[3].fetch_add(1, SeqCst);
        }
    }
    pub(crate) fn take(&self) -> (u32, u16) {
        use core::sync::atomic::Ordering::SeqCst;
        let count = self.0[3].swap(0, SeqCst).max(1);
        let mean = self.0[1].swap(0, SeqCst) / count;
        let most = self.0[2].swap(0, SeqCst);
        (mean, u16::try_from(most).unwrap_or(u16::MAX))
    }
}
/// Cycles: the radio's polls, its turns, the network's turns by the clock, the radio's part of those,
/// the time since the last take; and the network's turns.
pub(crate) static BUSY: [core::sync::atomic::AtomicU32; 6] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 6];
pub(crate) fn cycles() -> u32 {
    oer_portable_machine_riscv::cycle32().count()
}
pub(crate) fn busy(at: usize, since: u32) {
    BUSY[at].fetch_add(
        cycles().wrapping_sub(since),
        core::sync::atomic::Ordering::SeqCst,
    );
}
pub(crate) fn radio_busy() -> u32 {
    use core::sync::atomic::Ordering::SeqCst;
    BUSY[0].load(SeqCst).wrapping_add(BUSY[1].load(SeqCst))
}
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
/// Lent until written, written until taken, taken until settled, settled until lent.
pub(crate) static SPANS: [Span; 4] = [const { Span::new() }; 4];

/// The network as the engine sees it: the bridge's end on this level, and who has a link.
pub(crate) struct Net {
    bridge: NetEnd,
    peers: [Option<[u8; 6]>; PEERS],
    pub(crate) needs_stop: bool,
    pub(crate) seen: [u32; 4],
}

impl Net {
    const fn new(bridge: NetEnd) -> Self {
        Self {
            bridge,
            peers: [None; PEERS],
            needs_stop: false,
            seen: [0; 4],
        }
    }

    fn told(&mut self, peer: Peer<PEERS>, address: Option<[u8; 6]>) {
        if let Some(of) = self.peers.get_mut(usize::from(peer.to_u8())) {
            *of = address;
        }
    }

    /// The address of `peer`, while it is linked.
    pub(crate) fn address(&self, peer: Peer<PEERS>) -> Option<[u8; 6]> {
        *self.peers.get(usize::from(peer.to_u8()))?
    }

    /// The access point's group, while it is linked.
    pub(crate) fn group(&self) -> Option<Peer<PEERS>> {
        let at = self.peers.iter().position(|of| *of == Some(EVERYBODY))?;
        Peer::new(u8::try_from(at).ok()?)
    }
}

impl NetworkWake for Net {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |ready: Poll<()>| match ready {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.bridge.poll_sends(cx)),
            receives: signal(self.bridge.poll_receives(cx)),
        }
    }
}

impl Receives<Loan<Home, PLACE>, PEERS> for Net {
    fn round_begins(&mut self) {
        self.bridge.round_begins();
    }

    fn room(&self, peer: Peer<PEERS>) -> Room {
        self.bridge.room(peer)
    }

    fn lent(&mut self, permit: LendPermit, data: LentData<Loan<Home, PLACE>, PEERS>) {
        self.bridge.lent(permit, data);
    }

    fn copied(&mut self, peer: Peer<PEERS>, permit: CopyPermit, msdu: MsduParts<'_>) {
        self.bridge.copied(peer, permit, msdu);
    }
}

impl Sends<Buffer, PEERS, MSDU> for Net {
    /// Each interface's lanes have room for as many.
    const BUFFERS: usize = LENT;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.told(peer, Some(station.octets()));
        self.bridge.linked(peer, station, sleeps);
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        self.told(peer, None);
        self.bridge.left(peer);
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        let raised = self.bridge.raised();
        if raised != QueueSet::EMPTY {
            self.seen[0] = self.seen[0].wrapping_add(1);
        }
        raised
    }

    fn grant(&mut self, grant: Grant<Buffer, PEERS, MSDU>) {
        self.seen[1] = self.seen[1].wrapping_add(1);
        SPANS[3].ends();
        SPANS[0].begins();
        self.bridge.grant(grant);
    }

    fn answer(&mut self) -> Option<Answer<Buffer, PEERS, MSDU>> {
        let answer = self.bridge.answer();
        if answer.is_some() {
            SPANS[1].ends();
            SPANS[2].begins();
            self.seen[2] = self.seen[2].wrapping_add(1);
        }
        answer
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
