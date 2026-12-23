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
//! A TID is laid while the frames that wait in its list, those not in the
//! chain out, are fewer than its next publication takes: the port's
//! subframes, one for a TID without an operational agreement; the frames a
//! settlement kept count, and the hardware queue may be sending, so that the
//! next chain is ready at this one's end. One publication lies so an access
//! category: a TID waits while another of its category has frames that wait.
//! An MSDU that cannot be laid now waits in the network's queue
//! ([`Intake::Wait`]).
//!
//! [`DataPlane::publish`] asks the port to publish, an access category after
//! another, the list of one of its TIDs with frames that wait, as its caller
//! chooses: the head's record names the PPDU, an A-MPDU under its TID's
//! agreement when the rate selection gives it a rate and the record after
//! it joins within the time the category's TXOP limit leaves at that rate,
//! else one transmission of a
//! single MPDU at the stage of its plan that its single transmissions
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
//! The end also teaches the rate selection
//! ([`RateLesson`]) and charges what it cost ([`crate::cost`]).
//!
//! The plane reads no clock: every instant is the caller's.

use super::{AggregateRetry, DataProtection, MAX_AGGREGATE};
use crate::aggregate::PpduLimit;
use crate::cost::aggregate_air;
use crate::engine::Peer;
use crate::events::{DataEvent, DataLoss};
use crate::numbers::{LinkSpace, TxNumbers};
use crate::queues::{QueueId, QueueSet};
use crate::record::{
    AggregatePlan, Attempt, Ended, EngineTx, Frame, LinkSerial, NextWindow, Settling, SinglePlan,
    expired, publish_chosen, settle_one, waiting, withdraw_waiting,
};
use core::marker::PhantomData;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::{EthernetHeader, HEADER_LEN as ETHERNET_HEADER_LEN};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateOutcome, AggregatePpdu, AmpduCapabilities, AmpduRate, BackoffSource, ByCategory,
    Contention, EdcaParameterSet, Ieee80211Capabilities, InterfaceRole, Joins, Laying, MpduLength,
    NotLaid, OpenGate, PortRate, Ppdu, Publish, Published, RemainingLifetime, RetryPlan,
    RxMetadata, SingleEnd, SingleOutcome, SingleResponse, SupportedEdca, TxOutcome, TxQueue,
    TxResponse, TxTypes, Waiting, WindowExponent,
};
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpTxPacketNumber;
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
    data::{DataHeaderFields, DataHeaderTemplate, PeerQos},
    frame::FrameProtection,
    security::LinkProtection,
    sequence::SequenceNumber,
};

/// The FCS every MPDU carries on the air (IEEE Std 802.11-2020, 9.2.4.8).
const FCS_LEN: usize = 4;

/// The longest front of an MPDU: its MAC header, the CCMP header and
/// LLC/SNAP.
const FRONT: usize = DataHeaderTemplate::MAX_PREFIX_LEN;

/// What a peer's HT Capabilities ask of the A-MPDUs it is sent.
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
    /// The protection facts of the BSS; the publications follow its HE TXOP
    /// Duration RTS Threshold
    /// ([`ProtectionPolicy::every_he_txop_protection`](oer_protocols_ieee80211_core_upper_mac::ProtectionPolicy::every_he_txop_protection)).
    pub protection: oer_protocols_ieee80211_core_upper_mac::protection::BssProtection,
    /// The color its HE PPDUs carry: the BSS's while it uses one, else
    /// [`BssColor::ZERO`].
    pub color: BssColor,
}

impl<K: Ieee80211Capabilities> BssData<K> {
    /// Before a BSS is known: the standard's default set, no protection and
    /// no color (IEEE Std 802.11-2020, 9.4.2.28, Table 9-155).
    pub fn unknown() -> Self {
        Self {
            edca: const {
                match SupportedEdca::new(EdcaParameterSet::STANDARD_DEFAULT) {
                    Some(edca) => edca,
                    None => panic!("a port contends by the standard's default set"),
                }
            },
            protection: Default::default(),
            color: BssColor::ZERO,
        }
    }
}

impl<K> Clone for BssData<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for BssData<K> {}
impl<K> PartialEq for BssData<K> {
    fn eq(&self, other: &Self) -> bool {
        self.edca == other.edca && self.protection == other.protection && self.color == other.color
    }
}
impl<K> Eq for BssData<K> {}
impl<K> core::fmt::Debug for BssData<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BssData")
            .field("edca", &self.edca)
            .field("protection", &self.protection)
            .field("color", &self.color)
            .finish()
    }
}

/// One peer's link, which the plane holds while the peer is linked
/// ([`DataPlane::link`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerLink {
    /// The prefix of every data MPDU of the link.
    pub header: DataHeaderTemplate,
    /// How often a frame a BlockAck missed is retried; `None` for a link
    /// without transmit agreements, whose frames never aggregate.
    pub retry: Option<AggregateRetry>,
    /// The peer's A-MPDU limits; `None` for a peer without HT.
    pub ht: Option<HtLimits>,
    /// Each TID's operational transmit Block Ack window.
    pub windows: [Option<TxWindow>; 8],
    /// Whether the association protects its individually addressed robust
    /// management frames: then a received Block Ack Action is the
    /// controller's to verify.
    pub management: FrameProtection,
}

/// A station's link as its controller hands it over: its access point's, and
/// what the BSS it joined goes by.
pub struct DataLink<K> {
    pub bss: BssData<K>,
    pub peer: PeerLink,
}

impl<K> Clone for DataLink<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for DataLink<K> {}
impl<K> PartialEq for DataLink<K> {
    fn eq(&self, other: &Self) -> bool {
        self.bss == other.bss && self.peer == other.peer
    }
}
impl<K> Eq for DataLink<K> {}
impl<K> core::fmt::Debug for DataLink<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DataLink")
            .field("bss", &self.bss)
            .field("peer", &self.peer)
            .finish()
    }
}

/// A link its controller makes: the plane's data state, the port's link its
/// frames are laid for, and its transmit numbers.
pub struct NewLink<L> {
    pub data: PeerLink,
    pub port: L,
    pub numbers: TxNumbers,
}

/// Whether a peer of the plane has a link.
enum Linkage<L, X> {
    Unlinked,
    Linked(Linked<L, X>),
}

/// A linked peer: all that its link is, and `X`, what the plane's holder
/// keeps of it, for as long as it is linked.
pub(crate) struct Linked<L, X> {
    pub(crate) link: PeerLink,
    /// The port's link its frames are laid for.
    port: L,
    /// The link's transmit numbers.
    pub(crate) numbers: TxNumbers,
    pub(crate) kept: X,
    /// What the port aggregates, a constant of the installation.
    ampdu: AmpduCapabilities,
    /// The generation of the link, which each record of it carries.
    generation: LinkSerial,
}

impl<L, X> Linked<L, X> {
    /// The most frames `tid`'s next publication takes: the port's subframes
    /// under an agreement on an HT link, one without. The time an aggregate
    /// lasts at the rate it goes at may cut it shorter: what it leaves waits
    /// in the list.
    fn publication_size(&self, tid: WmmUserPriority) -> usize {
        if self.link.ht.is_none() || tid.select(&self.link.windows).is_none() {
            return 1;
        }
        match usize::from(self.ampdu.max_subframes) {
            0 => 1,
            more if more > MAX_AGGREGATE => MAX_AGGREGATE,
            most => most,
        }
    }

    /// Move `tid`'s window to `head`, never back, when `tid` has a window.
    fn advance(&mut self, tid: WmmUserPriority, head: SequenceNumber) -> Option<&mut TxWindow> {
        let window = tid.select_mut(&mut self.link.windows).as_mut()?;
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
    /// An EAPOL frame from an access point's network: what a client is sent
    /// of EAPOL is the controller's alone (Wi-Fi Alliance WPA3 Specification
    /// 4.0, 14.9).
    ForwardedEapol,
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
pub struct PpduPlan<const PEERS: usize> {
    /// The queue of its frames: their peer and TID.
    pub queue: QueueId<PEERS>,
    /// Single MPDU or A-MPDU.
    pub kind: PpduKind,
}

impl<const PEERS: usize> PpduPlan<PEERS> {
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
pub trait PlanRates<'id, K, const PEERS: usize> {
    /// The plan of a single MPDU of `plan`; `None` when the policy gives
    /// none now, and the list waits.
    fn single(&mut self, plan: PpduPlan<PEERS>) -> Option<RetryPlan<PortRate<'id, K>>>;
    /// The rates of an aggregate of `plan`; `None` when the policy sends no
    /// aggregate now, and the list's head goes as a single MPDU.
    ///
    /// The answer may stay unused: the frame after the head may not fit what
    /// the rate sends in the aggregate's time, and the head goes as a single
    /// MPDU then. So a policy changes nothing by being asked: it learns of
    /// an aggregate at its end.
    fn aggregate(&mut self, plan: PpduPlan<PEERS>) -> Option<AggregateRates<'id, K>>;
}

/// An aggregate's rates, as its rate selection answers them.
pub struct AggregateRates<'id, K> {
    /// The aggregate's rate.
    pub rate: AmpduRate<'id, K>,
}

/// What one chain's end teaches the rate selection, in the outcome form it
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

/// One MSDU offered to the plane: its Ethernet frame, read where the
/// network keeps it, its user priority and the instant it is offered.
#[derive(Clone, Copy, Debug)]
pub struct Offered<'f, const PEERS: usize> {
    /// The peer it goes to.
    pub peer: Peer<PEERS>,
    /// Its Ethernet frame: its header, then its payload.
    pub frame: &'f [u8],
    /// Its user priority.
    pub priority: WmmUserPriority,
    /// The instant it is offered.
    pub now: Instant,
}

/// An interface's data plane: plain data of its BSS and of its `PEERS`
/// peers, of a port whose capabilities are `K` and whose links are `L`; `X`
/// is what its holder keeps of a linked peer. The one table of the peers. The
/// port holds the frames.
pub struct DataPlane<K, L, X, const PEERS: usize> {
    bss: BssData<K>,
    /// Each access category's contention window, the exponent its next start
    /// draws in (IEEE Std 802.11-2020, 10.23.2.2): of the interface, whoever
    /// the chain goes to.
    windows: ByCategory<WindowExponent<K>>,
    /// The generation of the last link made.
    generation: LinkSerial,
    peers: [Linkage<L, X>; PEERS],
}

impl<K: Ieee80211Capabilities, L, X, const PEERS: usize> DataPlane<K, L, X, PEERS> {
    /// The plane of `bss`, no peer linked. Each access category's window
    /// starts at its ECWmin.
    pub fn new(bss: BssData<K>) -> Self {
        Self {
            windows: ByCategory::from_fn(|category| bss.edca.least(category)),
            bss,
            generation: LinkSerial::BEFORE_ANY,
            peers: [const { Linkage::Unlinked }; PEERS],
        }
    }

    /// The interface joined `bss`: each access category's window starts at
    /// its ECWmin.
    pub fn join(&mut self, bss: BssData<K>) {
        self.windows = ByCategory::from_fn(|category| bss.edca.least(category));
        self.bss = bss;
    }

    /// `peer`, when it is linked.
    pub(crate) fn linked(&self, peer: Peer<PEERS>) -> Option<&Linked<L, X>> {
        match peer.entry(&self.peers) {
            Linkage::Linked(linked) => Some(linked),
            Linkage::Unlinked => None,
        }
    }

    /// The same, lent.
    pub(crate) fn linked_mut(&mut self, peer: Peer<PEERS>) -> Option<&mut Linked<L, X>> {
        match peer.slot(&mut self.peers) {
            Linkage::Linked(linked) => Some(linked),
            Linkage::Unlinked => None,
        }
    }

    /// `peer`'s link, when it has one.
    pub fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink> {
        self.linked(peer).map(|linked| &linked.link)
    }

    /// The linked peer at `address`, with its link.
    pub(crate) fn at(&self, address: Eui48) -> Option<(Peer<PEERS>, &PeerLink)> {
        Peer::every().find_map(|peer| {
            let link = self.link_of(peer)?;
            (link.header.receiver() == address).then_some((peer, link))
        })
    }

    /// The same peer, lent.
    pub(crate) fn at_mut(&mut self, address: Eui48) -> Option<(Peer<PEERS>, &mut Linked<L, X>)> {
        let (peer, _) = self.at(address)?;
        Some((peer, self.linked_mut(peer)?))
    }

    /// Take the next number of `space` of `peer`'s link, for a frame of its
    /// controller; `None` without the link, or for a TID of a link without
    /// QoS.
    pub fn number(&mut self, peer: Peer<PEERS>, space: LinkSpace) -> Option<SequenceNumber> {
        self.linked_mut(peer)?.numbers.take(space)
    }

    /// The plane's whole state, for the engine's search, `kept` naming what
    /// is kept of a peer.
    #[cfg(test)]
    pub(crate) fn key(&self, kept: impl Fn(&X) -> std::string::String) -> std::string::String
    where
        L: core::fmt::Debug,
    {
        let mut key = std::format!("{:?}|{:?}|{:?}", self.bss, self.windows, self.generation);
        for peer in &self.peers {
            key.push_str(&match peer {
                Linkage::Unlinked => "|free".into(),
                Linkage::Linked(linked) => std::format!(
                    "|{:?} {:?} {:?} {:?} {:?} {}",
                    linked.link,
                    linked.port,
                    linked.numbers.state_key(),
                    linked.ampdu,
                    linked.generation,
                    kept(&linked.kept)
                ),
            });
        }
        key
    }

    /// The TID an MSDU of user priority `priority` goes in to `peer`: its
    /// admitted user priority on a QoS link, UP0 otherwise; `None` without a
    /// link or an admitted access category.
    pub fn tid(&self, peer: Peer<PEERS>, priority: WmmUserPriority) -> Option<WmmUserPriority> {
        match self.link_of(peer)?.header.peer_qos() {
            PeerQos::Qos => {
                AcAdmission::from_edca(self.bss.edca.get().wmm()).admitted_user_priority(priority)
            }
            PeerQos::NonQos => Some(WmmUserPriority::UP0),
        }
    }

    /// The operational window of `queue`.
    pub fn window(&self, queue: QueueId<PEERS>) -> Option<TxWindow> {
        *queue.tid().select(&self.link_of(queue.peer())?.windows)
    }

    /// The head of `queue`'s window, when its recipient is owed a
    /// BlockAckReq to it.
    pub fn bar_owed(&self, queue: QueueId<PEERS>) -> Option<SequenceNumber> {
        self.window(queue)
            .filter(|window| window.request == BlockAckReq::Owed)
            .map(|window| window.head)
    }

    /// The BlockAckReq owed `queue`'s recipient went, to the window's head:
    /// it is owed no more.
    pub fn bar_sent(&mut self, queue: QueueId<PEERS>) {
        if let Some(linked) = self.linked_mut(queue.peer())
            && let Some(window) = queue.tid().select_mut(&mut linked.link.windows)
        {
            window.request = BlockAckReq::Settled;
        }
    }

    /// `peer` has `link`, on a port that aggregates as `ampdu` says, its
    /// holder keeping `kept` of it: every
    /// frame laid for it before is of an ended link. Its caller links a peer
    /// that is free, and ends the link ([`Self::stop`]) before it frees it.
    pub fn link(&mut self, peer: Peer<PEERS>, link: NewLink<L>, ampdu: AmpduCapabilities, kept: X) {
        let NewLink {
            data,
            port,
            numbers,
        } = link;
        self.generation = self.generation.next();
        *peer.slot(&mut self.peers) = Linkage::Linked(Linked {
            link: data,
            port,
            numbers,
            kept,
            ampdu,
            generation: self.generation,
        });
    }

    /// The BSS's EDCA set is `edca` from now on: an access point's beacons
    /// announced it. Each access category's window is held inside its new
    /// bounds; a chain on the air keeps the contention it started with, and
    /// the next start contends by the new set.
    pub fn edca(&mut self, edca: SupportedEdca<K>) {
        self.bss.edca = edca;
        for (category, window) in self.windows.each_mut() {
            *window = edca.within(category, *window);
        }
    }

    /// The window of `category` after a chain of it ended as `next` says.
    fn contended(&mut self, category: WmmAccessCategory, next: NextWindow) {
        let window = self.windows.at_mut(category);
        *window = match next {
            NextWindow::Least => self.bss.edca.least(category),
            NextWindow::Widened => self.bss.edca.widened(category, *window),
        };
    }

    /// End `peer`'s link: every frame of it that waits in the port is
    /// withdrawn, left behind, and the link's place, its agreements' windows
    /// with it, is free again. A chain on the air settles at its end, its
    /// frames leaving without a lesson.
    pub fn stop<'id, P, E, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        *peer.slot(&mut self.peers) = Linkage::Unlinked;
        for tid in WmmUserPriority::ALL {
            withdraw_waiting(port, QueueId::new(peer, tid), events, |_| {});
        }
    }

    /// Withdraw every frame of `peer` that waits in the port, keeping the
    /// link: the frames written under the link's key before a new one
    /// replaces it carry that key's packet numbers. Each is left behind. What
    /// went, a TID each, in [`WmmUserPriority::select`]'s order. Its caller
    /// waited for every chain written under the key to end.
    pub fn withdraw_unpublished<'id, P, E, const BYTES: usize, const FRAMES: usize>(
        &self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> [Withdrawn; 8]
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        // `ALL` is in `select`'s order: the array is each TID's.
        WmmUserPriority::ALL.map(|tid| withdraw_queue(QueueId::new(peer, tid), port, events))
    }

    /// The frames that wait in `queue`, written under the key its link had, go
    /// on under the one whose `numbers` these are: each takes the next of them,
    /// in the order it goes, and keeps its Sequence Number, its Retry bit and
    /// its attempts. An open link's have no packet number and stay as they are.
    /// Its caller waited for every chain written under the key to end, so no
    /// aggregate has frames of both. A frame that has no buffer to be written in is
    /// lost, and the TID's window moves past it.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 12.5.3.3 (a packet number is used once with
    /// one temporal key) and 9.7.3 (the MPDUs of an A-MPDU have one Key ID,
    /// which two pairwise keys share).
    ///
    /// # Errors
    ///
    /// [`NotRenumbered`]: some may still have a number of the old key, and none
    /// of the queue may go.
    pub(crate) fn renumber<'id, P, E, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        numbers: &mut CcmpTxPacketNumber,
        events: &mut E,
    ) -> Result<(), NotRenumbered>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
        E: EventSink<DataEvent>,
    {
        // Without a link nothing of the peer waits.
        let Some(linked) = self.linked_mut(queue.peer()) else {
            return Ok(());
        };
        let header = &linked.link.header;
        let mut spent = Ok(());
        // The oldest that still waits, and whether one was lost.
        let mut oldest = None;
        let mut lost = false;
        port.rewrite(queue, |record, found| match found {
            Waiting::Mpdu(mpdu) => {
                oldest = oldest.or(Some(record.sequence));
                match numbers.allocate() {
                    Ok(number) => {
                        header.renumber(mpdu, CcmpHeader::new(number, CcmpKeyId::PAIRWISE));
                    }
                    Err(_) => spent = Err(NotRenumbered),
                }
            }
            Waiting::Lost => {
                report(events, || DataEvent::DataLost(DataLoss::BufferLost));
                lost = true;
            }
        });
        if lost {
            let tid = queue.tid();
            let head = oldest.unwrap_or_else(|| linked.numbers.next(tid));
            linked.passed(tid, head);
        }
        spent
    }

    /// The number `back` makes of `queue`'s next one is its next: the numbers
    /// from it on named no frame that was transmitted. Without one the
    /// numbers stay.
    pub(crate) fn rewind(
        &mut self,
        queue: QueueId<PEERS>,
        back: impl FnOnce(SequenceNumber) -> Option<SequenceNumber>,
    ) {
        if let Some(linked) = self.linked_mut(queue.peer())
            && let Some(next) = back(linked.numbers.next(queue.tid()))
        {
            linked.numbers.rewind(queue.tid(), next);
        }
    }

    /// A frame of `queue` that was transmitted went home unsent again, the
    /// port holding nothing of it: the window moves past it to the TID's
    /// next number, and a BlockAckReq to that head is owed.
    pub(crate) fn rehead(&mut self, queue: QueueId<PEERS>) {
        if let Some(linked) = self.linked_mut(queue.peer()) {
            let next = linked.numbers.next(queue.tid());
            linked.passed(queue.tid(), next);
        }
    }

    /// `queue`'s transmit agreement became operational with `window`, or
    /// ended (`None`). Frames of a TID without agreement go as single
    /// MPDUs.
    pub fn agreement(&mut self, queue: QueueId<PEERS>, window: Option<TxWindow>) {
        if let Some(linked) = self.linked_mut(queue.peer()) {
            *queue.tid().select_mut(&mut linked.link.windows) = window;
        }
    }

    /// Lay the `offered` MSDU to its peer into the port as one MPDU of the
    /// port's link: its front written from the link's template, with the
    /// next sequence number of its TID and, on a protected link,
    /// the CCMP header of `key`'s next packet number. The port lends a buffer first,
    /// and both numbers are drawn as the frame is laid in it: none is
    /// drawn for an MSDU that waits or is refused. A frame that waits behind a chain holds its access
    /// category's next publication while its peer's data `goes`.
    pub fn intake<'id, I, P, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        goes: impl Fn(Peer<PEERS>) -> bool,
        offered: Offered<'_, PEERS>,
        key: Option<&mut CcmpTxPacketNumber>,
    ) -> Intake
    where
        I: InterfaceRole,
        P: EngineTx<'id, PEERS, BYTES, FRAMES> + TxTypes<Link<I> = L>,
    {
        let Offered {
            peer,
            frame,
            priority,
            now,
        } = offered;
        // The final priority names the frame's TID, its sequence space and
        // its access category; a non-QoS link has one queue, best effort.
        let tid = self.tid(peer, priority);
        let Linkage::Linked(linked) = peer.slot(&mut self.peers) else {
            return Intake::Refused(IntakeRefusal::NoLink);
        };
        let Some(tid) = tid else {
            return Intake::Refused(IntakeRefusal::NoAdmittedAccessCategory);
        };
        let header = linked.link.header;
        let protection = match header.protection() {
            LinkProtection::Open => DataProtection::Open,
            LinkProtection::Ccmp => DataProtection::Ccmp(()),
        };
        if (header.peer_qos() == PeerQos::Qos) != linked.numbers.qos() {
            return Intake::Refused(IntakeRefusal::Numbering);
        }
        if let (DataProtection::Ccmp(()), None) = (protection, &key) {
            return Intake::Refused(IntakeRefusal::NoKey);
        }
        let Ok((_, payload)) = EthernetHeader::parse(frame) else {
            return Intake::Refused(IntakeRefusal::ShortFrame);
        };
        let mic = match protection {
            DataProtection::Open => 0,
            DataProtection::Ccmp(()) => CCMP_MIC_LEN,
        };
        let prefix = header.prefix_len();
        let mpdu = prefix.get().checked_add(payload.len());
        let (Some(_), Some(length), Some(psdu)) = (
            mpdu.and_then(MpduLength::<P::Caps>::new),
            mpdu.and_then(|mpdu| Length::<BYTES>::new(mpdu).ok()),
            mpdu.and_then(|mpdu| mpdu.checked_add(mic)?.checked_add(FCS_LEN))
                .and_then(|psdu| u16::try_from(psdu).ok()),
        ) else {
            return Intake::Refused(IntakeRefusal::TooLong);
        };
        let sequence = linked.numbers.next(tid);
        if (*tid.select(&linked.link.windows)).is_some_and(|window| window.ahead(sequence)) {
            return Intake::Wait(Waits::Window);
        }
        let queue = QueueId::new(peer, tid);
        // A TID is laid while the frames that wait in its list, those not in
        // the chain out, are fewer than its next publication takes: what a
        // settlement kept counts, and the hardware queue may be sending, so
        // that the next chain is ready at the end of this one. Another queue
        // of its category with frames that wait has the next chain.
        let mut others = waiting(port, queue.category(), goes);
        others.remove(queue);
        if !others.is_empty() || port.queue(queue).waiting().get() >= linked.publication_size(tid) {
            return Intake::Wait(Waits::Queue);
        }
        let Ok(mut room) = port.lend(queue, prefix) else {
            return Intake::Wait(Waits::Buffers);
        };
        crate::mpdu::fill(&mut room, frame);
        let link = &linked.port;
        let numbers = &mut linked.numbers;
        let generation = linked.generation;
        let laid = port.lay::<I, _>(room, |queue, octets| {
            // Its Ethernet header lies at the end of the front's octets.
            let Some(ethernet) = octets.last_chunk::<ETHERNET_HEADER_LEN>() else {
                return Err(IntakeRefusal::ShortFrame);
            };
            let ethernet = EthernetHeader::from_bytes(ethernet);
            let ccmp = match (protection, key) {
                (DataProtection::Open, _) => None,
                (DataProtection::Ccmp(()), Some(key)) => {
                    let Ok(number) = key.allocate() else {
                        return Err(IntakeRefusal::PacketNumberExhausted);
                    };
                    Some(CcmpHeader::new(number, CcmpKeyId::PAIRWISE).encode())
                }
                (DataProtection::Ccmp(()), None) => return Err(IntakeRefusal::NoKey),
            };
            let sequence = numbers.counter(queue.tid()).take();
            let fields = DataHeaderFields {
                msdu: ethernet.into(),
                sequence_number: sequence,
                priority: queue.tid(),
            };
            let mut front = [0_u8; FRONT];
            write_front(&mut front, &header, fields, ccmp);
            // The front is flush against the end of its array, and ends with the
            // octets it was lent.
            for (place, octet) in octets.iter_mut().rev().zip(front.into_iter().rev()) {
                *place = octet;
            }
            Ok(Laying {
                link,
                record: Frame {
                    sequence,
                    link: generation,
                    psdu,
                    admitted: now,
                    attempts: 0,
                    singles: 0,
                },
                length,
            })
        });
        match laid {
            Ok(()) => Intake::Taken(tid),
            Err(NotLaid::Refused(reason)) => Intake::Refused(reason),
            // Its link ended while the buffer was out.
            Err(NotLaid::Disowned) => Intake::Refused(IntakeRefusal::NoLink),
        }
    }

    /// Publish each access category whose hardware queue is free, as
    /// `starting`'s rates give the plans theirs, behind the open gate: a head
    /// whose MSDU outlived its lifetime is withdrawn, expired, and its list
    /// asked again; a head whose single plan is shorter now than its
    /// transmissions is withdrawn at its retry limit. A withdrawn frame of a
    /// TID with a window moves the window past it and owes the recipient a
    /// BlockAckReq. A chain that goes contends by its category's AIFSN,
    /// TXOP limit and window, its backoff drawn as it starts.
    /// Of a category's queues with frames that wait, of the peers whose data
    /// `goes`, `choose` names the one that goes. Whether a chain went
    /// ([`Publishing`]).
    pub fn publish<'id, P, R, E, D, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        goes: impl Fn(Peer<PEERS>) -> bool,
        choose: impl Fn(QueueSet<PEERS>) -> Option<QueueId<PEERS>>,
        mut starting: Starting<'_, R, D>,
        events: &mut E,
    ) -> Publishing
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'id, K, PEERS>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        publish_chosen(port, goes, choose, |port, queue| {
            self.attempt(port, queue, &mut starting, events)
        })
    }

    /// Publish the frames at the head of `queue`, or withdraw a head that is
    /// not to go any more.
    fn attempt<'id, P, R, E, D, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        queue: QueueId<PEERS>,
        starting: &mut Starting<'_, R, D>,
        events: &mut E,
    ) -> Attempt
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'id, K, PEERS>,
        E: EventSink<DataEvent>,
        D: BackoffSource,
    {
        let Some(linked) = self.linked(queue.peer()) else {
            return Attempt::Waits;
        };
        let now = starting.now;
        let (rates, draws) = (&mut *starting.rates, &mut *starting.draws);
        let category = queue.category();
        let mut publication = Publication {
            bss: &self.bss,
            linked,
            queue,
            rates,
            now,
            head: Head::Asked,
            contention: Contending {
                edca: &self.bss.edca,
                category,
                window: *self.windows.at(category),
            },
            draws,
            brand: PhantomData,
        };
        match port.publish(queue, &mut publication) {
            Published::Sent => return Attempt::Went,
            Published::Busy => return Attempt::Busy,
            Published::Lost(record) => {
                report(events, || DataEvent::DataLost(DataLoss::BufferLost));
                if let Some(linked) = self.linked_mut(queue.peer()) {
                    linked.passed(queue.tid(), record.sequence.wrapping_add(1));
                }
                return Attempt::Dropped;
            }
            Published::Nothing => {}
        }
        let (loss, sequence) = match publication.head {
            Head::Expired(sequence) => (DataLoss::Expired, sequence),
            Head::RetryLimit(sequence) => (DataLoss::RetryLimit, sequence),
            Head::Asked | Head::Joining(_) => return Attempt::Waits,
        };
        // No chain of the category is out, so the head is the oldest that
        // waits, and every number of the TID before it left the port settled:
        // the one after it is the oldest the window can still wait for.
        if port.withdraw(queue).is_some() {
            report(events, || DataEvent::DataLost(loss));
            if let Some(linked) = self.linked_mut(queue.peer()) {
                linked.passed(queue.tid(), sequence.wrapping_add(1));
            }
        }
        Attempt::Dropped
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
    ) -> Option<Ended<P::Ack, P::BlockAck, P::Denial, PEERS>>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        P::Ack: Copy,
        P::BlockAck: Copy,
        P::Denial: Copy,
        R: PlanRates<'id, K, PEERS>,
        E: EventSink<DataEvent>,
    {
        let settling = Settling::Running {
            now,
            edca: &self.bss.edca,
        };
        let budget = |queue: QueueId<PEERS>| {
            rates
                .single(PpduPlan {
                    queue,
                    kind: PpduKind::Single,
                })
                .map(|plan| plan.transmissions())
        };
        let current = |queue: QueueId<PEERS>, record: &Frame| {
            self.linked(queue.peer())
                .filter(|linked| linked.generation == record.link)
                .map(|linked| linked.link.retry)
        };
        let ended = settle_one(port, settling, &current, budget, events)?;
        // The category's window moves at its chain's end, from the set the
        // link holds now.
        self.contended(ended.queue.category(), ended.window);
        if let Some(head) = ended.window_to
            && let Some(linked) = self.linked_mut(ended.queue.peer())
        {
            let tid = ended.queue.tid();
            if ended.dropped == 0 {
                linked.advance(tid, head);
            } else {
                linked.passed(tid, head);
            }
        }
        Some(ended)
    }
}

/// The radio stopped, every chain on the air ended by its stop: each is
/// settled, one a hardware queue, every frame of it lost with its fate
/// unknown, and every frame left is withdrawn, left behind, so the port
/// holds no frame after.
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
            &|_: QueueId<PEERS>, _: &Frame| Some(None),
            |_: QueueId<PEERS>| None,
            events,
        );
        if ended.is_none() {
            break;
        }
    }
    for peer in Peer::every() {
        for tid in WmmUserPriority::ALL {
            withdraw_waiting(port, QueueId::new(peer, tid), events, |_| {});
        }
    }
}

/// What a publication's head turned out to be.
#[derive(Clone, Copy, Debug)]
enum Head {
    /// The port has not asked yet, or the head goes alone or waits.
    Asked,
    /// The MSDU of the head, of this number, outlived its lifetime: nothing
    /// goes, and it is withdrawn.
    Expired(SequenceNumber),
    /// The single plan of the head, of this number, is shorter now than its
    /// single transmissions: nothing goes, and it is withdrawn.
    RetryLimit(SequenceNumber),
    /// The head began an aggregate, whose frames join it.
    Joining(Joining),
}

/// The publication of one TID, asked by the port of its list's records
/// ([`Publish`]).
struct Publication<'p, 'r, 'id, K, L, X, R, D, const PEERS: usize> {
    bss: &'p BssData<K>,
    linked: &'p Linked<L, X>,
    queue: QueueId<PEERS>,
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
    pub(crate) fn lifetime<'r>(
        self,
        now: Instant,
        head: &'r Frame,
        rest: impl Iterator<Item = &'r Frame>,
    ) -> RemainingLifetime {
        let left = |frame: &Frame| {
            self.edca
                .remaining(self.category, now.saturating_duration_since(frame.admitted))
        };
        rest.fold(left(head), |most, frame| most.max(left(frame)))
    }
}

/// An aggregate's frames as they join: the bound and window they join under,
/// and what joined. They are the list's, so of the head's TID and link.
#[derive(Clone, Copy, Debug)]
struct Joining {
    window: TxWindow,
    limit: PpduLimit,
    /// The least octets between two subframes' starts.
    minimum: u32,
    count: usize,
    length: AmpduLength,
}

impl Joining {
    /// The aggregate's length with `record`, when it joins: inside the
    /// window, within the bound.
    fn with(&self, record: &Frame) -> Option<AmpduLength> {
        if self.window.ahead(record.sequence) || self.count >= self.limit.subframes() {
            return None;
        }
        let empty = self.length.empty_delimiters(self.minimum);
        let length = self.length.with(empty, record.psdu);
        (length.octets() <= self.limit.octets()).then_some(length)
    }

    /// `record` joins when it fits: counted.
    fn join(&mut self, record: &Frame) -> Joins {
        let Some(length) = self.with(record) else {
            return Joins::No;
        };
        self.count = self.count.saturating_add(1);
        self.length = length;
        Joins::Yes
    }
}

impl<'id, K, L, X, R, D, const PEERS: usize>
    Publish<Frame, SinglePlan<'id, K>, AggregatePlan<'id, K>, K>
    for Publication<'_, '_, 'id, K, L, X, R, D, PEERS>
where
    K: Ieee80211Capabilities,
    R: PlanRates<'id, K, PEERS>,
    D: BackoffSource,
{
    fn contention(&mut self) -> Contention<K> {
        self.contention.start(self.draws)
    }

    fn lifetime<'f>(
        &mut self,
        head: &'f Frame,
        rest: impl Iterator<Item = &'f Frame>,
    ) -> RemainingLifetime {
        self.contention.lifetime(self.now, head, rest)
    }

    fn first(
        &mut self,
        head: &Frame,
        next: Option<&Frame>,
    ) -> Option<Ppdu<SinglePlan<'id, K>, AggregatePlan<'id, K>>> {
        let (bss, queue) = (self.bss, self.queue);
        let (link, tid) = (&self.linked.link, queue.tid());
        if expired(
            head,
            self.now,
            bss.edca.msdu_lifetime(self.queue.category()),
        ) {
            self.head = Head::Expired(head.sequence);
            return None;
        }
        // Every individually addressed HE PPDU of a BSS that advertises an
        // HE TXOP Duration RTS Threshold goes behind RTS/CTS, its retries
        // and an aggregate alike: the plane estimates no TXOP duration.
        let mut policy = oer_protocols_ieee80211_core_upper_mac::ProtectionPolicy::new(
            oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold::Off,
        );
        policy.install_bss(bss.protection);
        // An aggregate under the TID's agreement on an HT link, when the
        // record after the head may stand in it, the rate selection gives
        // it a rate, and the two fit what it sends in its time; a single
        // MPDU otherwise, at its plan's stage. The bound is computed here,
        // of the rate the aggregate goes at and the set its category
        // contends by now, so that neither is ever an earlier one's.
        if let (Some(window), Some(ht), Some(next)) = (*tid.select(&link.windows), link.ht, next)
            && !window.ahead(next.sequence)
            && let Some(AggregateRates { rate }) = self.rates.aggregate(PpduPlan {
                queue,
                kind: PpduKind::Aggregate,
            })
        {
            let phy = rate.rate().get();
            let protection = policy.every_he_txop_protection(phy);
            let minimum = rate.minimum_subframe(ht.spacing);
            let txop = bss
                .edca
                .get()
                .wmm()
                .access_category(tid.access_category())
                .txop_limit;
            let joining = Joining {
                window,
                limit: PpduLimit::new(
                    usize::from(self.linked.ampdu.max_subframes),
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
                    rate: rate.in_bss(bss.color),
                    minimum,
                    protection,
                }));
            }
        }
        // The plan is asked at each publication: the head's singles pick its
        // stage of the plan as it is now. No plan sends nothing and the head
        // waits; a plan shorter now than the head's single transmissions has
        // spent them, and the head is withdrawn.
        // A queue is a linked peer's, an individual address: each of its
        // frames solicits an Ack.
        let Some(stage) = self
            .rates
            .single(PpduPlan {
                queue,
                kind: PpduKind::Single,
            })?
            .stage_at(head.singles, TxResponse::Ack)
        else {
            self.head = Head::RetryLimit(head.sequence);
            return None;
        };
        Some(Ppdu::Single(SinglePlan {
            protection: policy.every_he_txop_protection(stage.rate.get()),
            ..stage.in_bss(bss.color)
        }))
    }

    fn joins(&mut self, next: &Frame) -> Joins {
        match &mut self.head {
            Head::Joining(joining) => joining.join(next),
            Head::Asked | Head::Expired(_) | Head::RetryLimit(_) => Joins::No,
        }
    }
}

/// Write the front of the MPDU of `header` flush against the end of
/// `front`: the MAC header of `fields`, the CCMP header `ccmp` on a protected
/// link and LLC/SNAP.
fn write_front(
    front: &mut [u8; FRONT],
    header: &DataHeaderTemplate,
    fields: DataHeaderFields,
    ccmp: Option<[u8; CCMP_HEADER_LEN]>,
) {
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
