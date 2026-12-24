//! What the engine writes itself, in the name of an interface: what a receive agreement owes
//! its originator, an ADDBA Response or a DELBA, and the BlockAckReq that moves a recipient's
//! window.
//!
//! Each is owed by a state of its own: a reply by the receive agreements, a request by the
//! plane's window. As a frame is written its debt is over, and its record in the port says what
//! it was; what came to nobody is owed again as its end says ([`Fate`]). They go by lists of
//! their interface's ([`TxList::Own`]), one at a time, before the data of their access category:
//! so what a peer counts in one line goes in one order, and what the engine writes takes one
//! buffer.

use core::marker::PhantomData;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffSource, ChainKey, Contention, Delivery, FrameRoom, Ieee80211Capabilities, InterfaceRole,
    Joins, LayingBlock, OpenGate, Ppdu, Publish, Published, RemainingLifetime, Seal, Sent,
    Settlement, TxOutcome, TxResponse, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxBlockAckReply;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BLOCK_ACK_REQUEST_LEN, encode_block_ack_request,
};
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId};
use oer_protocols_ieee80211_wire::frame::{
    DurationId, FrameControlFields, FrameProtection, ManagementSubtype, set_retry_bit,
};
use oer_protocols_ieee80211_wire::management::{MANAGEMENT_HEADER_LEN, ManagementHeader};
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use crate::names::PeerOf;
use crate::numbers::{Drawn, KeyNumbers, KeySerial};
use crate::plane::{
    Contending, DataPlane, FCS_LEN, Linked, PlanRates, PpduKind, PpduPlan, Starting,
};
use crate::queues::{QueueId, TxList};
use crate::record::{
    AggregatePlan, Attempt, EngineTx, Frame, NextWindow, PacketNumberOf, SentPlans, Settling,
    SinglePlan, What, expired, single_reached,
};

/// The buffers that no loan takes from the engine: what it writes itself waits for no data's end.
pub(crate) const OWN_BLOCKS: usize = 1;

/// What a frame of the engine's own is, in its record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnKind {
    /// The ADDBA Response to a request of the peer's.
    Response,
    /// The end of the peer's agreement of this TID.
    Delba(Tid),
    /// The BlockAckReq of our agreement of this TID.
    Request(WmmUserPriority),
}

impl OwnKind {
    /// The access category it contends in: a management frame the highest, and a BlockAckReq its
    /// TID's data's (IEEE Std 802.11-2024, 10.2.3.2).
    pub(crate) fn category(self) -> WmmAccessCategory {
        match self {
            Self::Response | Self::Delba(_) => WmmAccessCategory::Voice,
            Self::Request(tid) => tid.access_category(),
        }
    }
}

/// A frame that is owed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Owed {
    /// What a receive agreement of the TID owes.
    Reply(Tid, RxBlockAckReply),
    /// A BlockAckReq to this head of the TID's window.
    Request(WmmUserPriority, SequenceNumber),
}

/// What came of a frame of the engine's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fate {
    /// Its peer answered it.
    Answered,
    /// It went, and nobody answered; or whether it went is not known.
    Unanswered,
    /// It had attempts left, and does not go any more: its time was over, or its key was gone.
    Unsent,
}

/// The end of a chain of the engine's own list: of one frame.
pub(crate) struct OwnEnd<'a, 'id, Caps, C, T, K, B, D> {
    role: VifRole,
    category: WmmAccessCategory,
    sent: SentPlans<'id, Caps, K, B, D>,
    settling: Settling<'a, Caps>,
    /// The plan of a record's peer, while its link holds.
    plan: C,
    /// The transmissions that a plan makes now.
    budget: T,
    came: Came,
}

/// What becomes of the frame of a chain of the engine's own.
#[derive(Clone, Copy, Debug)]
pub enum Came {
    /// It lies in its list again and goes once more; or the port asked of none.
    Stays,
    /// It left the port.
    Left(Frame, Fate),
}

/// What the end of a chain of the engine's own came to.
#[derive(Clone, Copy, Debug)]
pub struct OwnEnded {
    pub(crate) role: VifRole,
    pub(crate) category: WmmAccessCategory,
    pub(crate) came: Came,
}

impl OwnEnded {
    /// Where its category's contention window moves (IEEE Std 802.11-2020, 10.23.2.2).
    pub(crate) const fn window(&self) -> NextWindow {
        match self.came {
            Came::Left(..) => NextWindow::Least,
            Came::Stays => NextWindow::Widened,
        }
    }
}

impl<'a, 'id, Caps, C, T, K, B, D> OwnEnd<'a, 'id, Caps, C, T, K, B, D> {
    pub(crate) const fn new(
        (role, category): (VifRole, WmmAccessCategory),
        sent: SentPlans<'id, Caps, K, B, D>,
        settling: Settling<'a, Caps>,
        plan: C,
        budget: T,
    ) -> Self {
        Self {
            role,
            category,
            sent,
            settling,
            plan,
            budget,
            came: Came::Stays,
        }
    }

    pub(crate) fn ended(self) -> OwnEnded {
        OwnEnded {
            role: self.role,
            category: self.category,
            came: self.came,
        }
    }
}

impl<Caps, C, T, K, B, D, const PEERS: usize> OwnEnd<'_, '_, Caps, C, T, K, B, D>
where
    Caps: Ieee80211Capabilities,
    C: Fn(&Frame) -> Option<PpduPlan<PEERS>>,
    T: FnMut(PpduPlan<PEERS>) -> u16,
{
    /// What becomes of `record`; `None`: it goes again.
    fn fate(&mut self, record: &mut Frame) -> Option<Fate> {
        let Settling::Running { now, edca } = self.settling else {
            return Some(Fate::Unanswered);
        };
        // Of a link that ended: who hears of it asks for nothing any more.
        let Some(plan) = (self.plan)(record) else {
            return Some(Fate::Unanswered);
        };
        let Sent::Single { outcome, .. } = &self.sent else {
            return Some(Fate::Unanswered);
        };
        if single_reached(outcome) {
            record.what = record.what.attempted();
        }
        let unheard = if record.reached_air() {
            Fate::Unanswered
        } else {
            Fate::Unsent
        };
        match outcome {
            outcome if outcome.is_delivered() => Some(Fate::Answered),
            TxOutcome::Indeterminate(_) | TxOutcome::Withdrawn(_) | TxOutcome::Expired { .. } => {
                Some(unheard)
            }
            TxOutcome::Ended(_) => {
                let (_, attempts) = record.attempts();
                let over = u16::from(attempts) >= (self.budget)(plan)
                    || expired(
                        record,
                        record.admitted,
                        now,
                        edca.msdu_lifetime(self.category),
                    );
                over.then_some(unheard)
            }
        }
    }
}

impl<Caps, C, T, K, B, D, const PEERS: usize> Settlement<Frame>
    for OwnEnd<'_, '_, Caps, C, T, K, B, D>
where
    Caps: Ieee80211Capabilities,
    C: Fn(&Frame) -> Option<PpduPlan<PEERS>>,
    T: FnMut(PpduPlan<PEERS>) -> u16,
{
    fn frame(&mut self, record: &mut Frame) -> Delivery {
        match self.fate(record) {
            Some(fate) => {
                self.came = Came::Left(*record, fate);
                Delivery::Leaves
            }
            None => Delivery::Kept,
        }
    }

    fn lost(&mut self, record: &mut Frame) {
        let fate = self.fate(record).unwrap_or(Fate::Unanswered);
        self.came = Came::Left(*record, fate);
    }

    fn retry(&mut self, record: &Frame, mpdu: &mut [u8]) {
        // The Retry bit is of data and management frames: a control frame has none (IEEE Std
        // 802.11-2020, 9.2.4.1.6).
        let marked = match record.what {
            What::Own(OwnKind::Request(_), _) => false,
            What::Own(OwnKind::Response | OwnKind::Delba(_), _) | What::Msdu(_) => true,
        };
        if marked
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
    /// SOURCE: IEEE Std 802.11-2020, 9.3.3.13 (an Action frame) and 9.3.1.7 (a BlockAckReq).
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
        owed: &Owed,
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
        let header = self.link.header;
        let mut block = port.lend_block().map_err(|_| NotWritten::NoBuffer)?;
        let sealed = match owed {
            Owed::Reply(..) => self.link.management,
            Owed::Request(..) => FrameProtection::Unprotected,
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
        let (kind, sequence, length) = match owed {
            Owed::Reply(tid, reply) => {
                let sequence = self.numbers.station();
                let bssid = match I::ROLE {
                    VifRole::Station => header.receiver(),
                    VifRole::AccessPoint => header.transmitter(),
                };
                let head = ManagementHeader {
                    frame_control: ACTION.with_protected(sealed == FrameProtection::Protected),
                    // The hardware writes it.
                    duration: DurationId::from_bytes([0, 0]),
                    receiver: header.receiver(),
                    transmitter: header.transmitter(),
                    bssid,
                    sequence_control: sequence.sequence_control(),
                }
                .to_bytes();
                let ccmp = drawn.map(|Drawn { ccmp, .. }| ccmp.encode());
                let ccmp = ccmp.as_ref().map_or(&[][..], |ccmp| ccmp.as_slice());
                let kind = match reply {
                    RxBlockAckReply::Response(_) => OwnKind::Response,
                    RxBlockAckReply::Delba(_) => OwnKind::Delba(*tid),
                };
                let length = write(block.octets(), &[&head, ccmp, reply.body()]);
                (kind, sequence, length)
            }
            Owed::Request(tid, head) => {
                let request = encode_block_ack_request(
                    header.receiver(),
                    header.transmitter(),
                    tid.tid(),
                    *head,
                );
                let length = write(block.octets(), &[&request]);
                (OwnKind::Request(*tid), *head, length)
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
                what: What::Own(kind, 0),
            },
        };
        let list = TxList::Own(I::ROLE, kind.category());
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

/// The octets of the longest frame that the engine writes: a protected ADDBA Response, or a
/// BlockAckReq.
const LONGEST: usize = {
    let reply = MANAGEMENT_HEADER_LEN + CCMP_HEADER_LEN + RxBlockAckReply::LONGEST;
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

/// What a peer's link does now, for a frame that its interface wrote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PeerNow {
    /// It is held, its key is being written, or the client sleeps.
    Rests,
    /// Its data goes, under this key when one is installed.
    Goes(Option<KeySerial>),
}

/// What a publication's head turned out to be.
enum Head {
    Goes,
    /// It stays where it lies until its link's data goes.
    Rests,
    /// It is not to go any more, and is withdrawn.
    Over,
}

/// The publication of the engine's own list, asked by the port of its head's record.
struct Publication<'p, 'r, 'id, K, X, I, R, D, Q, const COUNT: usize, const PEERS: usize> {
    plane: &'p DataPlane<K, X, I, COUNT>,
    /// What a peer's link does now.
    peers: Q,
    rates: &'r mut R,
    now: Instant,
    head: Head,
    contention: Contending<'p, K>,
    draws: &'r mut D,
    brand: PhantomData<fn(&'id ()) -> K>,
}

impl<'id, K, X, I, R, D, Q, const COUNT: usize, const PEERS: usize>
    Publish<Frame, SinglePlan<'id, K>, AggregatePlan<'id, K>, K>
    for Publication<'_, '_, 'id, K, X, I, R, D, Q, COUNT, PEERS>
where
    K: Ieee80211Capabilities,
    I: InterfaceRole,
    R: PlanRates<'id, K, PEERS>,
    D: BackoffSource,
    Q: Fn(PeerOf<I, COUNT>) -> PeerNow,
{
    fn first(
        &mut self,
        head: &Frame,
        _next: Option<&Frame>,
    ) -> Option<Ppdu<SinglePlan<'id, K>, AggregatePlan<'id, K>>> {
        self.head = Head::Over;
        let (peer, linked) = self.plane.of_serial(head.link)?;
        // Of an agreement that ended nothing is asked.
        if let What::Own(OwnKind::Request(tid), _) = head.what
            && tid.select(&linked.link.windows).is_none()
        {
            return None;
        }
        // Its time runs while it rests: a client that does not wake holds the interface's list no
        // longer.
        let lifetime = self.contention.edca.msdu_lifetime(self.contention.category);
        if expired(head, head.admitted, self.now, lifetime) {
            return None;
        }
        let installed = match (self.peers)(peer) {
            PeerNow::Goes(installed) => installed,
            PeerNow::Rests => {
                self.head = Head::Rests;
                return None;
            }
        };
        // As data: under the key whose packet number it has, or not at all.
        if let PacketNumberOf::Key(key) = head.number
            && installed != Some(key)
        {
            return None;
        }
        let response = match head.what {
            What::Own(OwnKind::Request(_), _) => TxResponse::BlockAck,
            What::Own(OwnKind::Response | OwnKind::Delba(_), _) | What::Msdu(_) => TxResponse::Ack,
        };
        let (_, attempts) = head.attempts();
        let stage = self.rates.single(plan(peer)).stage_at(attempts, response)?;
        self.head = Head::Goes;
        Some(Ppdu::Single(stage.in_bss(self.plane.bss().color)))
    }

    fn joins(&mut self, _next: &Frame) -> Joins {
        Joins::No
    }

    fn key(&mut self, head: &Frame) -> ChainKey {
        head.key
    }

    fn contention(&mut self) -> Contention<K> {
        self.contention.start(self.draws)
    }

    fn lifetime<'f>(
        &mut self,
        head: &'f Frame,
        rest: impl Iterator<Item = &'f Frame>,
    ) -> RemainingLifetime {
        self.contention
            .lifetime(self.now, head.admitted, head, rest)
    }
}

/// The plan of a frame of the engine's own to `peer`.
pub(crate) fn plan<I: InterfaceRole, const COUNT: usize, const PEERS: usize>(
    peer: PeerOf<I, COUNT>,
) -> PpduPlan<PEERS> {
    PpduPlan {
        queue: QueueId::new(peer.peer(), OWN_PRIORITY),
        kind: PpduKind::Own,
    }
}

/// The user priority that a plan of the engine's own names: a management frame has none.
const OWN_PRIORITY: WmmUserPriority = WmmUserPriority::UP7;

/// What publishing the head of the engine's own list did: the attempt, and the frame that was
/// withdrawn.
pub(crate) enum Tried {
    Attempt(Attempt),
    Dropped(Frame, Fate),
}

impl<K: Ieee80211Capabilities, X, I: InterfaceRole, const COUNT: usize> DataPlane<K, X, I, COUNT> {
    /// Publish the head of the interface's own list of `category` behind the open gate, or withdraw it when it
    /// is not to go any more.
    pub(crate) fn attempt_own<
        'id,
        P,
        R,
        D,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &self,
        port: &mut P,
        _gate: &OpenGate<'_, 'id>,
        category: WmmAccessCategory,
        peers: impl Fn(PeerOf<I, COUNT>) -> PeerNow,
        starting: &mut Starting<'_, R, D>,
    ) -> Tried
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES, Caps = K>,
        R: PlanRates<'id, K, PEERS>,
        D: BackoffSource,
    {
        let list = TxList::Own(I::ROLE, category);
        let mut publication = Publication {
            plane: self,
            peers,
            rates: &mut *starting.rates,
            now: starting.now,
            head: Head::Goes,
            contention: self.contending(category),
            draws: &mut *starting.draws,
            brand: PhantomData,
        };
        match port.publish(list, &mut publication) {
            Published::Sent => return Tried::Attempt(Attempt::Went),
            Published::Busy => return Tried::Attempt(Attempt::Busy),
            Published::Lost(record) => return Tried::Dropped(record, Fate::Unsent),
            Published::Nothing => {}
        }
        match publication.head {
            Head::Goes | Head::Rests => Tried::Attempt(Attempt::Waits),
            // It had attempts left, whether or not one was made.
            Head::Over => match port.withdraw(list) {
                Some(record) => Tried::Dropped(record, Fate::Unsent),
                None => Tried::Attempt(Attempt::Waits),
            },
        }
    }
}
