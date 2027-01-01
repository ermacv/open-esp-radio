//! The connected station's data plane over the port's transmit book.
//!
//! The plane holds what one link's data needs ([`DataLink`], handed over at
//! connect and returned at stop): the header template, the access
//! categories the link admits, each TID's operational transmit Block Ack
//! window, the retry policy and the access point's HT limits, with what the
//! port aggregates. It holds no frame and no book
//! of frames: the port's book holds each frame laid, with the engine's
//! record beside it ([`Frame`]), and the plane reads a record back where
//! the port asks of it.
//!
//! Each TID of a link with QoS has a space of Sequence Numbers, and the interface one for all
//! else, which its management frames take too: each frame draws its number as it is laid.
//!
//! An MSDU becomes an MPDU once, as the port lays it ([`DataPlane::lay`]): the network
//! wrote its Ethernet frame in a buffer of the port, and the plane writes the MPDU's front
//! (its header, the CCMP header, LLC/SNAP) over the Ethernet header, its sequence number
//! and packet number drawn there. A buffer is lent for a TID ([`DataPlane::may_lend`])
//! while the frames that wait in its list, those not in the
//! chain out, and those being written are fewer than its next publication takes: the port's
//! subframes, one for a TID without an operational agreement; the frames a
//! settlement kept count, and the hardware queue may be sending, so that the
//! next chain is ready at this one's end. One publication lies so an access
//! category: a TID waits while another of its category that bars it, as its caller says, has
//! frames that wait or are being written. What cannot be laid now waits in the network's storage ([`Waits`]).
//!
//! [`DataPlane::publish`] asks the port to publish, an access category after
//! another, the list of one of its TIDs with frames that wait, as its caller
//! chooses: the head's record names the PPDU, an A-MPDU under its TID's
//! agreement when the rate selection gives it a rate and the record after
//! it joins within the time the category's TXOP limit leaves at that rate,
//! else one transmission of a
//! single MPDU at the stage of its plan that its transmissions alone on the air
//! pick; each next record joins while it is inside the window and within the
//! bound: a list is one TID's of one link, since a link's end takes every
//! frame that waits. A head whose MSDU outlived its access
//! category's lifetime is withdrawn expired; a head whose plan is shorter
//! now than its single transmissions is withdrawn at its retry limit. The
//! engine's settlement (`DataPlane::completed`, the crate's own) settles the first chain that ended: a frame acknowledged is delivered;
//! a missing one is dropped once its MSDU's lifetime ran out, or its
//! aggregates the agreement's attempts, or its single transmissions its
//! plan's, and kept where it lies otherwise, with the same sequence and
//! packet numbers, marked Retry once a transmission of it reached the
//! air. A frame dropped under an agreement, at its settlement or
//! withdrawn at a publication, moves the TID's window, and the recipient's
//! is owed a BlockAckReq, which the window holds ([`DataPlane::bar_owed`]).
//! The end also teaches the peer's rate controller
//! ([`RateLesson`]) and charges what it cost ([`crate::cost`]).
//!
//! The plane reads no clock: every instant is the caller's.

use super::AggregateRetry;
use crate::aggregate::PpduLimit;
use crate::cost::{self, aggregate_air};
use crate::engine::Peer;
use crate::events::{DataEvent, DataLoss, Overstated};
use crate::names::{PeerOf, QueueOf};
use crate::numbers::{Drawn, KeyNumbers, KeySerial, LinkNumbers};
use crate::own::{self, Came, Fate, Going, OwnId};
use crate::queues::{AirTime, QueueId, QueueSet};
use crate::quiet::{Ends, NetworkQuiet, QuietInterval};
use crate::record::{
    Attempt, Believes, Ended, EngineTx, Frame, GivenUp, Holds, LinkSerial, Miss, NextWindow,
    OwnReads, PacketNumberOf, Settled, Settling, Tries, Under, WasOnAir, What, expired,
    publish_chosen, settle_one, withdraw_sent, withdraw_waiting,
};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateOutcome, AggregatePpdu, AmpduRate, BackoffSource, ByCategory, ChainKey, Contention,
    ContentionWindow, EdcaParameterSet, Frames, FrontLength, Ieee80211Capabilities, InterfaceRole,
    Joins, Laying, LegacyPortRate, ManagementTxPlan, NotLaid, OpenGate, PortRate, Ppdu, Prepared,
    Protection, Publish, Published, RemainingLifetime, RetryPlan, Seal, SingleAt, SinglePpdu,
    Start, Station, SupportedEdca, TxContender, TxResponse, VifRole,
};
use oer_protocols_ieee80211_contracts_lower_mac::{LinkMetric, RuleIs};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{EarlyBits, Idleness, Told};
use oer_protocols_ieee80211_core_upper_mac::peers::{Found, PeerSet, PeerTable};
use oer_protocols_ieee80211_core_upper_mac::protection::{
    Ahead, BssProtection, ProtectedPpdu, ProtectionPolicy, RtsThreshold, TxPsdu, TxReceiver, Widest,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{AloneLeft, RatePeer};
use oer_protocols_ieee80211_core_upper_mac::sequence::{SequenceCounter, SequenceSpace};
use oer_protocols_ieee80211_core_upper_mac::{
    management, qos::AcAdmission, rate_control::BlockAckTally,
};
use oer_protocols_ieee80211_wire::ampdu::{AmpduLength, PsduOctets, SubframeDistance};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::frame::{set_more_data, set_sequence_number};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::phy::{LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits;
use oer_protocols_ieee80211_wire::{
    ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId},
    data::{DataHeaderFields, DataHeaderTemplate, DataLinkEnds, PeerQos},
    frame::FrameProtection,
    security::LinkProtection,
    sequence::SequenceNumber,
};

/// The FCS every MPDU carries on the air (IEEE Std 802.11-2024, 9.2.4.9).
pub(crate) const FCS_LEN: usize = 4;

/// The longest front of an MPDU: its MAC header, the CCMP header and
/// LLC/SNAP.
const FRONT: usize = DataHeaderTemplate::MAX_PREFIX_LEN;

/// What a peer's HT Capabilities ask of the A-MPDUs it is sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HtLimits {
    /// Its Minimum MPDU Start Spacing.
    pub spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing,
    /// Its Maximum A-MPDU Length.
    pub max_length: PsduOctets,
}

/// A TID's operational transmit Block Ack window: the oldest sequence
/// number it has not settled, its size, the newest that was on the air, from which on its BlockAcks are believed,
/// and whether its recipient is owed a BlockAckReq to its head.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxWindow {
    /// The window's head.
    pub head: SequenceNumber,
    /// The window's size.
    pub size: BlockAckWindow,
    /// The newest number that was on the air, or may have been; the one before the first, before any
    /// was. A number that was drawn, or given to the port and not sent, is none.
    newest: SequenceNumber,
    /// The first number that a BlockAck is believed of. A frame before it goes alone and has an Ack
    /// of its own: its recipient has bits of long ago up to there ([`EarlyBits`]).
    ///
    /// SOURCE(esp32s31): the vendor does the same since 2026-11-09 for a station's HT aggregates
    /// (esp32-wifi-lib 1a2463d1c, `libpp.a[pp.o]::ppTxqInBaAckHole`), up to the first number without
    /// such a bit. Here it is up to the last bit, whatever the format and the role: one behind a hole
    /// tells the same.
    believed: SequenceNumber,
    /// Whether the recipient's window lags this one.
    request: BlockAckReq,
}

/// Since when an agreement is idle, and how long it may be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Idle {
    /// It does not end so.
    Never,
    /// It ends when none of its BlockAcks came for `after` behind `since`.
    After {
        after: NonZeroTimeUnits,
        since: Instant,
    },
}

impl Idle {
    /// That of an agreement which begins at `now`.
    const fn begins(idle: Idleness, now: Instant) -> Self {
        match idle {
            Idleness::Never => Self::Never,
            Idleness::After(after) => Self::After { after, since: now },
        }
    }

    /// When it was idle for as long as it may.
    const fn until(self) -> Option<Instant> {
        match self {
            Self::Never => None,
            Self::After { after, since } => Some(since.saturating_add(after.span())),
        }
    }
}

/// Whether a transmit window's recipient is owed a BlockAckReq.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BlockAckReq {
    /// The recipient moves with the window: its BlockAcks and the
    /// BlockAckReqs written moved it.
    Settled,
    /// The window passed a frame dropped under the agreement: the
    /// recipient waits for it until a BlockAckReq to the head moves it.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 10.25.6.7 (the originator sends a
    /// BlockAckReq when it discards an MPDU of the agreement's window).
    Owed,
    /// One went to the head, and its recipient answered nothing: it is owed again once the
    /// recipient answers a frame or one of its own is taken, and nobody is asked meanwhile who may
    /// be gone.
    Unanswered,
}

impl TxWindow {
    /// The window an agreement opens at `head`, `size` frames wide: its
    /// recipient starts at the same head and is owed nothing.
    pub const fn new(head: SequenceNumber, size: BlockAckWindow) -> Self {
        Self {
            head,
            size,
            newest: head.wrapping_sub(1),
            believed: head,
            request: BlockAckReq::Settled,
        }
    }

    /// The newest number that was on the air where a chain was whose last is `last`.
    #[optimize(speed)] fn newest_with(self, last: SequenceNumber) -> SequenceNumber {
        if self.newest.precedes(last) {
            last
        } else {
            self.newest
        }
    }

    /// Whether a BlockAck would not be believed of `sequence`: it goes alone.
    #[optimize(speed)] fn doubts(self, sequence: SequenceNumber) -> bool {
        sequence.precedes(self.believed)
    }

    /// The window begins at `head` now, never back.
    #[optimize(speed)] fn moves_to(&mut self, head: SequenceNumber) {
        if self.head.precedes(head) {
            self.head = head;
        }
        // The numbers go round: what is believed goes with the window.
        if self.believed.precedes(self.head) {
            self.believed = self.head;
        }
    }

    /// The bits `early` of a BlockAck were set before their frames went.
    fn told_early(&mut self, early: EarlyBits) {
        let next = early.last.wrapping_add(1);
        if self.believed.precedes(next) {
            self.believed = next;
        }
    }

    /// Whether `sequence` lies beyond the window's end: after its head in
    /// modulo-4096 order, but not inside it. The originator sends no MPDU
    /// there until the window moves over the MPDUs before it: the standard
    /// lets one go, which moves both windows forward, and this originator
    /// does not, so that no MPDU before it is given up unasked.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 10.25.6.7 (the originator's window,
    /// WinStartO to WinStartO + WinSizeO - 1) and 10.25.1 (its comparisons
    /// are modulo 4096). Where ahead turns into behind the standard says of
    /// the recipient, half the space from its window's start (10.25.6.6.2,
    /// b) and c)); the originator takes the same border.
    #[optimize(speed)] fn ahead(self, sequence: SequenceNumber) -> bool {
        let distance = self.head.forward_distance(sequence);
        distance >= self.size.get() && distance < SequenceNumber::HALF_SPACE
    }
}

/// The frames of a queue did not take their numbers of the new key: it has none
/// left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotRenumbered;

/// Withdraw every frame of `queue` that waits, each left behind: what went.
pub(crate) fn withdraw_queue<
    'id,
    P,
    E,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    queue: QueueId<PEERS>,
    port: &mut P,
    events: &mut E,
) -> Withdrawn
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    E: EventSink<DataEvent>,
{
    let mut unsent = None;
    let mut transmitted = false;
    withdraw_waiting(port, queue, events, |record| {
        if record.reached_air() {
            transmitted = true;
        } else {
            unsent = Some(Withdrawn::widen(unsent, record.sequence));
        }
    });
    Withdrawn {
        unsent,
        transmitted,
    }
}

/// What a TID's frames that went home unpublished were: the numbers of
/// those never transmitted, and whether one that was transmitted went too.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Withdrawn {
    /// The oldest and the newest number of the never-transmitted frames,
    /// and their count.
    pub unsent: Option<(SequenceNumber, SequenceNumber, u8)>,
    /// A frame that was transmitted, and waited for a retry, went home: its
    /// number was seen.
    pub transmitted: bool,
}

impl Withdrawn {
    /// The run of unsent numbers with `sequence` in it.
    fn widen(
        run: Option<(SequenceNumber, SequenceNumber, u8)>,
        sequence: SequenceNumber,
    ) -> (SequenceNumber, SequenceNumber, u8) {
        match run {
            None => (sequence, sequence, 1),
            Some((oldest, newest, count)) => (
                if sequence.precedes(oldest) {
                    sequence
                } else {
                    oldest
                },
                if newest.precedes(sequence) {
                    sequence
                } else {
                    newest
                },
                count.saturating_add(1),
            ),
        }
    }

    /// The number the TID's counter goes back to: the oldest unsent, when
    /// the unsent numbers run without a hole to `next - 1`, the counter's
    /// last draw.
    pub fn rewind_to(&self, next: SequenceNumber) -> Option<SequenceNumber> {
        let (oldest, newest, count) = self.unsent?;
        let run = oldest.forward_distance(newest).checked_add(1)?;
        (run == u16::from(count) && newest.wrapping_add(1) == next).then_some(oldest)
    }
}

/// What the data of all of an interface's peers goes by, of a port whose
/// capabilities are `K`: the BSS's.
pub struct BssData<K> {
    /// The set its chains contend with: each access category's AIFSN, window
    /// and TXOP limit, the categories it closes, and how long an MSDU of each
    /// lives. `K` applies every record of it.
    pub edca: SupportedEdca<K>,
    /// The protection that the BSS asks: what goes ahead of a chain hangs on it
    /// ([`ProtectionPolicy::select`]).
    pub protection: BssProtection,
    /// How wide its PPDUs may be: as the channel is while the BSS operates so, else 20 MHz
    /// (IEEE Std 802.11-2024, 11.15.4.2).
    pub widest: Widest,
    /// The color its HE PPDUs carry: the one that the BSS names, its use disabled or not, and
    /// [`BssColor::ZERO`] of a BSS without HE.
    pub color: BssColor,
    /// How what the engine writes itself goes: at a rate that every station of the BSS receives
    /// ([`management_rate`](oer_protocols_ieee80211_core_upper_mac::management::management_rate)),
    /// so often.
    pub own: ManagementTxPlan,
}

impl<K: Ieee80211Capabilities> BssData<K> {
    /// Before a BSS is known: the standard's default set, no protection and
    /// no color (IEEE Std 802.11-2024, 9.4.2.27, Table 9-194).
    pub fn unknown() -> Self {
        Self {
            edca: const {
                match SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT) {
                    Some(edca) => edca,
                    None => panic!("a port contends by the standard's default set"),
                }
            },
            protection: Default::default(),
            widest: Widest::Channel,
            color: BssColor::ZERO,
            // A rate that both bands' stations receive (IEEE Std 802.11-2024, 17.1.1 and 18.1.2).
            own: management::unicast(LegacyRate::Ofdm6M),
        }
    }
}

impl<K> Clone for BssData<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for BssData<K> {}
// By hand, since `K` is a set's name and no value. Each names every field, so a new one does not
// build until it is compared.
impl<K> PartialEq for BssData<K> {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            edca,
            protection,
            widest,
            color,
            own,
        } = self;
        *edca == other.edca
            && *protection == other.protection
            && *widest == other.widest
            && *color == other.color
            && *own == other.own
    }
}
impl<K> Eq for BssData<K> {}
impl<K> core::fmt::Debug for BssData<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self {
            edca,
            protection,
            widest,
            color,
            own,
        } = self;
        f.debug_struct("BssData")
            .field("edca", edca)
            .field("protection", protection)
            .field("widest", widest)
            .field("color", color)
            .field("own", own)
            .finish()
    }
}

/// One peer's link, which the plane holds while the peer is linked
/// ([`DataPlane::link`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerLink {
    /// The link's two ends, of which each data MPDU's header is made. How the link's data is protected is
    /// the interface's to say ([`RuleIs::protection`]).
    pub ends: DataLinkEnds,
    /// How often a frame a BlockAck missed is retried; `None` for a link
    /// without transmit agreements, whose frames never aggregate.
    pub retry: Option<AggregateRetry>,
    /// The peer's A-MPDU limits; `None` for a peer without HT.
    pub ht: Option<HtLimits>,
    /// Each TID's operational transmit Block Ack window.
    pub windows: [Option<TxWindow>; 8],
    /// Whether the association protects its individually addressed robust
    /// management frames.
    pub management: FrameProtection,
    /// How long the peer may sleep before it takes a frame: a client's Listen Interval, zero for
    /// an access point.
    pub sleeps: Duration,
}

/// A station's link as its controller hands it over: its access point's, and
/// what the BSS it joined goes by.
pub struct DataLink<K> {
    pub bss: BssData<K>,
    pub peer: PeerLink,
    pub rates: LinkRates,
}

impl<K> Clone for DataLink<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for DataLink<K> {}
impl<K> PartialEq for DataLink<K> {
    fn eq(&self, other: &Self) -> bool {
        self.bss == other.bss && self.peer == other.peer && self.rates == other.rates
    }
}
impl<K> Eq for DataLink<K> {}
impl<K> core::fmt::Debug for DataLink<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DataLink")
            .field("bss", &self.bss)
            .field("peer", &self.peer)
            .field("rates", &self.rates)
            .finish()
    }
}

/// A link its controller makes.
#[derive(Clone, Copy)]
pub struct NewLink {
    pub data: PeerLink,
    /// The first Sequence Number of each of its TIDs, of a peer with QoS.
    pub first: SequenceNumber,
}

/// What the rate controller of a link is made of: what the peer receives, and its signal over the
/// noise floor in the frame that made the link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkRates {
    pub peer: RatePeer,
    pub metric: LinkMetric,
}

/// A client's link, as its controller makes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientLink {
    pub link: PeerLink,
    pub rates: LinkRates,
}

/// Whether a peer of the plane has a link.
///
/// Its tag is its own and nought without a link, so that a table of nobody is a clear and no copy
/// of constant memory, some kilobytes for an access point's clients.
#[repr(u8)]
#[expect(
    clippy::large_enum_variant,
    reason = "a table has one for each peer, which is linked and is read in its place"
)]
enum Linkage<X> {
    Unlinked,
    Linked(Linked<X>),
}

/// A linked peer: all that its link is, and `X`, what the plane's holder
/// keeps of it, for as long as it is linked.
pub(crate) struct Linked<X> {
    pub(crate) link: PeerLink,
    /// The link's Sequence Numbers.
    pub(crate) numbers: LinkNumbers,
    pub(crate) kept: X,
    /// The generation of the link, which each record of it carries.
    generation: LinkSerial,
    /// Of each TID, what its chain on the air went under.
    under: [Under; 8],
    /// Of each category, the last number of the chain that the port was given last: it is on the air
    /// or it is not, as the chain's end tells. A category has one chain at a time.
    given: ByCategory<SequenceNumber>,
    /// The TIDs whose data was laid and that have no agreement.
    wants: Priorities,
    /// Of each TID's agreement; without one there is nothing to end.
    idle: [Idle; 8],
    /// Of each category, how many frames of the length of its last aggregate's the bound of that one
    /// held: what a publication is lent for at the most, so that a peer that is slow gathers no more
    /// than goes.
    held: ByCategory<u8>,
    /// Of each category, what one attempt of its last aggregate costs the air: whose turn it is behind a
    /// chain that no account has yet ([`TxQueues::least_air_behind`](crate::queues::TxQueues::least_air_behind)).
    costs: ByCategory<Option<AirTime>>,
    /// When it was made, or its data was let go last, after it waited: no frame's lifetime
    /// counts from before ([`Frame::could_go`]).
    pub(crate) let_go: Instant,
}

impl<X> Linked<X> {
    /// The peer of `link`, of `generation`, made at `now`, whose holder keeps `kept` of it.
    ///
    /// What is of no link yet is a constant and this is inlined, so that the compiler writes each field into the
    /// caller's place and makes no whole one on a stack: the image's check of copies refuses one.
    #[inline(always)]
    pub(crate) const fn new(link: NewLink, generation: LinkSerial, kept: X, now: Instant) -> Self {
        let NewLink { data, first } = link;
        let before = first.wrapping_sub(1);
        Self {
            numbers: LinkNumbers::new(data.ends.peer_qos(), first),
            link: data,
            kept,
            generation,
            under: [Under::Runs; 8],
            held: const { ByCategory::of_each(u8::MAX) },
            costs: const { ByCategory::of_each(None) },
            given: ByCategory::of_each(before),
            wants: Priorities::EMPTY,
            idle: const { [Idle::Never; 8] },
            let_go: now,
        }
    }

    /// What a settlement reads of the link, when `record` is of it and it still holds.
    #[optimize(speed)] pub(crate) fn current(&self, tid: WmmUserPriority, record: &Frame) -> Option<Holds> {
        (self.generation == record.link).then_some(Holds {
            retry: self.link.retry,
            let_go: self.let_go,
            miss: Miss::Counts,
            believes: match tid.select(&self.link.windows) {
                // The answer is to the chain that was given last, so that was on the air.
                Some(window) => {
                    Believes::UpTo(window.newest_with(*self.given.at(tid.access_category())))
                }
                None => Believes::All,
            },
            under: *tid.select(&self.under),
            manner: None,
        })
    }

    /// The link's data goes from `now` on.
    pub(crate) const fn goes_from(&mut self, now: Instant) {
        self.let_go = now;
    }

    /// The most frames `tid`'s next publication takes: the port's subframes, no more than the window
    /// and no more than the last aggregate's bound held, under an agreement on an HT link, one without. The time an aggregate
    /// lasts at the rate it goes at may cut it shorter: what it leaves waits
    /// in the list.
    #[optimize(speed)] fn publication_size<K: Ieee80211Capabilities>(&self, tid: WmmUserPriority) -> usize {
        match tid.select(&self.link.windows) {
            Some(window) if self.link.ht.is_some() => {
                let subframes = K::CAPS.ampdu.max_subframes.get();
                let window = usize::from(window.size.get());
                // Two at the least, or no aggregate would go that says it anew.
                let held = usize::from(*self.held.at(tid.access_category())).max(2);
                subframes.min(window).min(held)
            }
            Some(_) | None => 1,
        }
    }

    /// Whether a buffer may be lent for the next frame of `queue`, which is the link's
    /// ([`DataPlane::may_lend`]).
    #[optimize(speed)] pub(crate) fn may_lend<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &P,
        queue: QueueId<PEERS>,
        rule: RuleIs,
    ) -> Result<FrontLength, Waits>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let tid = queue.tid();
        // A TID is laid while the frames that wait in its list, those not in
        // the chain out, are fewer than its next publication takes: what a
        // settlement kept counts, and the hardware queue may be sending, so
        // that the next chain is ready at the end of this one. Whether another queue
        // of its category has the next chain is the engine's to say.
        //
        // The TID's window is not asked. It bounds what is submitted for transmission (IEEE Std
        // 802.11-2024, 10.25.6.7), and a frame that lies is not: so a whole publication is gathered
        // while a chain as long as the window is out, and the publication holds the window. A number
        // lies one publication past its end at the most, far from half of the number space.
        let now = port.queue(queue.list());
        let lent = now.lent.get();
        if now.waiting().get().saturating_add(lent) >= self.publication_size::<P::Caps>(tid) {
            return Err(Waits::Queue);
        }
        Ok(self.link.ends.under(rule.protection()).prefix_len())
    }

    /// Whether as many frames of `queue` wait as its next publication takes.
    #[optimize(speed)] fn lies_whole<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &P,
        queue: QueueId<PEERS>,
    ) -> bool
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let waiting = port.queue(queue.list()).waiting().get();
        waiting >= self.publication_size::<P::Caps>(queue.tid())
    }

    /// Lay the frame the network wrote in `room` as one MPDU of the link ([`DataPlane::lay`]).
    /// `place` is where the link's key lies. `number` gives the packet number of a protected
    /// one, none when it is given later, or refuses the frame by its Ethernet header.
    ///
    /// # Errors
    ///
    /// [`NotTaken`]: the frame is lost.
    #[optimize(speed)] pub(crate) fn lay<
        'id,
        I: InterfaceRole,
        P,
        const MSDU: usize,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        own: &mut SequenceCounter,
        room: P::Room,
        payload: Length<MSDU>,
        now: Instant,
        (place, protection, number): (
            ChainKey,
            LinkProtection,
            impl FnOnce(&EthernetHeader) -> Result<Option<Drawn>, IntakeRefusal>,
        ),
    ) -> Result<(), NotTaken>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        const {
            match MSDU.checked_add(FRONT) {
                Some(mpdu) if mpdu <= BYTES && mpdu <= P::Caps::CAPS.max_mpdu_length.get() => {}
                _ => panic!("the longest front and payload fit a buffer and what the port sends"),
            }
        }
        let laid = port.lay::<I, _>(room, move |queue: QueueId<PEERS>, mut front| {
            let tid = queue.tid();
            let header = self.link.ends.under(protection);
            let ethernet = front.ethernet();
            let octets = front.octets();
            if I::ROLE == VifRole::AccessPoint && ethernet.ether_type == EtherType::EAPOL {
                return Err(IntakeRefusal::ForwardedEapol);
            }
            let mic = match header.protection() {
                LinkProtection::Open => 0,
                LinkProtection::Ccmp => CCMP_MIC_LEN,
            };
            let drawn = number(&ethernet)?;
            let ccmp = drawn.map(|drawn| drawn.ccmp.encode());
            let sequence = self.numbers.counter(tid, own).take();
            if tid.select(&self.link.windows).is_none() {
                self.wants = self.wants.with(tid);
            }
            let fields = DataHeaderFields {
                msdu: ethernet.into(),
                sequence_number: sequence,
                priority: tid,
            };
            let mut written = [0_u8; FRONT];
            // An open link's has no place for it.
            let ccmp = ccmp.unwrap_or([0; CCMP_HEADER_LEN]);
            header.write_before(fields, ccmp, &mut written);
            // The front is flush against the end of its array, and ends with the
            // octets it was lent.
            let lent = written.len().saturating_sub(octets.len());
            if let Some(written) = written.get(lent..) {
                oer_portable_values_bounded::copy(octets, written);
            }
            let mpdu = octets.len().saturating_add(payload.get());
            let psdu = mpdu.saturating_add(mic).saturating_add(FCS_LEN);
            Ok(Laying {
                seal: Seal::of(header.protection()),
                record: Frame {
                    sequence,
                    link: self.generation,
                    key: place,
                    number: PacketNumberOf::drawn(drawn),
                    psdu: PsduOctets::new(
                        Length::<{ u16::MAX as usize }>::clamped(psdu)
                            .to_u16()
                            .into(),
                    ),
                    admitted: now,
                    what: What::Msdu(Tries::NONE),
                },
                length: Length::clamped(mpdu),
            })
        });
        laid.map_err(NotTaken::from)
    }

    /// Publish the frames at the head of `queue`, which is the link's, as `order` says, in the
    /// `air` of its interface, or withdraw a head that is not to go any more.
    pub(crate) fn publish_head<
        'id,
        'c,
        P,
        K: Ieee80211Capabilities,
        R,
        E,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        air: Air<'_, K>,
        queue: QueueId<PEERS>,
        (Order { form, rule, key }, given): (Order, Option<&mut Given<'c, K>>),
        starting: &mut Starting<'_, R, D>,
        events: &mut E,
    ) -> Attempt
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'c, K, X, PEERS>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let now = starting.now;
        let (rates, draws) = (&mut *starting.rates, &mut *starting.draws);
        let category = queue.category();
        let (going, came) = match given {
            Some(Given { going, came }) => (Some(&*going), Some(came)),
            None => (None, None),
        };
        let order = Order { form, rule, key };
        let mut publication = self.publication(air, queue, (order, going), (now, rates, draws));
        let published = port.publish(queue.list(), &mut publication);
        let head = publication.head;
        match published {
            Published::Sent => {
                if let Some(last) = head.last() {
                    *self.given.at_mut(category) = last;
                }
                self.bounded(category, &head);
                if let (Head::Given(id, ..), Some(came)) = (head, came) {
                    *came = Came::Went(id);
                }
                return Attempt::Went;
            }
            Published::Busy => return Attempt::Busy,
            Published::Nothing => {}
        }
        let (loss, sequence) = match head {
            Head::Expired(sequence) => (DataLoss::Expired, sequence),
            Head::RetryLimit(sequence) => (DataLoss::RetryLimit, sequence),
            Head::OfAnotherKey(sequence) => (DataLoss::LeftBehind, sequence),
            Head::Asked | Head::Alone(..) | Head::Joining(_) | Head::Given(..) => {
                return Attempt::Waits;
            }
        };
        self.head_over(port, queue, (loss, sequence), came, events)
    }

    /// The publication of the frames of `queue` that wait.
    fn publication<'p, 'r, 'c, K, R, D, const PEERS: usize>(
        &'p self,
        air: Air<'p, K>,
        queue: QueueId<PEERS>,
        (Order { form, rule, key }, going): (Order, Option<&'p Going<'c, K>>),
        (now, rates, draws): (Instant, &'r mut R, &'r mut D),
    ) -> Publication<'p, 'r, 'c, K, X, R, D, PEERS> {
        Publication {
            bss: air.bss,
            policy: air.policy,
            linked: self,
            queue,
            rates,
            form,
            rule,
            key,
            going,
            now,
            ends: air.ends,
            waits: RemainingLifetime::ANY,
            head: Head::Asked,
            contention: Contending {
                edca: &air.bss.edca,
                category: queue.category(),
                window: air.window,
            },
            draws,
            brand: PhantomData,
        }
    }

    /// The last aggregate of `category` is the one that `head` began: what its bound held, and what it
    /// costs.
    #[optimize(speed)] fn bounded(&mut self, category: WmmAccessCategory, head: &Head) {
        if let Head::Joining(joining) = head {
            *self.held.at_mut(category) = joining.held();
            *self.costs.at_mut(category) = joining.cost();
        }
    }

    /// Make the frames of `queue` that wait ready behind the chain out ([`TxPort::prepare`]).
    ///
    /// The rate is chosen here, before the end of the chain ahead has taught anything: behind a whole
    /// end, the only one behind which this chain goes, the controller goes up one chain later than it
    /// would have. A fall comes in time, for a chain that missed a frame takes this one back.
    pub(crate) fn prepare<
        'id,
        'c,
        P,
        K: Ieee80211Capabilities,
        R,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        air: Air<'_, K>,
        queue: QueueId<PEERS>,
        order: Order,
        starting: &mut Starting<'_, R, D>,
    ) -> Prepared
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'c, K, X, PEERS>,
        D: BackoffSource,
    {
        let turn = (starting.now, &mut *starting.rates, &mut *starting.draws);
        let mut publication = self.publication(air, queue, (order, None), turn);
        let prepared = port.prepare(queue.list(), &mut publication);
        let head = publication.head;
        if prepared == Prepared::Ready {
            self.bounded(queue.category(), &head);
        }
        prepared
    }

    /// The chain of `category` that was ready went, its last number `last`: it is the one given last.
    pub(crate) fn next_went(&mut self, category: WmmAccessCategory, last: SequenceNumber) {
        *self.given.at_mut(category) = last;
    }

    /// What the last aggregate of `category` costs the air.
    pub(crate) fn costs(&self, category: WmmAccessCategory) -> Option<AirTime> {
        *self.costs.at(category)
    }

    /// Withdraw the head of `queue`, of the number `sequence`, which is not to go any more for `loss`.
    #[cold]
    #[inline(never)]
    fn head_over<'id, P, E, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        queue: QueueId<PEERS>,
        (loss, sequence): (DataLoss, SequenceNumber),
        came: Option<&mut Came>,
        events: &mut E,
    ) -> Attempt
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        let mut given_up = GivenUp::Unheard;
        // No chain of the category is out, so the head is the oldest that
        // waits, and every number of the TID before it left the port settled:
        // the one after it is the oldest the window can still wait for.
        if let Some(record) = port.withdraw(queue.list()) {
            match record.what {
                What::Msdu(tries) => {
                    report(events, || DataEvent::DataLost(loss));
                    given_up = GivenUp::of(loss, tries);
                }
                // It is none of the network's: its writer is told.
                What::Own(..) => {
                    if let Some(came) = came {
                        *came = own::left(&record);
                    }
                }
            }
            self.passed(queue.tid(), sequence.wrapping_add(1));
        }
        Attempt::Dropped(given_up)
    }

    /// Lend the head of `queue` to `write`, as [`Self::rewrite`] each frame.
    #[cold]
    #[inline(never)]
    pub(crate) fn rewrite_head<
        'id,
        P,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        write: impl FnOnce(DataLinkEnds, &mut Frame, &mut [u8]),
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let ends = self.link.ends;
        port.rewrite_head(queue.list(), |record, mpdu| write(ends, record, mpdu));
    }

    /// Lend each frame that waits in `queue` to `write`, oldest first, with its record and the
    /// link's ends.
    fn rewrite<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        mut write: impl FnMut(DataLinkEnds, &mut Frame, &mut [u8]),
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let ends = self.link.ends;
        port.rewrite(queue.list(), |record, mpdu| write(ends, record, mpdu));
    }

    /// Move `tid`'s window to `head`, never back, when `tid` has a window.
    #[optimize(speed)] fn advance(&mut self, tid: WmmUserPriority, head: SequenceNumber) -> Option<&mut TxWindow> {
        let window = tid.select_mut(&mut self.link.windows).as_mut()?;
        window.moves_to(head);
        Some(window)
    }

    /// `tid`'s window passed a frame its agreement dropped (a settlement's
    /// loss, a withdrawal at publication, a transmitted frame gone home at a
    /// key change): it moves to `head`, never back, and its recipient is
    /// owed a BlockAckReq to its head.
    fn passed(&mut self, tid: WmmUserPriority, head: SequenceNumber) {
        if let Some(window) = self.advance(tid, head) {
            window.request = BlockAckReq::Owed;
        }
    }

    /// The BlockAckReq of `tid`'s window is `next` now; of a TID without an agreement none is.
    fn request_is(&mut self, tid: WmmUserPriority, next: BlockAckReq) {
        if let Some(window) = tid.select_mut(&mut self.link.windows) {
            window.request = next;
        }
    }

    /// The BlockAckReq owed `tid`'s recipient was written, to the window's head.
    pub(crate) fn bar_written(&mut self, tid: WmmUserPriority) {
        self.request_is(tid, BlockAckReq::Settled);
    }

    /// The BlockAckReq that was written for `tid` came to `fate`. One that never went is
    /// owed again, and one that nobody answered as soon as its peer answers anything; unless the
    /// window moved since, whose BlockAckReq is owed already. Of an ended agreement none is.
    pub(crate) fn request_ended(&mut self, tid: WmmUserPriority, fate: Fate) {
        let next = match fate {
            Fate::Answered => return,
            Fate::Unanswered => BlockAckReq::Unanswered,
            Fate::Unsent | Fate::CutShort => BlockAckReq::Owed,
        };
        if let Some(window) = tid.select_mut(&mut self.link.windows)
            && window.request == BlockAckReq::Settled
        {
            window.request = next;
        }
    }

    /// The frames that wait in `queue`, written under the key its link had, go
    /// on under the one whose `numbers` these are: each takes the next of them,
    /// in the order it goes, its record says so, and it keeps its Sequence Number, its Retry
    /// bit and
    /// its attempts. A frame whose number is nobody's stays as it is: an open link's, whose
    /// controller may hold a key all the same, and an open frame of the controller's.
    /// Its caller waited for every chain written under the key to end, so no
    /// aggregate has frames of both. A frame that has no buffer to be written in is
    /// lost, and the TID's window moves past it.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.5.2.3 (a packet number is used once with
    /// one temporal key) and 9.7.3 (the MPDUs of an A-MPDU have one Key ID,
    /// which two pairwise keys share).
    ///
    /// # Errors
    ///
    /// [`NotRenumbered`]: some may still have a number of the old key, and none
    /// of the queue may go.
    pub(crate) fn renumber<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        numbers: &mut KeyNumbers,
    ) -> Result<(), NotRenumbered>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let mut spent = Ok(());
        self.rewrite(queue, port, |ends, record, mpdu| match record.number {
            PacketNumberOf::Nobody => {}
            PacketNumberOf::Key(_) => match numbers.draw(CcmpKeyId::PAIRWISE) {
                Ok(drawn) => {
                    ends.renumber(mpdu, drawn.ccmp);
                    record.number = PacketNumberOf::Key(drawn.under);
                }
                Err(_) => spent = Err(NotRenumbered),
            },
        });
        spent
    }

    /// The number `back` makes of `tid`'s next one is its next: the numbers
    /// from it on named no frame that was transmitted. Without one the
    /// numbers stay. `own` is the interface's sequence space.
    pub(crate) fn rewind(
        &mut self,
        tid: WmmUserPriority,
        own: &mut SequenceCounter,
        back: impl FnOnce(SequenceNumber) -> Option<SequenceNumber>,
    ) {
        let counter = self.numbers.counter(tid, own);
        if let Some(next) = back(counter.peek()) {
            *counter = SequenceCounter::new(next);
        }
    }

    /// The oldest frame of `tid`, of the number `sequence`, was withdrawn while the link
    /// goes on, none of the TID on the air: the window moves past it, and a BlockAckReq to
    /// its new head is owed.
    pub(crate) fn gave_up(&mut self, tid: WmmUserPriority, sequence: SequenceNumber) {
        self.passed(tid, sequence.wrapping_add(1));
    }

    /// A frame of `tid` that was transmitted went home unsent again, the
    /// port holding nothing of it: the window moves past it to the TID's
    /// next number, and a BlockAckReq to that head is owed.
    pub(crate) fn rehead(&mut self, tid: WmmUserPriority) {
        if let Some(next) = self.numbers.next(tid) {
            self.passed(tid, next);
        }
    }

    /// A transmit agreement of `tid` runs from now on, with `window`. It may be idle for as long as
    /// it is ([`Self::idles`]).
    ///
    /// What is ready went by none: it is taken back.
    pub(crate) fn agreement<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        tid: WmmUserPriority,
        window: TxWindow,
        port: &mut P,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        take_back(port);
        *tid.select_mut(&mut self.link.windows) = Some(window);
        self.wants = self.wants.without(tid);
        *tid.select_mut(&mut self.idle) = Idle::Never;
    }

    /// The agreement of `tid`, which begins at `now`, may be idle for so long.
    pub(crate) const fn idles(&mut self, tid: WmmUserPriority, idle: Idleness, now: Instant) {
        *tid.select_mut(&mut self.idle) = Idle::begins(idle, now);
    }

    /// The transmit agreement of `queue`, which is the link's, ended, whoever ended it: what was sent
    /// under it and is not acknowledged is not sent again. What waits for its retry is withdrawn here,
    /// and a chain that is on the air leaves at its end. What was never sent goes on, alone.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.5.3.4 (the procedure at the originator). It lets the last MPDU
    /// be tried once more, first and alone; that is left out here.
    pub(crate) fn agreement_ended<
        'id,
        P,
        E,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        let tid = queue.tid();
        let window = tid.select_mut(&mut self.link.windows);
        if window.is_none() {
            return;
        }
        *window = None;
        take_back(port);
        *tid.select_mut(&mut self.idle) = Idle::Never;
        let list = queue.list();
        if port.queue(list).out.get() != 0 {
            *tid.select_mut(&mut self.under) = Under::Ended;
        }
        withdraw_sent(port, list, events);
    }

    /// `tid`, whose agreement began at the number its request named, has nothing in
    /// the port: what went since, a frame of the controller's, is behind the window.
    pub(crate) fn begins(&mut self, tid: WmmUserPriority) {
        if let Some(next) = self.numbers.next(tid)
            && window_head(self, tid).is_some_and(|head| head != next)
        {
            self.passed(tid, next);
        }
    }

    /// The TIDs whose data was laid and that have no agreement.
    pub(crate) const fn wants(&self) -> Priorities {
        self.wants
    }

    /// A BlockAck of `tid` came at `now`.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.5.4 (what resets the inactivity timer at the originator).
    #[optimize(speed)] pub(crate) fn block_ack_came(&mut self, tid: WmmUserPriority, now: Instant) {
        if let Idle::After { since, .. } = tid.select_mut(&mut self.idle) {
            *since = now;
        }
    }

    /// The first moment at which an agreement of the TIDs `of` was idle for as long as it may.
    pub(crate) fn idle_until(&self, of: Priorities) -> Option<Instant> {
        let until = |tid: WmmUserPriority| tid.select(&self.idle).until();
        of.each().filter_map(until).min()
    }

    /// The TIDs of `of` whose agreements were idle at `now` for as long as they may.
    pub(crate) fn idle(&self, of: Priorities, now: Instant) -> Priorities {
        let over = |tid: &WmmUserPriority| {
            let until = tid.select(&self.idle).until();
            until.is_some_and(|until| until <= now)
        };
        of.each()
            .filter(over)
            .fold(Priorities::EMPTY, Priorities::with)
    }

    /// The first TID of which a BlockAckReq is owed, and its window's start.
    #[optimize(speed)] pub(crate) fn bar_owed(&self) -> Option<(WmmUserPriority, SequenceNumber)> {
        let windows = WmmUserPriority::ALL.into_iter().zip(&self.link.windows);
        windows
            .filter_map(|(tid, window)| Some((tid, window.as_ref()?)))
            .find(|(_, window)| window.request == BlockAckReq::Owed)
            .map(|(tid, window)| (tid, window.head))
    }

    /// The peer answered: a BlockAckReq that it had not is owed again.
    #[optimize(speed)] pub(crate) fn answers(&mut self) {
        let _: AsksAgain = is_here(&mut self.link.windows);
    }

    /// Its generation, which the records of its frames carry.
    pub(crate) const fn serial(&self) -> LinkSerial {
        self.generation
    }
}

/// Whether a BlockAckReq is owed that was not before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AsksAgain {
    Yes,
    No,
}

/// The peer of `windows` is here, as an answer or a frame of its says: a BlockAckReq that it had
/// not answered is owed again.
pub(crate) fn is_here(windows: &mut [Option<TxWindow>; 8]) -> AsksAgain {
    let mut asks = AsksAgain::No;
    for window in windows.iter_mut().flatten() {
        if window.request == BlockAckReq::Unanswered {
            window.request = BlockAckReq::Owed;
            asks = AsksAgain::Yes;
        }
    }
    asks
}

/// The head of the window of `tid` of `linked`, when it has an agreement.
fn window_head<X>(linked: &Linked<X>, tid: WmmUserPriority) -> Option<SequenceNumber> {
    tid.select(&linked.link.windows).map(|window| window.head)
}

/// What a chain contends by: its interface's BSS, and the contention window of its category.
pub(crate) struct Air<'a, K> {
    bss: &'a BssData<K>,
    policy: ProtectionPolicy,
    window: ContentionWindow<K>,
    /// By when what goes to the interface's peers has to end.
    ends: Ends,
}

/// What the frames of a link to one device are sealed with, once its interface's rule says how: nothing, or the
/// numbers of its key.
pub enum Seals<'k> {
    Open,
    Ccmp(&'k mut KeyNumbers),
}

impl<'k> Seals<'k> {
    /// By the interface's `rule`, with the link's `key` where it has one installed: `None` where nobody said how, or a
    /// protected link has no key.
    #[optimize(speed)] pub fn of(rule: RuleIs, key: impl FnOnce() -> Option<&'k mut KeyNumbers>) -> Option<Self> {
        match (rule, rule.protection()) {
            (RuleIs::Off, _) => None,
            (RuleIs::Set(_), LinkProtection::Open) => Some(Self::Open),
            (RuleIs::Set(_), LinkProtection::Ccmp) => key().map(Self::Ccmp),
        }
    }

    /// How the link's data is protected by it.
    const fn protection(&self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Ccmp(_) => LinkProtection::Ccmp,
        }
    }
}

/// Why a frame that the network wrote was not laid: it is lost, and its buffer is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotTaken {
    /// Its link, its link's key or its interface's rule left while the network wrote it
    /// ([`DataLoss::LeftBehind`]). One that came since is not the buffer's: the port says so of that
    /// ([`NotLaid::Disowned`]).
    LeftBehind,
    /// It is refused for what it is.
    Refused(IntakeRefusal),
}

impl From<NotLaid<IntakeRefusal>> for NotTaken {
    fn from(why: NotLaid<IntakeRefusal>) -> Self {
        match why {
            NotLaid::Disowned => Self::LeftBehind,
            NotLaid::Refused(refusal) => Self::Refused(refusal),
        }
    }
}

/// Why a frame of the network's is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntakeRefusal {
    /// An EAPOL frame from an access point's network: what a client is sent
    /// of EAPOL is the controller's alone (Wi-Fi Alliance WPA3 Specification
    /// 4.0, 14.9).
    ForwardedEapol,
    /// A frame to one device, raised for an access point's group: the group's key would open it
    /// to everybody.
    NotToAGroup,
    /// The key's packet numbers are used up.
    PacketNumberExhausted,
}

/// Why no buffer is lent for a queue's next frame now, and so what frees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waits {
    /// The plane holds no link of its peer.
    Link,
    /// What is laid and lent for it fills its next publication: the category's next settlement
    /// frees it.
    Queue,
}

/// How a publication goes on the air, as the plane planned it; the caller
/// gives it its rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PpduKind {
    /// One MPDU, which solicits an ACK of one device and none of a group.
    Single,
    /// An A-MPDU under the TID's agreement.
    Aggregate,
}

/// The publication the plane plans: the caller's rate plan answers it in
/// the kind it asks ([`PlanRates`], [`DataPlane::publish`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PpduPlan<const PEERS: usize> {
    /// The queue of its frames: their peer and TID.
    pub queue: QueueId<PEERS>,
    /// Single MPDU or A-MPDU.
    pub kind: PpduKind,
}

impl<const PEERS: usize> PpduPlan<PEERS> {
    /// Of a single MPDU of the network's data of `queue`.
    pub(crate) const fn data(queue: QueueId<PEERS>) -> Self {
        Self {
            queue,
            kind: PpduKind::Single,
        }
    }
}

/// The retry plan of a data MPDU that goes alone, by whom it goes to. Who is one device acknowledges
/// each of its frames. A group does not, and answers no RTS (IEEE Std 802.11-2024, 10.3.6).
pub enum DataPlan<'c, K> {
    /// To a group: at non-HT rates.
    Group(RetryPlan<LegacyPortRate<'c, K>>),
    /// To one peer.
    Peer(RetryPlan<PortRate<'c, K>>),
}

impl<'c, K> DataPlan<'c, K> {
    /// The next transmission of a frame after `tries`; `None` when the plan has no more. All its
    /// attempts are counted against the plan. The stage goes by those alone in which the frame
    /// was on the air: an RTS that found no answer, or a slot that another queue took, says nothing
    /// of the rate.
    #[optimize(speed)] fn next(&self, tries: Tries) -> Option<SingleAt<'c, K>> {
        #[optimize(speed)] fn rate<R: Copy>(plan: &RetryPlan<R>, tries: Tries) -> Option<R> {
            plan.rate_at(tries.sent())
                .filter(|_| u16::from(tries.singles()) < plan.transmissions())
        }
        match self {
            Self::Group(plan) => rate(plan, tries).map(SingleAt::Unanswered),
            Self::Peer(plan) => rate(plan, tries).map(SingleAt::Acked),
        }
    }
}

/// The rates of the plane's publications, asked by the kind the plane
/// planned: a single MPDU's retry plan, whose stage the frame's single
/// transmissions pick, asked at each publication, or an
/// aggregate's rate, of the peer whose link keeps `X`. Each answers its own kind, so no answer
/// is of a kind the plane did not ask. Its rates are of the call `'c` in which the publication goes
/// ([`PortRates::on_channel`](oer_protocols_ieee80211_contracts_lower_mac::PortRates::on_channel)).
pub trait PlanRates<'c, K, X, const PEERS: usize> {
    /// The plan of a single MPDU of `plan`, no wider than `widest`: a linked peer has a rate that the channel
    /// carries, so there is always one. It says whether the data is a group's.
    fn single(&mut self, kept: &X, plan: PpduPlan<PEERS>, widest: Widest) -> DataPlan<'c, K>;
    /// The rates of an aggregate of `plan`, no wider than `widest`; `None` when the policy sends no
    /// aggregate now, and the list's head goes as a single MPDU.
    ///
    /// The answer may stay unused: the frame after the head may not fit what
    /// the rate sends in the aggregate's time, and the head goes as a single
    /// MPDU then, or what goes ahead of it may not let it be so wide, and it is asked again. So a policy changes nothing by being asked: it learns of
    /// an aggregate at its end.
    fn aggregate(
        &mut self,
        kept: &X,
        plan: PpduPlan<PEERS>,
        widest: Widest,
    ) -> Option<AggregateRates<'c, K>>;
}

/// An aggregate's rates, as the peer's controller answers them.
pub struct AggregateRates<'c, K> {
    /// The aggregate's rate.
    pub rate: AmpduRate<'c, K>,
}

/// What a chain's end teaches the peer's rate controller, in the form it
/// reads: a single MPDU's that left with it, with its ACK evidence `A`, or an A-MPDU's with
/// its BlockAck evidence `B` and tally.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateLesson<A, B, D> {
    /// An MPDU of the network's data that went alone left.
    Single {
        /// How often it was on the air alone.
        attempts: NonZeroU16,
        /// How it left.
        left: AloneLeft<A>,
    },
    /// An A-MPDU of the network's data ended.
    Aggregate {
        /// Its subframes and those the BlockAck acknowledged.
        tally: BlockAckTally,
        /// How it ended.
        outcome: AggregateOutcome<B, D>,
    },
}

/// What of a queue goes, and under what.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Order {
    pub form: Form,
    /// What the interface's receive rule is, which says how its links are protected.
    pub rule: RuleIs,
    /// The key of its link that is installed now; none of an open link's. A sealed frame of
    /// another installation does not go.
    pub key: Option<KeySerial>,
}

/// How much of a queue a publication takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    /// What its agreement lets: an aggregate, or one MPDU.
    Fits,
    /// The same, once as many frames wait as it lets, and nothing before.
    Whole,
    /// One MPDU, to a client that sleeps and polled, or to the group: whether more of theirs
    /// waits.
    Alone(BufferedTraffic),
    /// The frame of the controller's, once it is the first that waits, and no data: of a link that
    /// is held.
    Given,
}

/// What a chain's start asks for: the time, its rates and its backoff.
pub struct Starting<'a, R, D> {
    pub now: Instant,
    pub rates: &'a mut R,
    pub draws: &'a mut D,
}

/// What a publication did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Publishing {
    /// A chain went on the air.
    Went,
    /// No chain went, and a frame that waited was dropped: its place is free
    /// for the next.
    Dropped,
    /// Nothing: no list had a chain to send.
    Nothing,
}

impl Publishing {
    /// What the two did together.
    #[optimize(speed)] pub(crate) const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, did) | (did, Self::Nothing) => did,
            (Self::Dropped, Self::Dropped) => Self::Dropped,
            (Self::Went, _) | (_, Self::Went) => Self::Went,
        }
    }
}

/// An interface's data plane: plain data of its BSS and of its `COUNT`
/// peers, of role `I` on a port whose capabilities are `K`; `X`
/// is what its holder keeps of a linked peer. The one table of the peers, by the
/// interface's own names ([`PeerOf`]); a radio may have more of them. The
/// port holds the frames.
pub struct DataPlane<'r, K, X, I, const COUNT: usize> {
    bss: BssData<K>,
    /// The interface's dot11RTSThreshold.
    rts: RtsThreshold,
    /// Each access category's contention window, the exponent its next start
    /// draws in (IEEE Std 802.11-2024, 10.23.2.2): of the interface, whoever
    /// the chain goes to.
    windows: ByCategory<ContentionWindow<K>>,
    /// The generation of the last link made.
    generation: LinkSerial,
    /// The interface's own sequence space: its management frames, its data to a peer without
    /// QoS and to the group. It goes on from link to link and from run to run.
    pub(crate) own: SequenceCounter,
    /// The peers' links, at each of whom that changed a pass looks ([`PeerTable`]).
    peers: PeerTable<Occupied<'r, [Linkage<X>; COUNT]>, COUNT>,
    /// The places of the table that have a link: a walk goes over them alone, so that a pass costs
    /// the peers that are linked. [`Self::link`] and [`Self::stop`] alone write it, with the place.
    links: PeerSet<COUNT>,
    /// When the network is silent next, or is now: a station's alone, and of none that is over.
    quiet: NetworkQuiet,
    role: PhantomData<fn() -> I>,
}

/// The place of a [`DataPlane`]'s table of peers.
pub struct PlaneRoom<X, const COUNT: usize>(MaybeUninit<[Linkage<X>; COUNT]>);

impl<X, const COUNT: usize> PlaneRoom<X, COUNT> {
    /// Nothing lies in it.
    pub const EMPTY: Self = Self(MaybeUninit::uninit());
}

impl<'r, K: Ieee80211Capabilities, X, I: InterfaceRole, const COUNT: usize>
    DataPlane<'r, K, X, I, COUNT>
{
    /// The plane of `bss`, no peer linked, its table made in `room`. Each access category's window
    /// starts at its ECWmin.
    pub fn new(
        PlaneRoom(room): &'r mut PlaneRoom<X, COUNT>,
        bss: BssData<K>,
        rts: RtsThreshold,
    ) -> Self {
        Self {
            rts,
            windows: ByCategory::from_fn(|category| bss.edca.least(category)),
            bss,
            generation: LinkSerial::BEFORE_ANY,
            own: SequenceCounter::new(SequenceNumber::ZERO),
            peers: PeerTable::new(Occupied::fill(
                room,
                const { [const { Linkage::Unlinked }; COUNT] },
            )),
            links: PeerSet::EMPTY,
            quiet: NetworkQuiet::No,
            role: PhantomData,
        }
    }

    /// The interface joined `bss`: each access category's window starts at
    /// its ECWmin.
    pub fn join(&mut self, bss: BssData<K>) {
        self.windows = ByCategory::from_fn(|category| bss.edca.least(category));
        self.bss = bss;
        self.quiet = NetworkQuiet::No;
    }

    /// The radio stopped, every link ended: each access category's window is as before the
    /// first run, at its ECWmin (IEEE Std 802.11-2024, 10.23.2.2).
    pub(crate) fn rest(&mut self) {
        self.windows = ByCategory::from_fn(|category| self.bss.edca.least(category));
        self.quiet = NetworkQuiet::No;
    }

    /// The network is silent in `quiet` next, and in nothing that was said before.
    pub(crate) const fn quiet_is(&mut self, quiet: Option<QuietInterval>) {
        self.quiet = NetworkQuiet::of(quiet);
    }

    /// It is `now`: an interval that is over binds nothing any more.
    #[optimize(speed)] pub(crate) fn quiet_passes(&mut self, now: Instant) {
        self.quiet.passes(now);
    }

    /// Whether the network is silent, as of the last [`Self::quiet_passes`].
    #[optimize(speed)] pub(crate) fn is_quiet(&self) -> bool {
        self.its_quiet().runs()
    }

    /// The network's intervals: an access point's own has none that it is told of, and is not asked.
    #[optimize(speed)] fn its_quiet(&self) -> NetworkQuiet {
        match I::ROLE {
            VifRole::Station => self.quiet,
            VifRole::AccessPoint => NetworkQuiet::No,
        }
    }

    /// When the interval is over that binds what waits, or will.
    #[optimize(speed)] pub(crate) fn quiet_until(&self) -> Option<Instant> {
        self.its_quiet().until()
    }

    /// By when an exchange with anybody on the channel `on` has to end.
    pub(crate) fn ends_on(&self, on: Channel) -> Ends {
        self.its_quiet().ends_on(on)
    }

    /// The places of the peers that are linked.
    #[optimize(speed)] pub(crate) const fn linked_peers(&self) -> PeerSet<COUNT> {
        self.links
    }

    /// The peers that are linked, in their order.
    pub(crate) fn links(&self) -> impl Iterator<Item = PeerOf<I, COUNT>> + use<K, X, I, COUNT> {
        self.links.each().map(PeerOf::of_index)
    }

    /// At whom a pass looks ([`PeerTable`]).
    #[optimize(speed)] pub(crate) fn looks(&self) -> PeerSet<COUNT> {
        self.peers.looks()
    }

    /// Who has nothing but a time.
    #[optimize(speed)] pub(crate) fn timed(&self) -> PeerSet<COUNT> {
        self.peers.timed()
    }

    /// Look at whoever changed: a place without a link is plain, and a linked peer is as `found` says.
    #[optimize(speed)] pub(crate) fn find(&mut self, found: impl Fn(&Linked<X>) -> Found) {
        self.peers.find(|place| match place {
            Linkage::Linked(linked) => found(linked),
            Linkage::Unlinked => Found::Plain,
        });
    }

    /// Each linked peer, in their order.
    pub(crate) fn each(&self) -> impl Iterator<Item = (PeerOf<I, COUNT>, &Linked<X>)> {
        self.links()
            .filter_map(|peer| Some((peer, self.linked(peer)?)))
    }

    /// `peer`, when it is linked.
    #[optimize(speed)] pub(crate) fn linked(&self, peer: PeerOf<I, COUNT>) -> Option<&Linked<X>> {
        match self.peers.place(peer.index()) {
            Linkage::Linked(linked) => Some(linked),
            Linkage::Unlinked => None,
        }
    }

    /// The same, lent.
    #[optimize(speed)] pub(crate) fn linked_mut(&mut self, peer: PeerOf<I, COUNT>) -> Option<&mut Linked<X>> {
        match self.peers.change(peer.index()) {
            Linkage::Linked(linked) => Some(linked),
            Linkage::Unlinked => None,
        }
    }

    /// The same, with the interface's own sequence space.
    pub(crate) fn numbered(
        &mut self,
        peer: PeerOf<I, COUNT>,
    ) -> Option<(&mut Linked<X>, &mut SequenceCounter)> {
        match self.peers.change(peer.index()) {
            Linkage::Linked(linked) => Some((linked, &mut self.own)),
            Linkage::Unlinked => None,
        }
    }

    /// `peer`'s link, when it has one.
    #[optimize(speed)] pub fn link_of(&self, peer: PeerOf<I, COUNT>) -> Option<&PeerLink> {
        self.linked(peer).map(|linked| &linked.link)
    }

    /// The first linked peer of which `is` says so, lent.
    #[optimize(speed)] fn first_mut(
        &mut self,
        is: impl Fn(&Linked<X>) -> bool,
    ) -> Option<(PeerOf<I, COUNT>, &mut Linked<X>)> {
        let first = self.peers.change_first(self.links, |place| match place {
            Linkage::Linked(linked) => is(linked),
            Linkage::Unlinked => false,
        });
        match first? {
            (at, Linkage::Linked(linked)) => Some((PeerOf::of_index(at), linked)),
            (_, Linkage::Unlinked) => None,
        }
    }

    /// The linked peer at `address`.
    pub(crate) fn at(&self, address: Eui48) -> Option<(PeerOf<I, COUNT>, &Linked<X>)> {
        self.each()
            .find(|(_, linked)| linked.link.ends.receiver() == address)
    }

    /// The same peer, lent.
    #[optimize(speed)] pub(crate) fn at_mut(&mut self, address: Eui48) -> Option<(PeerOf<I, COUNT>, &mut Linked<X>)> {
        self.first_mut(|linked| linked.link.ends.receiver() == address)
    }

    /// Take the next number of the interface's own space.
    pub(crate) const fn number(&mut self) -> SequenceNumber {
        self.own.take()
    }

    /// The plane's whole state, for the engine's search, `kept` naming what
    /// is kept of a peer.
    #[cfg(test)]
    pub(crate) fn key(&self, kept: impl Fn(&X) -> std::string::String) -> std::string::String {
        let mut key = std::format!(
            "{:?}|{:?}|{:?}|{:?}",
            self.bss,
            self.windows,
            self.generation,
            self.own.peek()
        );
        for peer in PeerOf::<I, COUNT>::every().map(|peer| self.peers.place(peer.index())) {
            key.push_str(&match peer {
                Linkage::Unlinked => "|free".into(),
                Linkage::Linked(linked) => std::format!(
                    "|{:?} {:?} {:?} {:?} {}",
                    linked.link,
                    linked.numbers.state_key(),
                    linked.generation,
                    (linked.let_go, linked.wants, linked.idle, linked.held),
                    kept(&linked.kept)
                ),
            });
        }
        key
    }

    /// The TID an MSDU of user priority `priority` goes in to `peer`: its
    /// admitted user priority on a QoS link, UP0 otherwise; `None` without a
    /// link or an admitted access category.
    #[optimize(speed)] pub fn tid(
        &self,
        peer: PeerOf<I, COUNT>,
        priority: WmmUserPriority,
    ) -> Option<WmmUserPriority> {
        match self.link_of(peer)?.ends.peer_qos() {
            PeerQos::Qos => {
                AcAdmission::from_edca(self.bss.edca.get().wmm()).admitted_user_priority(priority)
            }
            PeerQos::NonQos => Some(WmmUserPriority::UP0),
        }
    }

    /// The operational window of `queue`.
    pub fn window(&self, queue: QueueOf<I, COUNT>) -> Option<TxWindow> {
        *queue.tid().select(&self.link_of(queue.peer())?.windows)
    }

    /// The first TID of `peer` whose recipient is owed a BlockAckReq, and the head of its window,
    /// which the request goes to.
    #[optimize(speed)] pub fn bar_owed(&self, peer: PeerOf<I, COUNT>) -> Option<(WmmUserPriority, SequenceNumber)> {
        self.linked(peer)?.bar_owed()
    }

    /// The peer whose link is of the generation `serial`, while it holds.
    pub(crate) fn of_serial(&self, serial: LinkSerial) -> Option<(PeerOf<I, COUNT>, &Linked<X>)> {
        self.each().find(|(_, linked)| linked.generation == serial)
    }

    /// The same peer, lent.
    pub(crate) fn of_serial_mut(
        &mut self,
        serial: LinkSerial,
    ) -> Option<(PeerOf<I, COUNT>, &mut Linked<X>)> {
        self.first_mut(|linked| linked.generation == serial)
    }

    /// The BSS the interface's chains contend by.
    pub(crate) const fn bss(&self) -> &BssData<K> {
        &self.bss
    }

    /// What goes ahead of the interface's chains.
    pub(crate) const fn policy(&self) -> ProtectionPolicy {
        ProtectionPolicy::new(self.bss.protection, self.rts)
    }

    /// The contention of the interface's next chain in `category`.
    pub(crate) fn contending(&self, category: WmmAccessCategory) -> Contending<'_, K> {
        Contending {
            edca: &self.bss.edca,
            category,
            window: *self.windows.at(category),
        }
    }

    /// `peer` has `link` from `now` on, its holder keeping `kept` of it: every frame laid for it before is of an
    /// ended link. Its caller links a peer that is free, and ends the link ([`Self::stop`]) before it frees it.
    pub fn link(&mut self, peer: PeerOf<I, COUNT>, link: NewLink, kept: X, now: Instant) {
        // The numbers wrap. One that a linked peer has, linked for so long, is passed over, and so
        // is the one before any, which names no link: of the numbers behind this one no more are
        // passed than there are peers and that one.
        let mut next = self.generation.next();
        for _ in 0..=COUNT {
            if next == LinkSerial::BEFORE_ANY || self.of_serial(next).is_some() {
                next = next.next();
            }
        }
        self.generation = next;
        *self.peers.change(peer.index()) =
            Linkage::Linked(Linked::new(link, self.generation, kept, now));
        self.links.insert(peer.index());
    }

    /// The interface's chains go by `bss` from now on, its rules of the air as an access point's
    /// beacons announced them. Each access category's window is held inside its new
    /// bounds; a chain on the air keeps the contention it started with, and
    /// the next start contends by the new set.
    ///
    /// What is ready was made by the old: it is taken back, but not for a word that says the same.
    pub fn follow<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        bss: BssData<K>,
        port: &mut P,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        if self.bss == bss {
            return;
        }
        take_back(port);
        let edca = bss.edca;
        self.bss = bss;
        for (category, window) in self.windows.each_mut() {
            *window = edca.within(category, *window);
        }
    }

    /// The protection facts of the interface's BSS are these from now on.
    pub(crate) fn protects<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        protection: BssProtection,
        port: &mut P,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        if self.bss.protection != protection {
            take_back(port);
        }
        self.bss.protection = protection;
    }

    /// The window of `category` after a chain of it ended as `next` says.
    #[optimize(speed)] pub(crate) fn contended(&mut self, category: WmmAccessCategory, next: NextWindow) {
        let window = self.windows.at_mut(category);
        *window = match next {
            NextWindow::Least => self.bss.edca.least(category),
            NextWindow::GivenUp => self.bss.edca.given_up(category),
            NextWindow::Widened => self.bss.edca.widened(category, *window),
            NextWindow::Stays => *window,
        };
    }

    /// End `peer`'s link: every frame of it that waits in the port is
    /// withdrawn, left behind, and the link's place, its agreements' windows
    /// with it, is free again. A chain on the air settles at its end, its
    /// frames leaving without a lesson.
    pub fn stop<'id, P, E, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        *self.peers.change(peer.index()) = Linkage::Unlinked;
        self.links.remove(peer.index());
        for tid in WmmUserPriority::ALL {
            withdraw_waiting(port, peer.queue(tid).id(), events, |_| {});
        }
    }

    /// Withdraw every frame of `peer` that waits in the port, keeping the
    /// link: the frames written under the link's key before a new one
    /// replaces it carry that key's packet numbers. Each is left behind. What
    /// went, a TID each, in [`WmmUserPriority::select`]'s order. Its caller
    /// waited for every chain written under the key to end.
    pub fn withdraw_unpublished<
        'id,
        P,
        E,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &self,
        peer: PeerOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) -> [Withdrawn; 8]
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        // `ALL` is in `select`'s order: the array is each TID's.
        WmmUserPriority::ALL.map(|tid| withdraw_queue(peer.queue(tid).id(), port, events))
    }

    /// Whether a buffer may be lent for the next frame of `queue`, and how long its
    /// front is: `queue`'s link has it, and one publication of an access category is laid
    /// behind the chain it has out, past its TID's window too: the publication holds that. What is lent counts as what is laid: it comes back as
    /// frames, in their order. A `rival`, another queue of the category, holds it back
    /// while a frame of it waits or is being written.
    ///
    /// # Errors
    ///
    /// What the queue waits for.
    #[optimize(speed)] pub fn may_lend<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &P,
        queue: QueueOf<I, COUNT>,
        rule: RuleIs,
    ) -> Result<FrontLength, Waits>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let linked = self.linked(queue.peer()).ok_or(Waits::Link)?;
        linked.may_lend(port, queue.id(), rule)
    }

    /// Lay the frame the network wrote in `room`, of `payload` octets behind its
    /// Ethernet header, as one MPDU of the queue the buffer was lent for: the front goes
    /// over the header, with the next sequence number of the TID and, on a protected
    /// link, the CCMP header of the next packet number of its key, which lies in `place`. Both are drawn
    /// here, so none is drawn for a buffer that comes back unused. `seals` is what the link seals with, none where
    /// its key or its interface's rule left.
    ///
    /// # Errors
    ///
    /// [`NotTaken`]: the frame is lost. No number was drawn but the packet number of a
    /// frame that finds none left.
    #[optimize(speed)] pub fn lay<
        'id,
        P,
        const MSDU: usize,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        peer: PeerOf<I, COUNT>,
        room: P::Room,
        payload: Length<MSDU>,
        now: Instant,
        (place, seals): (ChainKey, Option<Seals<'_>>),
    ) -> Result<(), NotTaken>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let Self { peers, own, .. } = self;
        let (Linkage::Linked(linked), Some(seals)) = (peers.change(peer.index()), seals) else {
            port.unused(room);
            return Err(NotTaken::LeftBehind);
        };
        let protection = seals.protection();
        let number = |_: &EthernetHeader| match seals {
            Seals::Open => Ok(None),
            Seals::Ccmp(key) => {
                let drawn = key.draw(CcmpKeyId::PAIRWISE);
                drawn
                    .map(Some)
                    .map_err(|_| IntakeRefusal::PacketNumberExhausted)
            }
        };
        linked.lay::<I, _, MSDU, _, _, _>(
            port,
            own,
            room,
            payload,
            now,
            (place, protection, number),
        )
    }

    /// Publish the frames at the head of `queue` as `order` says, behind the open gate, or
    /// withdraw a head that is not to go any more. A frame to a client that polled says
    /// first whether more waits.
    #[optimize(speed)] pub(crate) fn attempt<
        'id,
        'c,
        P,
        R,
        E,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        queue: QueueOf<I, COUNT>,
        (order, given): (Order, Option<&mut Given<'c, K>>),
        starting: &mut Starting<'_, R, D>,
        events: &mut E,
    ) -> Attempt
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'c, K, X, PEERS>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let ends = self.its_quiet().ends();
        let Linkage::Linked(linked) = self.peers.change(queue.peer().index()) else {
            return Attempt::Waits;
        };
        let air = Air {
            bss: &self.bss,
            policy: ProtectionPolicy::new(self.bss.protection, self.rts),
            window: *self.windows.at(queue.category()),
            ends,
        };
        if order.form == Form::Whole && !linked.lies_whole(port, queue.id()) {
            return Attempt::Waits;
        }
        if let Form::Alone(more) = order.form {
            // The head's alone is read: the others are written as they go.
            linked.rewrite_head(queue.id(), port, |_, _, mpdu| {
                if let Some(field) = mpdu.first_chunk_mut::<2>() {
                    set_more_data(field, more);
                }
            });
        }
        linked.publish_head(port, air, queue.id(), (order, given), starting, events)
    }

    /// Make the frames of `queue` that wait ready behind the chain that its hardware queue has out.
    pub(crate) fn prepare<
        'id,
        'c,
        P,
        R,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        queue: QueueOf<I, COUNT>,
        order: Order,
        starting: &mut Starting<'_, R, D>,
    ) -> Prepared
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'c, K, X, PEERS>,
        D: BackoffSource,
    {
        let ends = self.its_quiet().ends();
        let Linkage::Linked(linked) = self.peers.change(queue.peer().index()) else {
            return Prepared::Nothing;
        };
        let air = Air {
            bss: &self.bss,
            policy: ProtectionPolicy::new(self.bss.protection, self.rts),
            window: *self.windows.at(queue.category()),
            ends,
        };
        linked.prepare(port, air, queue.id(), order, starting)
    }

    /// How the chain `ready` of `queue` starts at `now`, behind one of its category that was
    /// acknowledged whole: with the least window where that one was of `role`, this interface, whose
    /// window its settlement sets so, and with the interface's own behind another's. `None`: a frame
    /// of it outlived its time, or it would not end before its network's next interval of silence.
    ///
    /// Its frames lie in the order of their times, so the last has the most left.
    pub(crate) fn starts<Q>(
        &self,
        queue: QueueOf<I, COUNT>,
        ready: &Frames<'_, Q, Frame>,
        role: VifRole,
        now: Instant,
        draws: &mut impl BackoffSource,
    ) -> Option<Start<K>> {
        let linked = self.linked(queue.peer())?;
        let category = queue.category();
        let edca = &self.bss.edca;
        if expired(ready.head, linked.let_go, now, edca.msdu_lifetime(category)) {
            return None;
        }
        // It was made ready with more time before an interval than is left now.
        let waits = self
            .its_quiet()
            .ends()
            .waits(now, || match ready.count.get() {
                1 => cost::longest_alone(ready.head.psdu),
                _ => linked.costs(category).map(AirTime::span),
            })?;
        let contending = Contending {
            edca,
            category,
            window: if role == I::ROLE {
                edca.least(category)
            } else {
                *self.windows.at(category)
            },
        };
        Some(Start {
            contention: contending.start(draws),
            lifetime: contending
                .lifetime(now, linked.let_go, ready.last, core::iter::empty())
                .min(waits),
        })
    }

    /// What a chain of the interface in `category` contends by.
    pub(crate) fn air(&self, category: WmmAccessCategory) -> Air<'_, K> {
        Air {
            bss: &self.bss,
            policy: self.policy(),
            window: *self.windows.at(category),
            ends: self.its_quiet().ends(),
        }
    }

    /// How a chain of the interface that ended is settled at `now`.
    #[optimize(speed)] pub(crate) const fn settling(&self, now: Instant) -> Settling<'_, K> {
        Settling::Running {
            now,
            edca: &self.bss.edca,
        }
    }

    /// What a settlement reads of `peer`'s link, when `record` is of it and it still holds.
    /// Its misses count: whether the peer slept its holder says.
    #[optimize(speed)] pub(crate) fn current(&self, queue: QueueOf<I, COUNT>, record: &Frame) -> Option<Holds> {
        self.linked(queue.peer())?.current(queue.tid(), record)
    }

    /// A chain of `queue` ended so: the category's window and the TID's move, and what its BlockAck
    /// said of numbers that never went is told.
    ///
    /// A recipient whose window went past all that was sent takes none of the TID's numbers before
    /// its start: what waits in the port, the chain's own frames with it, goes on from that number.
    #[optimize(speed)] pub(crate) fn settled<
        'id,
        P,
        A,
        B,
        D,
        E,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        queue: QueueOf<I, COUNT>,
        ended: &Ended<A, B, D, PEERS>,
        now: Instant,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        // The category's window moves at its chain's end, from the set the
        // link holds now.
        self.contended(queue.category(), ended.window);
        let tid = queue.tid();
        let Self { peers, own, .. } = self;
        let Linkage::Linked(linked) = peers.change(queue.peer().index()) else {
            return;
        };
        if ended.was == WasOnAir::Maybe
            && let Some(window) = tid.select_mut(&mut linked.link.windows)
        {
            window.newest = window.newest_with(*linked.given.at(queue.category()));
        }
        if ended.report.is_some() {
            linked.block_ack_came(tid, now);
        }
        // The last chain of an agreement that ended is over.
        *tid.select_mut(&mut linked.under) = Under::Runs;
        let Some(head) = ended.window_to else {
            return;
        };
        if ended.dropped == 0 {
            linked.advance(tid, head);
        } else {
            linked.passed(tid, head);
        }
        if ended.delivered != 0 {
            linked.answers();
        }
        let Some(window) = tid.select_mut(&mut linked.link.windows) else {
            return;
        };
        let Some(report) = ended.report else {
            return;
        };
        match Told::of(report, window.newest) {
            Told::OfThem(report) => {
                if let Some(early) = EarlyBits::of(report, window.newest) {
                    window.told_early(early);
                    report_overstated(events, tid, Overstated::Bits(early.count));
                }
            }
            Told::Past(start) => {
                let by = window.newest.forward_distance(start);
                report_overstated(events, tid, Overstated::Window(by));
                let mut next = SequenceCounter::new(start);
                linked.rewrite(queue.id(), port, |_, record, mpdu| {
                    record.sequence = next.take();
                    set_sequence_number(mpdu, record.sequence);
                });
                linked.advance(tid, start);
                // Never back: none of the numbers from the start on went.
                *linked.numbers.counter(tid, own) = next;
            }
        }
    }
}

/// What a chain is made of changes: each that is ready is none.
fn take_back<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(port: &mut P)
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    for category in WmmAccessCategory::ALL {
        port.unprepare(TxContender::Category(category));
    }
}

/// Tell `events` that a BlockAck of `tid` said more than was sent.
fn report_overstated(
    events: &mut impl EventSink<DataEvent>,
    tid: WmmUserPriority,
    what: Overstated,
) {
    report(events, || DataEvent::BlockAckOverstated { tid, what });
}

/// The plane of a station that is its radio's only interface: an engine asks the port itself.
impl<K: Ieee80211Capabilities, X> DataPlane<'_, K, X, Station, 1> {
    /// Publish each access category whose hardware queue is free, as
    /// `starting`'s rates give the plans theirs, behind the open gate: a head
    /// whose MSDU outlived its lifetime is withdrawn, expired, and its list
    /// asked again; a head whose single plan is shorter now than its
    /// transmissions is withdrawn at its retry limit. A withdrawn frame of a
    /// TID with a window moves the window past it and owes the recipient a
    /// BlockAckReq. A chain that goes contends by its category's AIFSN,
    /// TXOP limit and window, its backoff drawn as it starts.
    /// Of a category's queues with frames that wait, of the peers whose data
    /// `goes` gives an order for, `choose` names the one that goes. Whether a chain went
    /// ([`Publishing`]). The interface is its radio's only one: of several, the engine
    /// chooses.
    pub fn publish<'id, 'c, P, R, E, D, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        goes: impl Fn(Peer<1>) -> Option<Order>,
        choose: impl Fn(&QueueSet<1>) -> Option<QueueId<1>>,
        mut starting: Starting<'_, R, D>,
        events: &mut E,
    ) -> Publishing
    where
        P: EngineTx<'id, 1, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'c, K, X, 1>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let waits = |queue: QueueId<1>| goes(queue.peer()).is_some();
        publish_chosen(port, waits, choose, |port, queue| {
            let Some(order) = goes(queue.peer()) else {
                return Attempt::Waits;
            };
            let queue = QueueOf::alone(queue);
            self.attempt(port, gate, queue, (order, None), &mut starting, events)
        })
    }

    /// Settle the first chain the port ended, at `now`: its tally, its
    /// window moved, and a BlockAckReq owed when it dropped a frame under
    /// the TID's agreement. `None` while no chain ended.
    /// A kept single's end is the plan as it is now: lost once its
    /// attempts reach the `transmissions` that the plan has. The interface is its radio's only one.
    pub fn completed<'id, P, T, E, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        now: Instant,
        transmissions: T,
        events: &mut E,
    ) -> Option<Ended<P::Ack, P::BlockAck, P::Denial, 1>>
    where
        P: EngineTx<'id, 1, BYTES, FRAMES, Caps = K>,
        P::Ack: Copy,
        P::BlockAck: Copy,
        P::Denial: Copy,
        T: FnMut(PpduPlan<1>) -> u16,
        E: EventSink<DataEvent>,
    {
        let ended = settle_one(
            port,
            |_| self.settling(now),
            |queue, record| self.current(QueueOf::alone(queue), record),
            transmissions,
            OwnReads {
                settling: |_| self.settling(now),
                // Its caller writes nothing of its own.
                manner: |_, _: &Frame| None,
            },
            // Nobody makes a chain ready here.
            |_| None,
            events,
        )?;
        let Settled::Data(ended) = ended else {
            return None;
        };
        self.settled(QueueOf::alone(ended.queue), &ended, now, port, events);
        Some(ended)
    }
}

/// The radio stopped, every chain on the air ended by its stop: each is
/// settled, one a hardware queue, every frame of it lost with its fate
/// unknown.
pub(crate) fn rest_chains<'id, P, E, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &mut P,
    events: &mut E,
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    E: EventSink<DataEvent>,
{
    for _ in WmmAccessCategory::ALL {
        // At rest every frame leaves: no plan is read.
        let ended = settle_one(
            port,
            |_| Settling::Resting,
            |_: QueueId<PEERS>, _: &Frame| None,
            |_: PpduPlan<PEERS>| 0,
            OwnReads {
                settling: |_| Settling::Resting,
                manner: |_, _: &Frame| None,
            },
            // Nobody makes a chain ready here.
            |_| None,
            events,
        );
        if ended.is_none() {
            break;
        }
    }
}

/// The frame of the controller's that lies behind the data of a queue, and what a publication of
/// that queue does of it.
pub(crate) struct Given<'c, K> {
    pub(crate) going: Going<'c, K>,
    pub(crate) came: Came,
}

/// What a publication's head turned out to be.
#[derive(Clone, Copy, Debug)]
enum Head {
    /// The port has not asked yet.
    Asked,
    /// The MSDU of the head, of this number, outlived its lifetime: nothing
    /// goes, and it is withdrawn.
    Expired(SequenceNumber),
    /// The single plan of the head, of this number, is shorter now than its
    /// single transmissions: nothing goes, and it is withdrawn.
    RetryLimit(SequenceNumber),
    /// The head, of this number, is sealed and has no packet number of the key installed now:
    /// nothing goes, and it is withdrawn.
    OfAnotherKey(SequenceNumber),
    /// The head is the controller's, and goes alone behind this.
    Given(OwnId, SequenceNumber, Protection),
    /// The head goes alone behind this.
    Alone(SequenceNumber, Protection),
    /// The head began an aggregate, whose frames join it.
    Joining(Joining),
}

impl Head {
    /// The last number of the chain; none where the head does not go.
    #[optimize(speed)] const fn last(&self) -> Option<SequenceNumber> {
        match self {
            Self::Given(_, sequence, _) | Self::Alone(sequence, _) => Some(*sequence),
            Self::Joining(joining) => Some(joining.last),
            Self::Asked | Self::Expired(_) | Self::RetryLimit(_) | Self::OfAnotherKey(_) => None,
        }
    }
}

/// The publication of one TID, asked by the port of its list's records
/// ([`Publish`]).
struct Publication<'p, 'r, 'c, K, X, R, D, const PEERS: usize> {
    bss: &'p BssData<K>,
    policy: ProtectionPolicy,
    linked: &'p Linked<X>,
    queue: QueueId<PEERS>,
    rates: &'r mut R,
    form: Form,
    rule: RuleIs,
    /// The installation of the link's key now.
    key: Option<KeySerial>,
    /// How the frame that the controller has in this queue goes.
    going: Option<&'p Going<'c, K>>,
    now: Instant,
    /// By when the chain has to end.
    ends: Ends,
    /// How long a head that goes alone may wait for the air for that.
    waits: RemainingLifetime,
    head: Head,
    /// What a chain of the category contends by.
    contention: Contending<'p, K>,
    /// The source the start's backoff is drawn of.
    draws: &'r mut D,
    brand: PhantomData<fn(&'c ()) -> K>,
}

/// An access category's contention as its next start reads it: the link's
/// set, lent, and the category's window.
pub(crate) struct Contending<'e, K> {
    pub(crate) edca: &'e SupportedEdca<K>,
    pub(crate) category: WmmAccessCategory,
    pub(crate) window: ContentionWindow<K>,
}

impl<K> Clone for Contending<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for Contending<'_, K> {}

impl<K: Ieee80211Capabilities> Contending<'_, K> {
    /// `left` of the time that a frame has yet, as a chain is given it.
    pub(crate) fn left(self, left: Duration) -> RemainingLifetime {
        let whole = self.edca.msdu_lifetime(self.category);
        self.edca
            .remaining(self.category, whole.saturating_sub(left))
    }

    /// The contention of one start, its backoff drawn of `draws`.
    #[optimize(speed)] pub(crate) fn start(self, draws: &mut impl BackoffSource) -> Contention<K> {
        self.edca
            .contention(self.category, self.window, draws.draw())
    }

    /// The time the frames of a chain, `head` and then `rest`, of a link whose data was let go
    /// at `let_go`, have left to live at `now`: the largest remaining lifetime among them, so that
    /// a port's cut of a chain waiting on its queue takes no frame before
    /// its own lifetime; a frame of a shorter one is dropped at the
    /// settlement.
    #[optimize(speed)] pub(crate) fn lifetime<'r>(
        self,
        now: Instant,
        let_go: Instant,
        head: &'r Frame,
        rest: impl Iterator<Item = &'r Frame>,
    ) -> RemainingLifetime {
        let left = |frame: &Frame| {
            let age = now.saturating_duration_since(frame.could_go(let_go));
            self.edca.remaining(self.category, age)
        };
        rest.fold(left(head), |most, frame| most.max(left(frame)))
    }
}

/// What goes ahead of a frame of `psdu` that goes alone at `stage`: as `policy` selects it, and as
/// the frame's own time settles it.
#[optimize(speed)] pub(crate) fn alone<K>(
    policy: ProtectionPolicy,
    stage: SingleAt<'_, K>,
    psdu: PsduOctets,
) -> (Ahead, Protection) {
    let (rate, response) = (stage.plain().rate(), stage.response());
    let ahead = policy.select(ProtectedPpdu {
        rate,
        receiver: TxReceiver::of(response),
        psdu: TxPsdu::Mpdu(psdu),
    });
    let protection = ahead.protection(psdu, |threshold, answered| {
        cost::txop(rate, psdu, (response, answered), threshold)
    });
    (ahead, protection)
}

/// How long the exchange of a frame of `psdu` lasts that goes alone at `stage` behind `protection`.
pub(crate) fn alone_air<K>(
    stage: SingleAt<'_, K>,
    protection: Protection,
    psdu: PsduOctets,
) -> Option<Duration> {
    cost::exchange((stage.plain().rate(), protection), psdu, stage.response())
}

/// What `ask` answers of a PPDU as wide as `widest`, or of one of 20 MHz where nothing wider may
/// go behind what goes ahead of it. The second is asked anew: at 20 MHz the network may ask for
/// less.
#[optimize(speed)] fn no_wider_than_behind<T>(
    widest: Widest,
    mut ask: impl FnMut(Widest) -> Option<(T, Ahead)>,
) -> Option<(T, Ahead)> {
    let (what, ahead) = ask(widest)?;
    match (widest, ahead.behind()) {
        (Widest::Mhz20, _) | (_, Widest::Channel) => Some((what, ahead)),
        (Widest::Channel, Widest::Mhz20) => ask(Widest::Mhz20),
    }
}

/// An aggregate's frames as they join: the bound and window they join under,
/// and what joined. They are the list's, so of the head's TID and link.
#[derive(Clone, Copy, Debug)]
struct Joining {
    /// The rate it goes at, and what goes ahead of it.
    rate: PhyRate,
    ahead: Ahead,
    /// Whose packet number the head has.
    number: PacketNumberOf,
    window: TxWindow,
    limit: PpduLimit,
    /// The least octets between two subframes' starts.
    minimum: SubframeDistance,
    count: usize,
    /// The number of the last that joined.
    last: SequenceNumber,
    length: AmpduLength,
}

impl Joining {
    /// The aggregate's length with `record`, when it joins: under the head's key, inside the
    /// window, within the bound.
    #[optimize(speed)] fn with(&self, record: &Frame) -> Option<AmpduLength> {
        // EAPOL goes by a plan of its own, so alone.
        if !matches!(record.what, What::Msdu(_))
            || record.number != self.number
            || self.window.ahead(record.sequence)
            || self.window.doubts(record.sequence)
            || self.count >= self.limit.subframes()
        {
            return None;
        }
        let empty = self.length.empty_delimiters(self.minimum);
        let length = self.length.with(empty, record.psdu);
        (length.octets() <= self.limit.octets()).then_some(length)
    }

    /// How many frames of the length of these the bound holds.
    #[optimize(speed)] fn held(&self) -> u8 {
        let frames = u32::try_from(self.count).unwrap_or(u32::MAX);
        let octets = u64::from(self.limit.octets().get()).saturating_mul(frames.into());
        let held = octets.checked_div(self.length.octets().get().into());
        held.and_then(|held| u8::try_from(held).ok())
            .unwrap_or(u8::MAX)
    }

    /// What one attempt of it costs the air; none where that cannot be told.
    #[optimize(speed)] fn cost(&self) -> Option<AirTime> {
        self.exchange().and_then(AirTime::of)
    }

    /// How long its exchange lasts.
    #[optimize(speed)] fn exchange(&self) -> Option<Duration> {
        let phy = (self.rate, self.protection());
        cost::exchange(phy, self.length.octets(), TxResponse::BlockAck)
    }

    /// What goes ahead of the aggregate as long as it is now.
    #[optimize(speed)] fn protection(&self) -> Protection {
        let psdu = self.length.octets();
        self.ahead.protection(psdu, |threshold, answered| {
            let answer = (TxResponse::BlockAck, answered);
            cost::txop(self.rate, psdu, answer, threshold)
        })
    }

    /// `record` joins when it fits: counted.
    #[optimize(speed)] fn join(&mut self, record: &Frame) -> Joins {
        let Some(length) = self.with(record) else {
            return Joins::No;
        };
        self.count = self.count.saturating_add(1);
        self.last = record.sequence;
        self.length = length;
        Joins::Yes
    }
}

impl<K, X, R, D, const PEERS: usize> Publication<'_, '_, '_, K, X, R, D, PEERS> {
    /// How long a frame of `psdu` that goes alone at `stage` behind `protection` may wait, when it may
    /// begin now.
    #[optimize(speed)] fn ends_in_time(
        &self,
        stage: SingleAt<'_, K>,
        protection: Protection,
        psdu: PsduOctets,
    ) -> Option<RemainingLifetime> {
        self.ends
            .waits(self.now, || alone_air(stage, protection, psdu))
    }
}

impl<'c, K, X, R, D, const PEERS: usize> Publish<'c, Frame, K>
    for Publication<'_, '_, 'c, K, X, R, D, PEERS>
where
    K: Ieee80211Capabilities,
    R: PlanRates<'c, K, X, PEERS>,
    D: BackoffSource,
{
    #[optimize(speed)] fn contention(&mut self) -> Contention<K> {
        self.contention.start(self.draws)
    }

    #[optimize(speed)] fn lifetime<'f>(
        &mut self,
        head: &'f Frame,
        rest: impl Iterator<Item = &'f Frame>,
    ) -> RemainingLifetime {
        let left = match (self.going, head.what) {
            (Some(going), What::Own(..)) => going.lifetime(self.contention, self.now),
            (_, What::Own(..) | What::Msdu(_)) => {
                let let_go = self.linked.let_go;
                self.contention.lifetime(self.now, let_go, head, rest)
            }
        };
        let waits = match &self.head {
            // One that is shorter than its bound waits longer than the longest would.
            Head::Joining(joining) => (self.ends)
                .waits(self.now, || joining.exchange())
                .map_or(self.waits, |waits| waits.max(self.waits)),
            _ => self.waits,
        };
        left.min(waits)
    }

    #[optimize(speed)] fn first(
        &mut self,
        head: &Frame,
        next: Option<&Frame>,
    ) -> Option<Ppdu<SinglePpdu<'c, K>, AggregatePpdu<'c, K>>> {
        let (bss, queue) = (self.bss, self.queue);
        let (link, tid) = (&self.linked.link, queue.tid());
        if self.form == Form::Given && matches!(head.what, What::Msdu(_)) {
            return None;
        }
        // A frame goes under the key whose packet number it has, or not at all: that the key
        // was replaced under it is no reason to go under another's place (IEEE Std 802.11-2024,
        // 12.5.2.3).
        // A frame of the controller's says itself whether it is protected: the first handshake is
        // not, on a link that is (12.7.6).
        let given = matches!(head.what, What::Own(..));
        let sealed = match (head.number, self.rule.protection()) {
            (PacketNumberOf::Nobody, LinkProtection::Open) => true,
            (PacketNumberOf::Nobody, LinkProtection::Ccmp) => given,
            (PacketNumberOf::Key(_), LinkProtection::Open) => false,
            (PacketNumberOf::Key(key), LinkProtection::Ccmp) => self.key == Some(key),
        };
        if !sealed {
            self.head = Head::OfAnotherKey(head.sequence);
            return None;
        }
        if let What::Own(id, tries) = head.what {
            let stage = self
                .going
                .filter(|going| going.id == id)
                .and_then(|going| going.stage(tries.singles(), self.now));
            let Some(stage) = stage else {
                self.head = Head::Expired(head.sequence);
                return None;
            };
            let (_, protection) = alone(self.policy, stage, head.psdu);
            self.waits = self.ends_in_time(stage, protection, head.psdu)?;
            self.head = Head::Given(id, head.sequence, protection);
            return Some(Ppdu::Single(stage.in_bss(bss.color)));
        }
        if expired(
            head,
            self.linked.let_go,
            self.now,
            bss.edca.msdu_lifetime(self.queue.category()),
        ) {
            self.head = Head::Expired(head.sequence);
            return None;
        }
        // How long the longest chain may wait that its bound lets begin: none may where that is no time.
        self.waits = self.ends.waits(self.now, || self.ends.longest(self.now))?;
        // No chain of the category is out, so the head is the oldest number of the TID that is not
        // settled: the window begins at it, whatever the last chain left of it. So a head that goes
        // alone is never past the end, and the others are asked as they join.
        let window = tid.select(&link.windows).map(|mut window| {
            window.moves_to(head.sequence);
            window
        });
        let (policy, kept) = (self.policy, &self.linked.kept);
        let next = match self.form {
            Form::Fits | Form::Whole => next,
            Form::Alone(_) | Form::Given => None,
        };
        // An aggregate under the TID's agreement on an HT link, when the
        // record after the head may stand in it, the rate selection gives
        // it a rate, and the two fit what it sends in its time; a single
        // MPDU otherwise, at its plan's stage. The bound is computed here,
        // of the rate the aggregate goes at and the set its category
        // contends by now, so that neither is ever an earlier one's.
        if let (Some(window), Some(ht), Some(next)) = (window, link.ht, next)
            && !window.ahead(next.sequence)
            && !window.doubts(head.sequence)
            && let Some((AggregateRates { rate }, ahead)) =
                no_wider_than_behind(bss.widest, |widest| {
                    let kind = PpduKind::Aggregate;
                    let rates = self
                        .rates
                        .aggregate(kept, PpduPlan { queue, kind }, widest)?;
                    let ahead = policy.select(ProtectedPpdu {
                        rate: rates.rate.rate().get(),
                        receiver: TxReceiver::Individual,
                        psdu: TxPsdu::Ampdu,
                    });
                    Some((rates, ahead))
                })
        {
            let phy = rate.rate().get();
            let minimum = rate.minimum_subframe(ht.spacing);
            let txop = bss
                .edca
                .get()
                .wmm()
                .access_category(tid.access_category())
                .txop_limit;
            let joining = Joining {
                rate: phy,
                ahead,
                number: head.number,
                window,
                limit: PpduLimit::new(
                    K::CAPS.ampdu.max_subframes,
                    rate.longest().min(ht.max_length),
                    phy,
                    aggregate_air(phy, ahead.longest(), txop, self.ends.longest(self.now)),
                ),
                minimum: minimum.distance(),
                count: 1,
                last: head.sequence,
                length: AmpduLength::of_head(head.psdu),
            };
            if joining.with(next).is_some() {
                self.head = Head::Joining(joining);
                return Some(Ppdu::Aggregate(AggregatePpdu {
                    rate: rate.in_bss(bss.color),
                    minimum,
                }));
            }
        }
        // The plan is asked at each publication: the head's singles pick its
        // stage of the plan as it is now. A plan shorter now than the head's
        // single transmissions has spent them, and the head is withdrawn.
        let tries = head.tries();
        let stage = no_wider_than_behind(bss.widest, |widest| {
            let plan = self.rates.single(kept, PpduPlan::data(queue), widest);
            let stage = plan.next(tries)?;
            let (ahead, protection) = alone(policy, stage, head.psdu);
            Some(((stage, protection), ahead))
        });
        let Some(((stage, protection), _)) = stage else {
            self.head = Head::RetryLimit(head.sequence);
            return None;
        };
        self.waits = self.ends_in_time(stage, protection, head.psdu)?;
        self.head = Head::Alone(head.sequence, protection);
        Some(Ppdu::Single(stage.in_bss(bss.color)))
    }

    #[optimize(speed)] fn protection(&mut self) -> Protection {
        match &self.head {
            Head::Alone(_, protection) | Head::Given(_, _, protection) => *protection,
            Head::Joining(joining) => joining.protection(),
            // The port asks it of a chain that goes.
            Head::Asked | Head::Expired(_) | Head::RetryLimit(_) | Head::OfAnotherKey(_) => {
                Protection::None
            }
        }
    }

    #[optimize(speed)] fn joins(&mut self, next: &Frame) -> Joins {
        match &mut self.head {
            Head::Joining(joining) => joining.join(next),
            Head::Asked
            | Head::Alone(..)
            | Head::Expired(_)
            | Head::RetryLimit(_)
            | Head::OfAnotherKey(_)
            | Head::Given(..) => Joins::No,
        }
    }

    fn key(&mut self, head: &Frame) -> ChainKey {
        // The record's own: what is installed now was compared with it as it went first.
        head.key
    }
}

#[cfg(test)]
pub(crate) mod tests;
