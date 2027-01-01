//! The frames of an interface that are no data of its network: what the engine writes itself, and
//! what the interface's controller gives it.
//!
//! The engine writes what a receive agreement owes its originator, an ADDBA Response or a DELBA,
//! the BlockAckReq that moves a recipient's window, and the ADDBA Request that its controller asks
//! for. Each is owed by a state of its own. As a frame is written its debt is over; what came to
//! nobody is owed again as its end says ([`Fate`]).
//!
//! The engine has a line ([`Line`]) of one frame at a time, so its own take one buffer, and a
//! controller a line for each frame that it may give at a time ([`GIVEN_FRAMES`]). A frame of
//! either says in its line how it goes and until when. They go by lists of
//! their interface's ([`TxList::Own`]) before the data of their access category: so what a peer
//! counts in one line goes in one order, whoever wrote it. EAPOL of a link with QoS is Data of its
//! TID, and goes behind that TID's.

use core::marker::PhantomData;

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, BackoffSource, ChainKey, Contention, Delivery, FrameRoom, Ieee80211Capabilities,
    InterfaceRole, Joins, LayingBlock, ManagementTxPlan, OnChannel, OpenGate, Ppdu, Protection,
    Publish, Published, RemainingLifetime, Seal, Sent, Settlement, Single, SingleAt, SingleEnd,
    SingleOutcome, SinglePpdu, TxContender, TxOutcome, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{AgreementAsk, OwedDelba, RxBlockAckReply};
use oer_protocols_ieee80211_core_upper_mac::protection::ProtectionPolicy;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    ADDBA_ACTION_BODY_LEN, BLOCK_ACK_REQUEST_LEN, encode_block_ack_request,
};
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId};
use oer_protocols_ieee80211_wire::frame::{
    DurationId, FrameControlFields, FrameProtection, ManagementSubtype, set_retry_bit,
};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::management::{MANAGEMENT_HEADER_LEN, ManagementHeader};
use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_power_save::{
    ApNullFrame, StaNullFrame, StaPowerManagement,
};

use crate::engine::{FrameGoes, LiesFor, Turns};
use crate::names::PeerOf;
use crate::numbers::{Drawn, KeyNumbers, KeySerial};
use crate::plane::{Contending, DataPlane, FCS_LEN, Linked, alone, alone_air};
use crate::queues::OwnList;
use crate::queues::TxList;
use crate::quiet::Ends;
use crate::record::{
    EngineTx, Frame, NextWindow, PacketNumberOf, Settling, Tried, Tries, What, moves_the_window,
    single_tried,
};

mod line;

pub(crate) use line::{
    BEACON_LINE, LINES, Lane, Line, Lying, Manner, Names, OwnId, PROBE_LINE, PeerAt,
};
pub use line::{Commanding, GIVEN_FRAMES, GivenLines};

/// The buffers that no loan takes from the engine for an interface of role `I`: what it writes itself
/// waits for no data's end, nor for what the other interface wrote. One is for what it owes its
/// peers, and one for each line that it writes beside its controller's.
pub(crate) const fn own_blocks<I: Commanding>() -> usize {
    I::Given::COUNT
        .saturating_sub(I::CONTROLLERS)
        .saturating_add(1)
}

/// What a frame that is no data of the network's is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnKind {
    /// The ADDBA Response to a request of the peer's, of this TID.
    Response(Tid),
    /// The end of the peer's agreement of this TID.
    Delba(Tid),
    /// The BlockAckReq of our agreement of this TID.
    Request(WmmUserPriority),
    /// The ADDBA Request that the controller asked for, of this TID.
    Ask(WmmUserPriority),
    /// A Null that says whether the station sleeps, as its controller asked.
    Null(StaPowerManagement),
    /// The DELBA by which our controller ends our agreement of this TID.
    Ends(WmmUserPriority),
    /// The SA Query Request that the access point's controller asked for.
    Query,
    /// The Null that answers a client's poll which finds nothing.
    Empty,
    /// The controller's own.
    Given,
}

/// A frame that is owed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Owed {
    /// What a receive agreement of the TID owes.
    Reply(Tid, RxBlockAckReply),
    /// A BlockAckReq to this head of the TID's window.
    Request(WmmUserPriority, SequenceNumber),
    /// The request for an agreement of the TID, whose first number this is.
    Ask(AgreementAsk, SequenceNumber),
    /// The end of our agreement.
    Ends(OwedDelba),
    /// The word that the station sleeps, or does not.
    Null(StaPowerManagement),
    /// The question to a client whether it holds its association (IEEE Std 802.11-2024, 11.13).
    Query(SaQueryTransaction),
    /// To a client that polled when nothing waited for it: a Null, which says so.
    Empty,
}

impl Owed {
    /// What it is, and the access category it contends in: a management frame the highest, and
    /// a BlockAckReq its TID's data's (IEEE Std 802.11-2024, 10.2.3.2).
    pub(crate) fn kind(&self) -> (OwnKind, WmmAccessCategory) {
        match self {
            Self::Reply(tid, RxBlockAckReply::Response(_)) => {
                (OwnKind::Response(*tid), WmmAccessCategory::Voice)
            }
            Self::Reply(tid, RxBlockAckReply::Delba(_)) => {
                (OwnKind::Delba(*tid), WmmAccessCategory::Voice)
            }
            Self::Request(tid, _) => (OwnKind::Request(*tid), tid.access_category()),
            Self::Ask(ask, _) => (OwnKind::Ask(ask.tid), WmmAccessCategory::Voice),
            Self::Ends(delba) => (OwnKind::Ends(delba.tid), WmmAccessCategory::Voice),
            Self::Null(power) => (OwnKind::Null(*power), WmmAccessCategory::Voice),
            Self::Query(_) => (OwnKind::Query, WmmAccessCategory::Voice),
            Self::Empty => (OwnKind::Empty, WmmAccessCategory::Voice),
        }
    }
}

/// What came of a frame of the engine's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fate {
    /// Its peer answered it.
    Answered,
    /// It went, and nobody answered; or whether it went is not known.
    Unanswered,
    /// It never went, and does not go any more.
    Unsent,
    /// It went, and nobody answered. It had attempts left as it left the port: its time was over,
    /// its key was gone, its link rests, or nobody needs it.
    CutShort,
}

impl Fate {
    /// Of a frame that nobody answered.
    pub(crate) const fn unheard(tries: Tries) -> Self {
        if tries.seen() {
            Self::Unanswered
        } else {
            Self::Unsent
        }
    }

    /// Of a frame that left the port as it waited there.
    pub(crate) const fn withdrawn(tries: Tries) -> Self {
        if tries.seen() {
            Self::CutShort
        } else {
            Self::Unsent
        }
    }
}

/// The end of a chain of an interface's own list: of one frame.
pub(crate) struct OwnEnd<'a, Caps, C, K, B, D> {
    role: VifRole,
    contender: TxContender,
    sent: Sent<K, B, D>,
    settling: Settling<'a, Caps>,
    /// How a record's frame goes, while it is not given up.
    manner: C,
    came: Came,
}

/// What becomes of a frame of a line.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum Came {
    /// Nothing: the port asked of none.
    #[default]
    Nothing,
    /// It is on the air.
    Went(OwnId),
    /// It lies in its list again and goes once more, after these attempts.
    Stays(OwnId, Tries),
    /// It left the port.
    Left(OwnId, Fate),
}

/// What a frame comes to at `now`, as `outcome` says of the single MPDU that it went as; its record
/// is given the attempt, which `tried` says. Without a `manner` it was given up, and does not go again.
pub(crate) fn came<A, D>(
    record: &mut Frame,
    id: OwnId,
    (outcome, tried): (&SingleOutcome<A, D>, Tried),
    manner: Option<Manner>,
    now: Instant,
) -> Came {
    let tries = record.tries().single(tried, 1);
    record.what = What::Own(id, tries);
    let unheard = Fate::unheard(tries);
    match outcome {
        outcome if outcome.is_delivered() => Came::Left(id, Fate::Answered),
        TxOutcome::Ended(_) | TxOutcome::Withdrawn
            if manner.is_some_and(|manner| !manner.over(tries.singles(), now)) =>
        {
            Came::Stays(id, tries)
        }
        TxOutcome::Ended(_) | TxOutcome::Indeterminate(_) | TxOutcome::Withdrawn => {
            Came::Left(id, unheard)
        }
    }
}

/// What the end `outcome` of a frame of `contender`'s says of its attempt. A beacon that lost its slot
/// to another queue of ours made none: it goes again at once, until its time is over. Its one
/// attempt is for the air, on which nobody answers it.
///
/// SOURCE: IEEE Std 802.11-2024, 10.23.2.12.1: a frame that requires an acknowledgment alone has the
/// retry count that an internal collision adds to; 11.1.3.2: from its target time on a beacon is the
/// next frame for transmission.
const fn own_tried<A, D>(contender: TxContender, outcome: &SingleOutcome<A, D>) -> Tried {
    match (contender, outcome) {
        (TxContender::Beacon, TxOutcome::Ended(SingleEnd::ContentionLimit)) => Tried::Not,
        (TxContender::Beacon | TxContender::Category(_), outcome) => single_tried(outcome),
    }
}

/// What the end of a chain of an interface's own came to.
#[derive(Clone, Copy, Debug)]
pub struct OwnEnded {
    pub(crate) role: VifRole,
    pub(crate) contender: TxContender,
    pub(crate) came: Came,
    /// Where its category's contention window moves (IEEE Std 802.11-2024, 10.23.2.2).
    pub(crate) window: NextWindow,
}

impl<'a, Caps, C, K, B, D> OwnEnd<'a, Caps, C, K, B, D> {
    pub(crate) const fn new(
        (role, contender): (VifRole, TxContender),
        sent: Sent<K, B, D>,
        settling: Settling<'a, Caps>,
        manner: C,
    ) -> Self {
        Self {
            role,
            contender,
            sent,
            settling,
            manner,
            came: Came::Nothing,
        }
    }

    pub(crate) fn ended(self) -> OwnEnded {
        let window = match self.came {
            _ if !moves_the_window(&self.sent) => NextWindow::Stays,
            Came::Left(_, Fate::Answered) => NextWindow::Least,
            Came::Left(_, Fate::Unanswered | Fate::Unsent | Fate::CutShort) => NextWindow::GivenUp,
            Came::Stays(..) | Came::Went(_) | Came::Nothing => NextWindow::Widened,
        };
        OwnEnded {
            role: self.role,
            contender: self.contender,
            came: self.came,
            window,
        }
    }
}

impl<Caps, C: Fn(&Frame) -> Option<Manner>, K, B, D> OwnEnd<'_, Caps, C, K, B, D> {
    fn settle(&mut self, record: &mut Frame) -> Came {
        // Nothing else lies in such a list, and each frame of it goes alone.
        let What::Own(id, _) = record.what else {
            return Came::Nothing;
        };
        match (&self.settling, &self.sent) {
            (Settling::Running { now, .. }, Sent::Single { outcome, .. }) => {
                let manner = (self.manner)(record);
                let tried = own_tried(self.contender, outcome);
                came(record, id, (outcome, tried), manner, *now)
            }
            (Settling::Resting, _) | (_, Sent::Aggregate { .. }) => {
                Came::Left(id, Fate::Unanswered)
            }
        }
    }
}

impl<Caps, C: Fn(&Frame) -> Option<Manner>, K, B, D> Settlement<Frame>
    for OwnEnd<'_, Caps, C, K, B, D>
{
    fn frame(&mut self, record: &mut Frame) -> Delivery {
        self.came = self.settle(record);
        match self.came {
            Came::Stays(..) => Delivery::Kept,
            Came::Left(..) | Came::Went(_) | Came::Nothing => Delivery::Leaves,
        }
    }

    fn left(&mut self, record: &mut Frame) {
        self.came = self.settle(record);
    }

    fn retry(&mut self, record: &Frame, mpdu: &mut [u8]) {
        // The Retry bit is of data and management frames: a control frame has none (IEEE Std
        // 802.11-2024, 9.2.4.1.6).
        let control =
            matches!(record.what, What::Own(id, _) if matches!(id.kind, OwnKind::Request(_)));
        if !control
            && record.reached_air()
            && let Some(field) = mpdu.first_chunk_mut::<2>()
        {
            set_retry_bit(field);
        }
    }
}

/// Why a frame of the engine's own was not written: its debt stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotWritten {
    /// Its link protects its management frames and has no key, or no packet number left.
    NoNumber,
    /// The port has no buffer.
    NoBuffer,
}

impl<X> Linked<X> {
    /// Write `owed` in a buffer of `port`, for the interface of role `I`, and lay it in its own
    /// list. A management frame takes the next number of the link's own space and, where the link
    /// protects them, a packet number of `key`, whose place is `place`: it is laid open and the
    /// hardware seals it, as data.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.3.3.13 (an Action frame) and 9.3.1.7 (a BlockAckReq).
    pub(crate) fn write_own<
        'id,
        I: InterfaceRole,
        P,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        (id, owed): (OwnId, &Owed),
        own: &mut SequenceCounter,
        now: Instant,
        (place, key): (ChainKey, Option<&mut KeyNumbers>),
    ) -> Result<(), NotWritten>
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        const {
            if BYTES < LONGEST {
                panic!("the longest frame that the engine writes fits a buffer");
            }
        }
        let ends = self.link.ends;
        let mut block = port.lend_block().map_err(|_| NotWritten::NoBuffer)?;
        let sealed = match owed {
            Owed::Reply(..) | Owed::Ask(..) | Owed::Ends(_) | Owed::Query(_) => {
                self.link.management
            }
            Owed::Request(..) | Owed::Null(_) | Owed::Empty => FrameProtection::Unprotected,
        };
        let drawn = match sealed {
            FrameProtection::Unprotected => None,
            FrameProtection::Protected => {
                let drawn = key.and_then(|key| key.draw(CcmpKeyId::PAIRWISE).ok());
                if drawn.is_none() {
                    port.block_unused(block);
                    return Err(NotWritten::NoNumber);
                }
                drawn
            }
        };
        let mut action = |body: &[u8], own: &mut SequenceCounter| {
            let sequence = own.take();
            let bssid = match I::ROLE {
                VifRole::Station => ends.receiver(),
                VifRole::AccessPoint => ends.transmitter(),
            };
            let head = ManagementHeader {
                frame_control: ACTION.with_protected(sealed == FrameProtection::Protected),
                // The hardware writes it.
                duration: DurationId::from_bytes([0, 0]),
                receiver: ends.receiver(),
                transmitter: ends.transmitter(),
                bssid,
                sequence_control: sequence.sequence_control(),
            }
            .to_bytes();
            let ccmp = drawn.map(|Drawn { ccmp, .. }| ccmp.encode());
            let ccmp = ccmp.as_ref().map_or(&[][..], |ccmp| ccmp.as_slice());
            (sequence, write(block.octets(), &[&head, ccmp, body]))
        };
        let (sequence, length) = match owed {
            Owed::Reply(_, reply) => action(reply.body(), own),
            Owed::Ask(ask, first) => action(&ask.body(*first), own),
            Owed::Ends(delba) => action(&delba.body(), own),
            Owed::Query(transaction) => action(
                &SaQuery::Request {
                    transaction: *transaction,
                }
                .encode(),
                own,
            ),
            Owed::Null(power) => {
                let sequence = own.take();
                let (null, length) = StaNullFrame {
                    station_address: ends.transmitter(),
                    bssid: ends.receiver(),
                    sequence_number: sequence,
                    power_management: *power,
                    qos: ends.peer_qos(),
                    queue: ends.queue(),
                }
                .to_bytes();
                (sequence, write(block.octets(), &[length.prefix(&null)]))
            }
            Owed::Empty => {
                let sequence = own.take();
                let (null, length) = ApNullFrame {
                    client: ends.receiver(),
                    bssid: ends.transmitter(),
                    sequence_number: sequence,
                    qos: ends.peer_qos(),
                }
                .to_bytes();
                (sequence, write(block.octets(), &[length.prefix(&null)]))
            }
            Owed::Request(tid, head) => {
                let request =
                    encode_block_ack_request(ends.receiver(), ends.transmitter(), tid.tid(), *head);
                (*head, write(block.octets(), &[&request]))
            }
        };
        let mic = if drawn.is_some() { CCMP_MIC_LEN } else { 0 };
        let psdu = length.get().saturating_add(mic).saturating_add(FCS_LEN);
        let laying = LayingBlock {
            seal: match drawn {
                Some(_) => Seal::Ccmp128,
                None => Seal::Open,
            },
            record: Frame {
                sequence,
                link: self.serial(),
                key: place,
                number: PacketNumberOf::drawn(drawn),
                psdu: PsduOctets::new(
                    Length::<{ u16::MAX as usize }>::clamped(psdu)
                        .to_u16()
                        .into(),
                ),
                admitted: now,
                what: What::Own(id, Tries::NONE),
            },
        };
        let (_, category) = owed.kind();
        let list = TxList::Own(I::ROLE, OwnList::Home(TxContender::Category(category)));
        let Ok(()) =
            port.lay_block::<I, core::convert::Infallible>(list, block, length, |_| Ok(laying));
        Ok(())
    }
}

/// The frame control of an Action frame.
const ACTION: FrameControlFields = match FrameControlFields::management(ManagementSubtype::Action) {
    Some(control) => control,
    None => panic!("an Action is a management frame"),
};

/// The octets of the longest frame that the engine writes: a protected ADDBA Request or Response, or
/// a BlockAckReq.
const LONGEST: usize = {
    // An SA Query Request and a DELBA are shorter than either.
    let body = if RxBlockAckReply::LONGEST > ADDBA_ACTION_BODY_LEN {
        RxBlockAckReply::LONGEST
    } else {
        ADDBA_ACTION_BODY_LEN
    };
    let reply = MANAGEMENT_HEADER_LEN + CCMP_HEADER_LEN + body;
    if reply > BLOCK_ACK_REQUEST_LEN {
        reply
    } else {
        BLOCK_ACK_REQUEST_LEN
    }
};

/// Write `parts`, [`LONGEST`] octets at most, one behind another from the first octet of `mpdu`,
/// which has room for as many: how many they are.
fn write<const BYTES: usize>(mpdu: &mut [u8], parts: &[&[u8]]) -> Length<BYTES> {
    let mut length = 0_usize;
    let octets = parts.iter().copied().flatten();
    for (place, octet) in mpdu.iter_mut().zip(octets) {
        *place = *octet;
        length = length.saturating_add(1);
    }
    Length::clamped(length)
}

/// `mpdu`, a protected management frame that waits, goes on under another key as `drawn` says.
pub(crate) fn renumber(record: &mut Frame, mpdu: &mut [u8], drawn: Drawn) {
    if let Some(place) = mpdu
        .get_mut(MANAGEMENT_HEADER_LEN..)
        .and_then(|rest| rest.first_chunk_mut::<CCMP_HEADER_LEN>())
    {
        *place = drawn.ccmp.encode();
        record.number = PacketNumberOf::Key(drawn.under);
    }
}

/// How a frame of a line goes in the call `'c`.
pub(crate) struct Going<'c, K> {
    pub(crate) id: OwnId,
    single: SingleAt<'c, K>,
    manner: Manner,
}

impl<'c, K: Ieee80211Capabilities> Going<'c, K> {
    /// The frame `id`, which goes as `manner` says, on the channel of `on`.
    pub(crate) fn new(on: &OnChannel<'c, K>, id: OwnId, manner: Manner) -> Self {
        let single = manner.plan.map(
            |plan| on.legacy(plan.rate()),
            |plan| on.legacy(plan.rate()).any(),
        );
        Self { id, single, manner }
    }

    /// Its next transmission after `attempts`; `None` when it is not to go any more at `now`.
    pub(crate) fn stage(&self, attempts: u8, now: Instant) -> Option<SingleAt<'c, K>> {
        (!self.manner.over(attempts, now)).then_some(self.single)
    }

    /// The time that a frame with a time of its own has left at `now`.
    fn left(&self, now: Instant) -> Duration {
        self.manner
            .until
            .map_or(Duration::ZERO, |until| until.saturating_duration_since(now))
    }

    /// The time it has left at `now`, in the category of `contention`.
    pub(crate) fn lifetime(
        &self,
        contention: Contending<'_, K>,
        now: Instant,
    ) -> RemainingLifetime {
        // One without a time has at each attempt what an MSDU of its category has.
        contention.left(match self.manner.until {
            Some(until) => until.saturating_duration_since(now),
            None => contention.edca.msdu_lifetime(contention.category),
        })
    }
}

/// How the head of an own list contends for the air.
#[derive(Clone, Copy)]
enum Contends<'p, K> {
    /// As its access category does.
    Draws(Contending<'p, K>),
    /// Before everybody: it is a beacon.
    AsABeacon,
}

/// The publication of an interface's own list, asked by the port of its head's record.
struct Publication<'p, 'r, 'c, K, D, Q, G> {
    policy: ProtectionPolicy,
    /// Whether the key whose packet number a frame has is installed.
    keyed: Q,
    /// How the frame of a record goes now, of the interface's lines.
    going: G,
    /// The head, once the port asked of it.
    head: Head,
    color: BssColor,
    now: Instant,
    /// By when what goes has to end.
    ends: Ends,
    /// How long it may wait for the air for that.
    waits: RemainingLifetime,
    contention: Contends<'p, K>,
    draws: &'r mut D,
    brand: PhantomData<fn(&'c ()) -> K>,
}

/// What a publication's head turned out to be.
#[derive(Clone, Copy)]
enum Head {
    /// The port asked of none.
    Unasked,
    /// It goes behind this.
    Goes(OwnId, Protection),
    /// It is not to go any more, and is withdrawn.
    Over,
    /// What may not begin now: it stays.
    Rests,
}

impl<
    'c,
    K: Ieee80211Capabilities,
    D: BackoffSource,
    Q: Fn(&Frame) -> bool,
    G: Fn(&Frame) -> Option<Going<'c, K>>,
> Publish<'c, Frame, K> for Publication<'_, '_, 'c, K, D, Q, G>
{
    fn first(
        &mut self,
        head: &Frame,
        _next: Option<&Frame>,
    ) -> Option<Ppdu<SinglePpdu<'c, K>, AggregatePpdu<'c, K>>> {
        self.head = Head::Over;
        // As data: under the key whose packet number it has, or not at all.
        let going = (self.going)(head).filter(|_| (self.keyed)(head))?;
        let stage = going.stage(head.tries().singles(), self.now)?;
        let (_, protection) = alone(self.policy, stage, head.psdu);
        self.head = Head::Rests;
        self.waits = self
            .ends
            .waits(self.now, || alone_air(stage, protection, head.psdu))?;
        self.head = Head::Goes(going.id, protection);
        Some(Ppdu::Single(stage.in_bss(self.color)))
    }

    fn joins(&mut self, _next: &Frame) -> Joins {
        Joins::No
    }

    fn protection(&mut self) -> Protection {
        match self.head {
            Head::Goes(_, protection) => protection,
            // The port asks it of a chain that goes.
            Head::Unasked | Head::Over | Head::Rests => Protection::None,
        }
    }

    fn key(&mut self, head: &Frame) -> ChainKey {
        head.key
    }

    fn contention(&mut self) -> Contention<K> {
        match self.contention {
            Contends::Draws(contending) => contending.start(self.draws),
            Contends::AsABeacon => Contention::BEACON,
        }
    }

    fn lifetime<'f>(
        &mut self,
        head: &'f Frame,
        _rest: impl Iterator<Item = &'f Frame>,
    ) -> RemainingLifetime {
        let left = match (self.going)(head) {
            Some(going) => match self.contention {
                Contends::Draws(contending) => going.lifetime(contending, self.now),
                Contends::AsABeacon => RemainingLifetime::covering(going.left(self.now)),
            },
            // The port asks it of a head that goes alone.
            None => RemainingLifetime::covering(Duration::ZERO),
        };
        left.min(self.waits)
    }
}

impl<K: Ieee80211Capabilities, X, I: InterfaceRole, const COUNT: usize>
    DataPlane<'_, K, X, I, COUNT>
{
    /// Publish the head of the interface's own list `own` behind the open gate, or withdraw
    /// it when it is not to go any more. `going` says how the frame of a record goes, one of the
    /// interface's lines that may go, and ends by `ends`; `installed` is the key that a peer has now.
    pub(crate) fn attempt_own<
        'id,
        'c,
        P,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        (own, ends): (OwnList, Ends),
        (going, installed): (
            impl Fn(&Frame) -> Option<Going<'c, K>>,
            impl Fn(PeerOf<I, COUNT>) -> Option<KeySerial>,
        ),
        starting: &mut Turns<'_, D>,
    ) -> Came
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        D: BackoffSource,
    {
        let list = TxList::Own(I::ROLE, own);
        let keyed = |record: &Frame| match record.number {
            PacketNumberOf::Nobody => true,
            PacketNumberOf::Key(key) => self
                .of_serial(record.link)
                .is_some_and(|(peer, _)| installed(peer) == Some(key)),
        };
        let mut publication = Publication {
            policy: self.policy(),
            keyed,
            going,
            head: Head::Unasked,
            color: self.bss().color,
            now: starting.now,
            ends,
            waits: RemainingLifetime::ANY,
            contention: match own.contender() {
                TxContender::Category(category) => Contends::Draws(self.contending(category)),
                TxContender::Beacon => Contends::AsABeacon,
            },
            draws: &mut *starting.draws,
            brand: PhantomData,
        };
        let published = port.publish(list, &mut publication);
        match (published, publication.head) {
            (Published::Sent, Head::Goes(id, _)) => Came::Went(id),
            (Published::Nothing, Head::Over) => port
                .withdraw(list)
                .map_or(Came::Nothing, |record| left(&record)),
            (Published::Sent | Published::Busy | Published::Nothing, _) => Came::Nothing,
        }
    }
}

/// The frame of `record` left the port as it waited there.
pub(crate) fn left(record: &Frame) -> Came {
    match record.what {
        What::Own(id, tries) => Came::Left(id, Fate::withdrawn(tries)),
        What::Msdu(_) => Came::Nothing,
    }
}

/// How a frame that the engine writes goes: by its link's `plan`, answered as its kind is, and for as
/// long as it is needed. One that a controller waits for has its order's plan and time.
pub(crate) fn manner(kind: OwnKind, plan: ManagementTxPlan) -> Manner {
    Manner {
        plan: match kind {
            OwnKind::Request(_) => Single::BlockAckReq(plan),
            OwnKind::Response(_)
            | OwnKind::Delba(_)
            | OwnKind::Ask(_)
            | OwnKind::Ends(_)
            | OwnKind::Null(_)
            | OwnKind::Query
            | OwnKind::Empty
            | OwnKind::Given => Single::Acked(plan),
        },
        until: None,
        goes: LiesFor::Order(FrameGoes::Home),
    }
}
