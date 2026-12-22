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
//! The sequence spaces and the pairwise key's packet numbers are the link's
//! ([`TxNumbers`]), which its holder numbers the station's own frames from
//! too (EAPOL, Block Ack negotiation): each intake draws from them.
//!
//! An MSDU becomes an MPDU once, as the port lays it
//! ([`DataPlane::intake`]): the plane copies the network's Ethernet frame
//! into the port's buffer behind the MPDU's front (its header, the CCMP
//! header, LLC/SNAP), its sequence number and packet number drawn there.
//! An access category is laid while the frames that wait in its list,
//! those not in the chain out, are fewer than its next publication takes:
//! the port's subframes, one for a TID without an operational agreement; the frames a settlement kept count, and the
//! hardware queue may be sending, so that the next chain is ready at this
//! one's end. An MSDU that cannot be laid now waits in the network's queue
//! ([`Intake::Wait`]).
//!
//! [`DataPlane::publish`] asks the port to publish each access category's
//! list: the head's record names the PPDU, an A-MPDU under its TID's
//! agreement when the rate selection gives it a rate and the record after
//! it joins within the time the category's TXOP limit leaves at that rate,
//! else one transmission of a
//! single MPDU at the stage of its plan that its single transmissions
//! pick; each next record joins while it is of the head's TID and link,
//! inside the window and within the bound. A head of an ended link is
//! withdrawn, left behind; a head whose MSDU outlived its access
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
//! The end also teaches the rate selection
//! ([`RateLesson`]) and charges what it cost ([`crate::cost`]).
//!
//! The plane reads no clock: every instant is the caller's.

use super::{AggregateRetry, DataProtection, ETHERNET_HEADER_LEN, MAX_AGGREGATE};
use crate::aggregate::PpduLimit;
use crate::cost::aggregate_air;
use crate::engine::ACCESS_POINT;
use crate::events::DataEvent;
use crate::numbers::{TxKey, TxNumbers};
use crate::record::{
    AggregatePlan, Ended, EngineTx, Frame, LinkSerial, NextWindow, Settling, SinglePlan, expired,
    settle_one, withdraw_named,
};
use core::marker::PhantomData;
use oer_portable_bounded::Length;
use oer_portable_events::EventSink;
use oer_portable_time::Instant;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_port::{
    AggregateOutcome, AggregatePpdu, AmpduCapabilities, AmpduRate, BackoffSource, ByCategory,
    Contention, Ieee80211Capabilities, Joins, MpduLength, NoBuffer, OpenGate, PortRate, Ppdu,
    Publish, Published, RemainingLifetime, RetryPlan, RxMetadata, SingleEnd, SingleOutcome,
    SingleResponse, Station, SupportedEdca, TxOutcome, TxResponse, WindowExponent,
};
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceSpace;
use oer_protocols_ieee80211_core_upper_mac::{
    qos::AcAdmission,
    rate_control::BlockAckTally,
    rate_selection::{FrameRates, LinkGeneration, RateSelection},
};
use oer_protocols_ieee80211_wire::ampdu::AmpduLength;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::{
    ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpHeader, CcmpKeyId},
    data::PeerQos,
    frame::FrameProtection,
    security::LinkProtection,
    sequence::SequenceNumber,
    station::{StaDataHeaderFields, StaDataHeaderTemplate},
};

/// The FCS every MPDU carries on the air (IEEE Std 802.11-2020, 9.2.4.8).
const FCS_LEN: usize = 4;

/// The longest front the station writes: its MAC header, the CCMP header
/// and LLC/SNAP.
const FRONT: usize = StaDataHeaderTemplate::MAX_PREFIX_LEN;

/// What the access point's HT Capabilities ask of the station's A-MPDUs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HtLimits {
    /// Its Minimum MPDU Start Spacing.
    pub spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing,
    /// Its Maximum A-MPDU Length, in octets.
    pub max_length: u32,
}

/// A TID's operational transmit Block Ack window: the oldest sequence
/// number it has not settled, its size, 1 to 64, and whether its
/// recipient is owed a BlockAckReq to its head.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxWindow {
    /// The window's head.
    pub head: SequenceNumber,
    /// The window's size.
    pub size: u16,
    /// Whether the recipient's window lags this one.
    request: BlockAckReq,
}

/// Whether a transmit window's recipient is owed a BlockAckReq.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BlockAckReq {
    /// The recipient moves with the window: its BlockAcks and the
    /// BlockAckReqs sent moved it.
    Settled,
    /// The window passed a frame dropped under the agreement: the
    /// recipient waits for it until a BlockAckReq to the head moves it.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 10.25.6.4 (the originator sends a
    /// BlockAckReq when it discards an MPDU of the agreement's window).
    Owed,
}

impl TxWindow {
    /// The window an agreement opens at `head`, `size` frames wide: its
    /// recipient starts at the same head and is owed nothing.
    pub const fn new(head: SequenceNumber, size: u16) -> Self {
        Self {
            head,
            size,
            request: BlockAckReq::Settled,
        }
    }

    /// Whether `sequence` lies beyond the window's end: after its head in
    /// modulo-4096 order, but not inside it. The originator sends no MPDU
    /// there until the window moves over the MPDUs before it: the standard
    /// lets one go, which moves both windows forward, and this originator
    /// does not, so that no MPDU before it is given up unasked.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 10.25.6.7 (the originator's window,
    /// WinStartO to WinStartO + WinSizeO - 1) and 10.25.1 (its comparisons
    /// are modulo 4096). Where ahead turns into behind the standard says of
    /// the recipient, half the space from its window's start (10.25.6.6.2,
    /// b) and c)); the originator takes the same border.
    fn ahead(self, sequence: SequenceNumber) -> bool {
        let distance = self.head.forward_distance(sequence);
        distance >= self.size && distance < SequenceNumber::HALF_SPACE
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

/// One link's data state, which the plane holds while it is linked
/// ([`DataPlane::link`]), of a port whose capabilities are `K`.
pub struct DataLink<K> {
    /// The prefix of every data MPDU of the association.
    pub header: StaDataHeaderTemplate,
    /// The link's EDCA set, the one its chains contend with: each access
    /// category's AIFSN, window and TXOP limit, the categories it closes,
    /// and how long an MSDU of each lives. `K` applies every record of it.
    pub edca: SupportedEdca<K>,
    /// How often a frame a BlockAck missed is retried; `None` for a link
    /// without transmit agreements, whose frames never aggregate.
    pub retry: Option<AggregateRetry>,
    /// The access point's A-MPDU limits; `None` for a non-HT access point.
    pub ht: Option<HtLimits>,
    /// Each TID's operational transmit Block Ack window.
    pub windows: [Option<TxWindow>; 8],
    /// The protection facts of the access point's BSS; the publications
    /// follow its HE TXOP Duration RTS Threshold
    /// ([`ProtectionPolicy::every_he_txop_protection`](oer_protocols_ieee80211_core_upper_mac::ProtectionPolicy::every_he_txop_protection)).
    pub protection: oer_protocols_ieee80211_core_upper_mac::protection::BssProtection,
    /// Whether the association protects its individually addressed robust
    /// management frames: then a received Block Ack Action is the
    /// controller's to verify.
    pub management: FrameProtection,
    /// The color the link's HE PPDUs carry: the access point's BSS's while
    /// it uses one, else [`BssColor::ZERO`].
    pub color: BssColor,
}

impl<K> Clone for DataLink<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for DataLink<K> {}
impl<K> PartialEq for DataLink<K> {
    fn eq(&self, other: &Self) -> bool {
        self.header == other.header
            && self.edca == other.edca
            && self.retry == other.retry
            && self.ht == other.ht
            && self.windows == other.windows
            && self.protection == other.protection
            && self.management == other.management
            && self.color == other.color
    }
}
impl<K> Eq for DataLink<K> {}
impl<K> core::fmt::Debug for DataLink<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DataLink")
            .field("header", &self.header)
            .field("edca", &self.edca)
            .field("retry", &self.retry)
            .field("ht", &self.ht)
            .field("windows", &self.windows)
            .field("protection", &self.protection)
            .field("color", &self.color)
            .finish()
    }
}

/// Whether the plane holds a link: the link's parameters and each access
/// category's contention window, the exponent its next start draws in
/// (IEEE Std 802.11-2020, 10.23.2.2).
enum Linkage<K> {
    Unlinked,
    Linked {
        link: DataLink<K>,
        /// What the port aggregates, a constant of the installation.
        ampdu: AmpduCapabilities,
        windows: ByCategory<WindowExponent<K>>,
    },
}

impl<K> core::fmt::Debug for Linkage<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unlinked => f.write_str("Unlinked"),
            Self::Linked { link, windows, .. } => f
                .debug_struct("Linked")
                .field("link", link)
                .field("windows", windows)
                .finish(),
        }
    }
}

/// Why the plane refused an MSDU; its memory goes back to the network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntakeRefusal {
    /// The plane holds no link.
    NoLink,
    /// The protected link holds no key.
    NoKey,
    /// The link's sequence spaces are not those its template's QoS names.
    Numbering,
    /// Admission control closes the MSDU's access category and every lower
    /// one.
    NoAdmittedAccessCategory,
    /// The frame is shorter than an Ethernet header.
    ShortFrame,
    /// The MPDU is longer than the port sends.
    TooLong,
    /// The key's packet numbers are used up.
    PacketNumberExhausted,
}

/// What the plane did with an MSDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intake {
    /// The port laid it as one MPDU of this TID: its memory goes back to
    /// the network.
    Taken(WmmUserPriority),
    /// It cannot be laid now, for the reason given: it waits in its queue,
    /// unchanged.
    Wait(Waits),
    /// The MSDU ends, for the reason given: its memory goes back to the
    /// network.
    Refused(IntakeRefusal),
}

/// Why an MSDU cannot be laid now, and so what frees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waits {
    /// Its access category's hardware queue carries a chain, or its list
    /// holds the next publication's frames: the category's next settlement
    /// frees it.
    Queue,
    /// Its sequence number lies beyond its TID's window: only that TID
    /// waits, until a settlement or a new agreement moves the window.
    Window,
    /// The port holds no free buffer: any settlement frees one.
    Buffers,
}

/// How a publication goes on the air, as the plane planned it; the caller
/// gives it its rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PpduKind {
    /// One MPDU that solicits an ACK.
    Single,
    /// An A-MPDU under the TID's agreement.
    Aggregate,
}

/// The publication the plane plans: the caller's rate plan answers it in
/// the kind it asks ([`PlanRates`], [`DataPlane::publish`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PpduPlan {
    /// The TID of its frames.
    pub tid: WmmUserPriority,
    /// Single MPDU or A-MPDU.
    pub kind: PpduKind,
}

impl PpduPlan {
    /// The rate record the plan's rate comes from.
    pub const fn frame_rates(&self) -> FrameRates {
        match self.kind {
            PpduKind::Single => FrameRates::Data,
            PpduKind::Aggregate => FrameRates::Aggregate,
        }
    }
}

/// The rates of the plane's publications, asked by the kind the plane
/// planned: a single MPDU's retry plan, whose stage the frame's single
/// transmissions pick, asked at each publication and settlement, or an
/// aggregate's rate. Each answers its own kind, so no answer is of a
/// kind the plane did not ask.
pub trait PlanRates<'id, K> {
    /// The plan of a single MPDU of `plan`; `None` when the policy gives
    /// none now, and the list waits.
    fn single(&mut self, plan: PpduPlan) -> Option<RetryPlan<PortRate<'id, K>>>;
    /// The rates of an aggregate of `plan`; `None` when the policy sends no
    /// aggregate now, and the list's head goes as a single MPDU.
    ///
    /// The answer may stay unused: the frame after the head may not fit what
    /// the rate sends in the aggregate's time, and the head goes as a single
    /// MPDU then. So a policy changes nothing by being asked: it learns of
    /// an aggregate at its end.
    fn aggregate(&mut self, plan: PpduPlan) -> Option<AggregateRates<'id, K>>;
}

/// An aggregate's rates, as its rate selection answers them.
pub struct AggregateRates<'id, K> {
    /// The aggregate's rate.
    pub rate: AmpduRate<'id, K>,
}

/// What one arena's end teaches the rate selection, in the outcome form it
/// reads: a single MPDU's with its ACK evidence `A`, or an A-MPDU's with
/// its BlockAck evidence `B` and tally.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateLesson<A, B, D> {
    /// A single MPDU of the network's data ended.
    Single(SingleOutcome<A, D>),
    /// An A-MPDU of the network's data ended.
    Aggregate {
        /// Its subframes and those the BlockAck acknowledged.
        tally: BlockAckTally,
        /// How it ended.
        outcome: AggregateOutcome<B, D>,
    },
}

impl<A: Copy, B: Copy, D: Copy> RateLesson<A, B, D> {
    /// Teach `rates` at `now`, on its rules for a current link's terminal:
    /// only an outcome with a rate sample, or an A-MPDU that went on the
    /// air, teaches it. A single MPDU's response evidence reaches the
    /// selection as its ACK evidence through `ack`; one `ack` cannot read
    /// teaches nothing.
    pub fn teach<M: RxMetadata, E, S: RateSelection<M, E, B>>(
        &self,
        now: Instant,
        rates: &mut S,
        ack: impl Fn(A) -> Option<E>,
    ) {
        match self {
            Self::Single(outcome) => {
                if let Some(outcome) = single_with(*outcome, ack) {
                    rates.learn(now, FrameRates::Data, LinkGeneration::Current, &outcome);
                }
            }
            Self::Aggregate { tally, outcome } => {
                rates.learn_aggregate(now, LinkGeneration::Current, *tally, outcome);
            }
        }
    }
}

/// `outcome` with its response evidence read through `ack`; `None` when
/// `ack` cannot read it.
fn single_with<A, E, D>(
    outcome: SingleOutcome<A, D>,
    ack: impl Fn(A) -> Option<E>,
) -> Option<SingleOutcome<E, D>> {
    Some(match outcome {
        TxOutcome::Ended(SingleEnd::Delivered { air, response }) => {
            let response = match response {
                SingleResponse::Unsolicited => SingleResponse::Unsolicited,
                SingleResponse::Ack(response) => SingleResponse::Ack(ack(response)?),
                SingleResponse::BlockAck {
                    report,
                    ack: response,
                } => SingleResponse::BlockAck {
                    report,
                    ack: ack(response)?,
                },
            };
            TxOutcome::Ended(SingleEnd::Delivered { air, response })
        }
        TxOutcome::Ended(SingleEnd::AckTimeout(air)) => {
            TxOutcome::Ended(SingleEnd::AckTimeout(air))
        }
        TxOutcome::Ended(SingleEnd::CtsTimeout(air)) => {
            TxOutcome::Ended(SingleEnd::CtsTimeout(air))
        }
        TxOutcome::Ended(SingleEnd::ContentionLimit(air)) => {
            TxOutcome::Ended(SingleEnd::ContentionLimit(air))
        }
        TxOutcome::Ended(SingleEnd::AirDenied { denial, air }) => {
            TxOutcome::Ended(SingleEnd::AirDenied { denial, air })
        }
        TxOutcome::Expired { msdus } => TxOutcome::Expired { msdus },
        TxOutcome::Withdrawn(cause) => TxOutcome::Withdrawn(cause),
        TxOutcome::Indeterminate(cause) => TxOutcome::Indeterminate(cause),
    })
}

/// Whether a publication sent a chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Publishing {
    /// A chain went on the air.
    Went,
    /// No list had a chain to send.
    Nothing,
}

/// One MSDU offered to the plane: its Ethernet frame, read where the
/// network keeps it, its user priority and the instant it is offered.
#[derive(Clone, Copy, Debug)]
pub struct Offered<'f> {
    /// Its Ethernet frame: its header, then its payload.
    pub frame: &'f [u8],
    /// Its user priority.
    pub priority: WmmUserPriority,
    /// The instant it is offered.
    pub now: Instant,
}

/// The connected station's data plane: plain data of its link and each
/// TID's next number, of a port whose
/// capabilities are `K`. The port holds the frames.
pub struct DataPlane<K> {
    linkage: Linkage<K>,
    /// The generation of the current link, which each record carries.
    generation: LinkSerial,
    /// Each TID's sequence number after the last MPDU the link's data drew.
    next: [Option<SequenceNumber>; 8],
}

impl<K: Ieee80211Capabilities> Default for DataPlane<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Ieee80211Capabilities> DataPlane<K> {
    /// The plane of no link.
    pub const fn new() -> Self {
        Self {
            linkage: Linkage::Unlinked,
            generation: LinkSerial::BEFORE_ANY,
            next: [None; 8],
        }
    }

    /// The link, when the plane holds one.
    pub(crate) const fn current(&self) -> Option<&DataLink<K>> {
        match &self.linkage {
            Linkage::Linked { link, .. } => Some(link),
            Linkage::Unlinked => None,
        }
    }

    /// The link to change, when the plane holds one.
    const fn current_mut(&mut self) -> Option<&mut DataLink<K>> {
        match &mut self.linkage {
            Linkage::Linked { link, .. } => Some(link),
            Linkage::Unlinked => None,
        }
    }

    /// The link `record` was laid for, when it still holds.
    fn link_of(&self, record: &Frame<1>) -> Option<&DataLink<K>> {
        self.current().filter(|_| record.link == self.generation)
    }

    /// Whether `record` was laid for the link that holds now.
    pub(crate) fn holds(&self, record: &Frame<1>) -> bool {
        self.link_of(record).is_some()
    }

    /// The plane's whole state, for the engine's search.
    #[cfg(test)]
    pub(crate) fn key(&self) -> std::string::String {
        std::format!("{:?}|{:?}|{:?}", self.linkage, self.generation, self.next,)
    }

    /// Whether the plane holds a link.
    pub const fn is_connected(&self) -> bool {
        matches!(self.linkage, Linkage::Linked { .. })
    }

    /// The TID an MSDU of user priority `priority` goes in on the plane's
    /// link: its admitted user priority on a QoS link, UP0 otherwise;
    /// `None` without a link or an admitted access category.
    pub fn tid(&self, priority: WmmUserPriority) -> Option<WmmUserPriority> {
        let link = self.current()?;
        if link.header.peer_qos() == PeerQos::Qos {
            AcAdmission::from_edca(link.edca.get().wmm()).admitted_user_priority(priority)
        } else {
            Some(WmmUserPriority::UP0)
        }
    }

    /// The operational window of `tid`.
    pub fn window(&self, tid: WmmUserPriority) -> Option<TxWindow> {
        *tid.select(&self.current()?.windows)
    }

    /// The head of `tid`'s window, when its recipient is owed a
    /// BlockAckReq to it.
    pub fn bar_owed(&self, tid: WmmUserPriority) -> Option<SequenceNumber> {
        self.window(tid)
            .filter(|window| window.request == BlockAckReq::Owed)
            .map(|window| window.head)
    }

    /// The BlockAckReq owed `tid`'s recipient went, to the window's head:
    /// it is owed no more.
    pub fn bar_sent(&mut self, tid: WmmUserPriority) {
        if let Some(window) = self.window_mut(tid) {
            window.request = BlockAckReq::Settled;
        }
    }

    /// The link is the plane's, on a port that aggregates as `ampdu` says:
    /// every frame laid before it is of an ended link. Its caller links the station's one peer when it is
    /// free, and ends the link ([`Self::stop`]) before it frees the peer.
    /// Each access category's window starts at its ECWmin.
    pub fn link(&mut self, link: DataLink<K>, ampdu: AmpduCapabilities) {
        self.generation = self.generation.next();
        self.next = [None; 8];
        let windows = ByCategory::from_fn(|category| link.edca.least(category));
        self.linkage = Linkage::Linked {
            link,
            ampdu,
            windows,
        };
    }

    /// The link's EDCA set is `edca` from now on: the access point's
    /// beacons announced it. Each access category's window is held inside
    /// its new bounds; a chain on the air keeps the contention it started
    /// with, and the next start contends by the new set. Without a link
    /// there is nothing to change: the next link brings its own set.
    pub fn edca(&mut self, edca: SupportedEdca<K>) {
        let Linkage::Linked { link, windows, .. } = &mut self.linkage else {
            return;
        };
        link.edca = edca;
        for (category, window) in windows.each_mut() {
            *window = edca.within(category, *window);
        }
    }

    /// The window of `category` after a chain of it ended as `next` says.
    fn contended(&mut self, category: WmmAccessCategory, next: NextWindow) {
        let Linkage::Linked { link, windows, .. } = &mut self.linkage else {
            return;
        };
        let window = windows.at_mut(category);
        *window = match next {
            NextWindow::Least => link.edca.least(category),
            NextWindow::Widened => link.edca.widened(category, *window),
        };
    }

    /// End the link: every frame the port holds of it on a free hardware
    /// queue is withdrawn, left behind, and the link's place, its
    /// agreements' windows with it, is free again. A chain on the air
    /// settles at its end, its frames leaving without a lesson; what rests
    /// behind it is withdrawn at its category's next publication.
    pub fn stop<'id, P, E, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, 1, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        self.next = [None; 8];
        self.linkage = Linkage::Unlinked;
        for category in WmmAccessCategory::ALL {
            withdraw_named(port, category, |_| true, events, |_| {});
        }
    }

    /// Withdraw every frame the port holds, keeping the link: the frames
    /// written under the link's key before a new one replaces it carry
    /// that key's packet numbers. Each is left behind. What went, a TID
    /// each, in [`WmmUserPriority::select`]'s order. Its caller waited
    /// for every hardware queue to be free.
    pub fn withdraw_unpublished<'id, P, E, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &mut P,
        events: &mut E,
    ) -> [Withdrawn; 8]
    where
        P: EngineTx<'id, 1, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        let mut unsent: [Option<(SequenceNumber, SequenceNumber, u8)>; 8] = [None; 8];
        let mut transmitted = [false; 8];
        for category in WmmAccessCategory::ALL {
            withdraw_named(
                port,
                category,
                |_| true,
                events,
                |record| {
                    if !self.holds(&record) {
                        return;
                    }
                    if !record.reached_air() {
                        let run = record.tid.select_mut(&mut unsent);
                        *run = Some(Withdrawn::widen(*run, record.sequence));
                    } else {
                        *record.tid.select_mut(&mut transmitted) = true;
                    }
                },
            );
        }
        // `ALL` is in `select`'s order: the array is each TID's.
        WmmUserPriority::ALL.map(|tid| Withdrawn {
            unsent: *tid.select(&unsent),
            transmitted: *tid.select(&transmitted),
        })
    }

    /// `tid`'s numbers go back to `next`: the frames that would have carried
    /// the numbers after it went home never transmitted.
    pub fn rewound(&mut self, tid: WmmUserPriority, next: SequenceNumber) {
        *tid.select_mut(&mut self.next) = Some(next);
    }

    /// A frame of `tid` that was transmitted went home unsent again, the
    /// port holding nothing of it: the window moves past it to the TID's
    /// next number, and a BlockAckReq to that head is owed.
    pub fn rehead(&mut self, tid: WmmUserPriority) {
        if let Some(next) = *tid.select(&self.next) {
            self.passed(tid, next);
        }
    }

    /// `tid`'s transmit agreement became operational with `window`, or
    /// ended (`None`). Frames of a TID without agreement go as single
    /// MPDUs.
    pub fn agreement(&mut self, tid: WmmUserPriority, window: Option<TxWindow>) {
        let Some(link) = self.current_mut() else {
            return;
        };
        *tid.select_mut(&mut link.windows) = window;
    }

    /// The most frames `tid`'s next publication takes: the port's subframes
    /// under an agreement on an HT link, one without. The time an aggregate
    /// lasts at the rate it goes at may cut it shorter: what it leaves waits
    /// in the list.
    fn publication_size(&self, tid: WmmUserPriority) -> usize {
        match &self.linkage {
            Linkage::Linked { link, ampdu, .. }
                if link.ht.is_some() && tid.select(&link.windows).is_some() =>
            {
                match usize::from(ampdu.max_subframes) {
                    0 => 1,
                    more if more > MAX_AGGREGATE => MAX_AGGREGATE,
                    most => most,
                }
            }
            Linkage::Linked { .. } | Linkage::Unlinked => 1,
        }
    }

    /// Lay the `offered` MSDU into the port as one MPDU of the port's
    /// `link`: its front written from the link's template, with the next
    /// sequence number of its TID in `numbers` and, on a protected link,
    /// the CCMP header of `key`'s next packet number. No sequence number
    /// is drawn for an MSDU that waits or is refused; a packet number is
    /// drawn before the port's buffer is asked for, and one the port had
    /// no buffer for is skipped.
    pub fn intake<'id, P, T, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        link: &P::Link<Station>,
        offered: Offered<'_>,
        numbers: &mut TxNumbers,
        key: Option<&mut T>,
    ) -> Intake
    where
        P: EngineTx<'id, 1, BYTES, FRAMES>,
        T: TxKey,
    {
        let Offered {
            frame,
            priority,
            now,
        } = offered;
        let Some(data) = self.current() else {
            return Intake::Refused(IntakeRefusal::NoLink);
        };
        let header = data.header;
        // The final priority names the frame's TID, its sequence space and
        // its access category; a non-QoS link has one queue, best effort.
        let tid = if header.peer_qos() == PeerQos::Qos {
            match AcAdmission::from_edca(data.edca.get().wmm()).admitted_user_priority(priority) {
                Some(tid) => tid,
                None => return Intake::Refused(IntakeRefusal::NoAdmittedAccessCategory),
            }
        } else {
            WmmUserPriority::UP0
        };
        let protection = match header.protection() {
            LinkProtection::Open => DataProtection::Open,
            LinkProtection::Ccmp => DataProtection::Ccmp(()),
        };
        if (header.peer_qos() == PeerQos::Qos) != numbers.qos() {
            return Intake::Refused(IntakeRefusal::Numbering);
        }
        if let (DataProtection::Ccmp(()), None) = (protection, &key) {
            return Intake::Refused(IntakeRefusal::NoKey);
        }
        let Some((ethernet, payload)) = frame.split_first_chunk::<ETHERNET_HEADER_LEN>() else {
            return Intake::Refused(IntakeRefusal::ShortFrame);
        };
        let mic = match protection {
            DataProtection::Open => 0,
            DataProtection::Ccmp(()) => CCMP_MIC_LEN,
        };
        let prefix = header.prefix_len();
        let mpdu = prefix.checked_add(payload.len());
        let (Some(_), Some(length), Some(psdu)) = (
            mpdu.and_then(MpduLength::<P::Caps>::new),
            mpdu.and_then(|mpdu| Length::<BYTES>::new(mpdu).ok()),
            mpdu.and_then(|mpdu| mpdu.checked_add(mic)?.checked_add(FCS_LEN))
                .and_then(|psdu| u16::try_from(psdu).ok()),
        ) else {
            return Intake::Refused(IntakeRefusal::TooLong);
        };
        let sequence = numbers.next(tid);
        if (*tid.select(&data.windows)).is_some_and(|window| window.ahead(sequence)) {
            return Intake::Wait(Waits::Window);
        }
        let category = tid.access_category();
        let queue = port.queue(category);
        // A category is laid while the frames that wait in its list, those
        // not in the chain out, are fewer than its next publication takes:
        // what a settlement kept counts, and the hardware queue may be
        // sending, so that the next chain is ready at the end of this one.
        if queue.waiting().get() >= self.publication_size(tid) {
            return Intake::Wait(Waits::Queue);
        }
        let ccmp = match (protection, key) {
            (DataProtection::Open, _) => None,
            (DataProtection::Ccmp(()), Some(key)) => match key.draw() {
                Ok(packet_number) => {
                    Some(CcmpHeader::new(packet_number, CcmpKeyId::PAIRWISE).encode())
                }
                Err(_) => return Intake::Refused(IntakeRefusal::PacketNumberExhausted),
            },
            (DataProtection::Ccmp(()), None) => return Intake::Refused(IntakeRefusal::NoKey),
        };
        let record = Frame {
            peer: ACCESS_POINT,
            tid,
            sequence,
            link: self.generation,
            psdu,
            admitted: now,
            attempts: 0,
            singles: 0,
        };
        let laid = port.lay::<Station>(category, link, record, |buffer| {
            let mut front = [0_u8; FRONT];
            write_front(&mut front, &header, ethernet, tid, sequence, ccmp);
            // The front is flush against the end of its array: the MPDU is
            // its last `prefix` octets, then the payload.
            let front = front.into_iter().skip(FRONT.saturating_sub(prefix));
            crate::mpdu::lay(buffer, front, payload);
            length
        });
        match laid {
            Ok(()) => {
                // The number the MPDU carries is drawn now that it is laid.
                *tid.select_mut(&mut self.next) = Some(numbers.counter(tid).take().wrapping_add(1));
                Intake::Taken(tid)
            }
            Err(NoBuffer) => Intake::Wait(Waits::Buffers),
        }
    }

    /// Publish each access category's list whose hardware queue is free, as
    /// `rates` gives the plans their rates, behind the open gate, at `now`:
    /// a head of an ended link is withdrawn, left behind, a head whose MSDU
    /// outlived its lifetime is withdrawn, expired, and the list asked
    /// again; a head whose single plan is shorter now than its
    /// transmissions is withdrawn at its retry limit. A withdrawn frame of a
    /// TID with a window moves the window past it and owes the recipient a
    /// BlockAckReq. A chain that goes contends by its category's AIFSN,
    /// TXOP limit and window, its backoff drawn of `draws` as it starts.
    /// Without a link every frame is of an ended one: each is withdrawn,
    /// left behind, and nothing goes. Whether a chain went
    /// ([`Publishing`]).
    pub fn publish<'id, P, R, E, D, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        now: Instant,
        rates: &mut R,
        events: &mut E,
        draws: &mut D,
    ) -> Publishing
    where
        P: EngineTx<'id, 1, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'id, K>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let mut went = Publishing::Nothing;
        for category in WmmAccessCategory::ALL {
            // Longest run: the port's `FRAMES` buffers, a head of an ended
            // link or an expired one withdrawn each pass, and one pass that
            // publishes.
            for _ in 0..=FRAMES {
                // The link's set is lent for the pass: a pass's withdrawal
                // moves the TID's window, after the publication let it go.
                let Linkage::Linked {
                    link,
                    ampdu,
                    windows,
                } = &self.linkage
                else {
                    withdraw_named(port, category, |_| true, events, |_| {});
                    break;
                };
                let mut publication = Publication {
                    plane: &*self,
                    ampdu,
                    rates: &mut *rates,
                    now,
                    head: Head::Asked,
                    contention: Contending {
                        edca: &link.edca,
                        category,
                        window: *windows.at(category),
                    },
                    draws: &mut *draws,
                    brand: PhantomData,
                };
                match port.publish(category, &mut publication) {
                    Published::Sent => {
                        went = Publishing::Went;
                        break;
                    }
                    Published::Busy => break,
                    Published::Nothing => {}
                }
                let (loss, spent) = match publication.head {
                    Head::EndedLink => (crate::events::DataLoss::LeftBehind, None),
                    Head::Expired { tid, sequence } => {
                        (crate::events::DataLoss::Expired, Some((tid, sequence)))
                    }
                    Head::RetryLimit { tid, sequence } => {
                        (crate::events::DataLoss::RetryLimit, Some((tid, sequence)))
                    }
                    Head::Asked | Head::Joining(_) => break,
                };
                // The head is the oldest frame the book asks: it is taken
                // at once.
                let plane = &*self;
                let gone = |record: &Frame<1>| {
                    !plane.holds(record) || spent == Some((record.tid, record.sequence))
                };
                match port.withdraw(category, gone) {
                    oer_protocols_ieee80211_contracts_port::Withdrawn::Taken(_) => {
                        oer_portable_events::report(events, || DataEvent::DataLost(loss));
                        // The head is the oldest frame of its category, and
                        // a TID's frames lie in one category in the order of
                        // their numbers; no chain of the category is on the
                        // air while it publishes. So every number of the TID
                        // before the head's left the port settled: the
                        // number after the head's is the oldest the window
                        // can still wait for.
                        if let Some((tid, sequence)) = spent {
                            self.passed(tid, sequence.wrapping_add(1));
                        }
                    }
                    oer_protocols_ieee80211_contracts_port::Withdrawn::None
                    | oer_protocols_ieee80211_contracts_port::Withdrawn::Busy => break,
                }
            }
        }
        went
    }

    /// Settle the first chain the port ended, at `now`: its tally, its
    /// window moved, and a BlockAckReq owed when it dropped a frame under
    /// the TID's agreement. `None` while no chain ended.
    /// A kept single's end is the plan `rates` gives now: lost once its
    /// attempts reach the plan's transmissions.
    pub fn completed<'id, P, R, E, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        now: Instant,
        rates: &mut R,
        events: &mut E,
    ) -> Option<Ended<P::Ack, P::BlockAck, P::Denial, 1>>
    where
        P: EngineTx<'id, 1, BYTES, FRAMES, Caps = K>,
        P::Ack: Copy,
        P::BlockAck: Copy,
        P::Denial: Copy,
        R: PlanRates<'id, K>,
        E: EventSink<DataEvent>,
    {
        // With no link every record is an ended link's: it leaves before a
        // lifetime or a budget would be read.
        let settling = self
            .current()
            .map_or(Settling::Unlinked, |link| Settling::Running {
                now,
                retry: link.retry,
                edca: &link.edca,
            });
        let budget = |record: &Frame<1>| {
            rates
                .single(PpduPlan {
                    tid: record.tid,
                    kind: PpduKind::Single,
                })
                .map(|plan| plan.transmissions())
        };
        let ended = settle_one(
            port,
            settling,
            &|record: &Frame<1>| self.holds(record),
            budget,
            events,
        )?;
        // The category's window moves at its chain's end, from the set the
        // link holds now.
        self.contended(ended.category, ended.window);
        if let (Some((_, tid)), Some(head)) = (ended.of, ended.window_to) {
            if ended.dropped == 0 {
                self.advance(tid, head);
            } else {
                self.passed(tid, head);
            }
        }
        Some(ended)
    }

    /// `tid`'s window, when it has one.
    fn window_mut(&mut self, tid: WmmUserPriority) -> Option<&mut TxWindow> {
        tid.select_mut(&mut self.current_mut()?.windows).as_mut()
    }

    /// Move `tid`'s window to `head`, never back, when `tid` has a window.
    fn advance(&mut self, tid: WmmUserPriority, head: SequenceNumber) -> Option<&mut TxWindow> {
        let window = self.window_mut(tid)?;
        if window.head.precedes(head) {
            window.head = head;
        }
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
}

/// The radio stopped, every chain on the air ended by its stop: each is
/// settled, one a hardware queue, every frame of it lost with its fate
/// unknown, and every frame left is withdrawn, left behind, so the port
/// holds no frame after. Both forms rest so.
pub(crate) fn rest_port<'id, P, E, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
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
            Settling::Resting,
            &|_: &Frame<PEERS>| true,
            |_: &Frame<PEERS>| None,
            events,
        );
        if ended.is_none() {
            break;
        }
    }
    for category in WmmAccessCategory::ALL {
        withdraw_named(port, category, |_| true, events, |_| {});
    }
}

/// What a publication's head turned out to be.
#[derive(Clone, Copy, Debug)]
enum Head {
    /// The port has not asked yet, or the head goes alone or waits.
    Asked,
    /// The head is of an ended link: nothing goes, and it is withdrawn.
    EndedLink,
    /// The head's MSDU outlived its lifetime: nothing goes, and it is
    /// withdrawn.
    Expired {
        tid: WmmUserPriority,
        sequence: SequenceNumber,
    },
    /// The head's single plan is shorter now than its single transmissions:
    /// nothing goes, and it is withdrawn.
    RetryLimit {
        tid: WmmUserPriority,
        sequence: SequenceNumber,
    },
    /// The head began an aggregate, whose frames join it.
    Joining(Joining),
}

/// One access category's publication, asked by the port of its list's
/// records ([`Publish`]).
struct Publication<'p, 'r, 'id, K, R, D> {
    plane: &'p DataPlane<K>,
    /// What the port aggregates.
    ampdu: &'p AmpduCapabilities,
    rates: &'r mut R,
    now: Instant,
    head: Head,
    /// What a chain of the category contends by.
    contention: Contending<'p, K>,
    /// The source the start's backoff is drawn of.
    draws: &'r mut D,
    brand: PhantomData<fn(&'id ()) -> K>,
}

/// An access category's contention as its next start reads it: the link's
/// set, lent, and the category's window.
pub(crate) struct Contending<'e, K> {
    pub(crate) edca: &'e SupportedEdca<K>,
    pub(crate) category: WmmAccessCategory,
    pub(crate) window: WindowExponent<K>,
}

impl<K> Clone for Contending<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for Contending<'_, K> {}

impl<K: Ieee80211Capabilities> Contending<'_, K> {
    /// The contention of one start, its backoff drawn of `draws`.
    pub(crate) fn start(self, draws: &mut impl BackoffSource) -> Contention<K> {
        self.edca
            .contention(self.category, self.window, draws.draw())
    }

    /// The time the frames of a chain, `head` and then `rest`, have left
    /// to live at `now`: the largest remaining lifetime among them, so that
    /// a port's cut of a chain waiting on its queue takes no frame before
    /// its own lifetime; a frame of a shorter one is dropped at the
    /// settlement.
    pub(crate) fn lifetime<'r, const PEERS: usize>(
        self,
        now: Instant,
        head: &'r Frame<PEERS>,
        rest: impl Iterator<Item = &'r Frame<PEERS>>,
    ) -> RemainingLifetime {
        let left = |frame: &Frame<PEERS>| {
            self.edca
                .remaining(self.category, now.saturating_duration_since(frame.admitted))
        };
        rest.fold(left(head), |most, frame| most.max(left(frame)))
    }
}

/// An aggregate's frames as they join: the head's TID and link, the bound
/// and window they join under, and what joined.
#[derive(Clone, Copy, Debug)]
struct Joining {
    tid: WmmUserPriority,
    link: LinkSerial,
    window: TxWindow,
    limit: PpduLimit,
    /// The least octets between two subframes' starts.
    minimum: u32,
    count: usize,
    length: AmpduLength,
}

impl Joining {
    /// The aggregate's length with `record`, when it joins: it follows the
    /// head, within the bound.
    fn with(&self, record: &Frame<1>) -> Option<AmpduLength> {
        if !follows(record, self.tid, self.link, self.window)
            || self.count >= self.limit.subframes()
        {
            return None;
        }
        let empty = self.length.empty_delimiters(self.minimum);
        let length = self.length.with(empty, record.psdu);
        (length.octets() <= self.limit.octets()).then_some(length)
    }

    /// `record` joins when it fits: counted.
    fn join(&mut self, record: &Frame<1>) -> Joins {
        let Some(length) = self.with(record) else {
            return Joins::No;
        };
        self.count = self.count.saturating_add(1);
        self.length = length;
        Joins::Yes
    }
}

/// Whether `record` may stand in an aggregate of `tid` and `link` under
/// `window`: it is of the same TID and link, and inside the window.
fn follows(record: &Frame<1>, tid: WmmUserPriority, link: LinkSerial, window: TxWindow) -> bool {
    record.tid == tid && record.link == link && !window.ahead(record.sequence)
}

impl<'id, K, R, D> Publish<Frame<1>, SinglePlan<'id, K>, AggregatePlan<'id, K>, K>
    for Publication<'_, '_, 'id, K, R, D>
where
    K: Ieee80211Capabilities,
    R: PlanRates<'id, K>,
    D: BackoffSource,
{
    fn contention(&mut self) -> Contention<K> {
        self.contention.start(self.draws)
    }

    fn lifetime<'f>(
        &mut self,
        head: &'f Frame<1>,
        rest: impl Iterator<Item = &'f Frame<1>>,
    ) -> RemainingLifetime {
        self.contention.lifetime(self.now, head, rest)
    }

    fn first(
        &mut self,
        head: &Frame<1>,
        next: Option<&Frame<1>>,
    ) -> Option<Ppdu<SinglePlan<'id, K>, AggregatePlan<'id, K>>> {
        let Some(link) = self.plane.link_of(head) else {
            self.head = Head::EndedLink;
            return None;
        };
        if expired(
            head,
            self.now,
            link.edca.msdu_lifetime(head.tid.access_category()),
        ) {
            self.head = Head::Expired {
                tid: head.tid,
                sequence: head.sequence,
            };
            return None;
        }
        let tid = head.tid;
        // Every individually addressed HE PPDU of a BSS that advertises an
        // HE TXOP Duration RTS Threshold goes behind RTS/CTS, its retries
        // and an aggregate alike: the plane estimates no TXOP duration.
        let mut policy = oer_protocols_ieee80211_core_upper_mac::ProtectionPolicy::new(
            oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold::Off,
        );
        policy.install_bss(link.protection);
        // An aggregate under the TID's agreement on an HT link, when the
        // record after the head may stand in it, the rate selection gives
        // it a rate, and the two fit what it sends in its time; a single
        // MPDU otherwise, at its plan's stage. The bound is computed here,
        // of the rate the aggregate goes at and the set its category
        // contends by now, so that neither is ever an earlier one's.
        if let (Some(window), Some(ht), Some(next)) = (*tid.select(&link.windows), link.ht, next)
            && follows(next, tid, head.link, window)
            && let Some(AggregateRates { rate }) = self.rates.aggregate(PpduPlan {
                tid,
                kind: PpduKind::Aggregate,
            })
        {
            let phy = rate.rate().get();
            let protection = policy.every_he_txop_protection(phy);
            let minimum = rate.minimum_subframe(ht.spacing);
            let txop = link
                .edca
                .get()
                .wmm()
                .access_category(tid.access_category())
                .txop_limit;
            let joining = Joining {
                tid,
                link: head.link,
                window,
                limit: PpduLimit::new(
                    usize::from(self.ampdu.max_subframes),
                    rate.longest().get().min(ht.max_length),
                    phy,
                    aggregate_air(phy, protection, txop),
                ),
                minimum: minimum.octets(),
                count: 1,
                length: AmpduLength::of_head(head.psdu),
            };
            if joining.with(next).is_some() {
                self.head = Head::Joining(joining);
                return Some(Ppdu::Aggregate(AggregatePpdu {
                    rate: rate.in_bss(link.color),
                    minimum,
                    protection,
                }));
            }
        }
        // The plan is asked at each publication: the head's singles pick its
        // stage of the plan as it is now. No plan sends nothing and the head
        // waits; a plan shorter now than the head's single transmissions has
        // spent them, and the head is withdrawn.
        // The station's frames go to its access point, an individual
        // address: each solicits an Ack.
        let Some(stage) = self
            .rates
            .single(PpduPlan {
                tid,
                kind: PpduKind::Single,
            })?
            .stage_at(head.singles, TxResponse::Ack)
        else {
            self.head = Head::RetryLimit {
                tid,
                sequence: head.sequence,
            };
            return None;
        };
        Some(Ppdu::Single(SinglePlan {
            protection: policy.every_he_txop_protection(stage.rate.get()),
            ..stage.in_bss(link.color)
        }))
    }

    fn joins(&mut self, next: &Frame<1>) -> Joins {
        match &mut self.head {
            Head::Joining(joining) => joining.join(next),
            Head::Asked | Head::EndedLink | Head::Expired { .. } | Head::RetryLimit { .. } => {
                Joins::No
            }
        }
    }
}

/// Write the front of the MPDU of `header` flush against the end of
/// `front`, from the network's Ethernet header `ethernet`: the MAC header
/// with `sequence_number` and the TID `priority`, the CCMP header `ccmp` on
/// a protected link and LLC/SNAP.
fn write_front(
    front: &mut [u8; FRONT],
    header: &StaDataHeaderTemplate,
    ethernet: &[u8; ETHERNET_HEADER_LEN],
    priority: WmmUserPriority,
    sequence_number: SequenceNumber,
    ccmp: Option<[u8; CCMP_HEADER_LEN]>,
) {
    // The Ethernet header: destination, source, EtherType.
    let [d0, d1, d2, d3, d4, d5, _, _, _, _, _, _, e0, e1] = *ethernet;
    let fields = StaDataHeaderFields {
        destination: Eui48::new([d0, d1, d2, d3, d4, d5]),
        sequence_number,
        priority,
        ether_type: EtherType::from_octets([e0, e1]),
    };
    header.write_before(fields, front);
    if let Some(ccmp) = ccmp {
        // The CCMP header follows the MAC header, before LLC/SNAP.
        let [.., c0, c1, c2, c3, c4, c5, c6, c7, _, _, _, _, _, _, _, _] = front;
        let [p0, p1, p2, p3, p4, p5, p6, p7] = ccmp;
        (*c0, *c1, *c2, *c3, *c4, *c5, *c6, *c7) = (p0, p1, p2, p3, p4, p5, p6, p7);
    }
}

#[cfg(test)]
mod tests;
