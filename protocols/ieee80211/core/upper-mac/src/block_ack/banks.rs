//! The receive Block Ack agreements of one interface: ADDBA negotiation,
//! reorder, BlockAckReq, inactivity, DELBA and the replies they owe.
//!
//! The store is the interface's, and an agreement names its peer and its
//! TID ([`RxLane`]): a station's one peer is its access point, an access
//! point's are its clients. Each bank is a place of the port's contract
//! ([`AgreementPlace`]): it holds the agreement's slot or the running
//! agreement, and beside it what the owner keeps of the agreement. The
//! owner decides every agreement edge and writes it at once in the step
//! that decides it, lent the port's link writes ([`LinkCommands`]): as the
//! vendor programs an agreement in the ADDBA Request's handler.
//!
//! Every agreement is granted the whole window; the frames all of them
//! retain are one pool. The pool's places are the caller's: where a frame
//! that is kept took the last one ([`RxDisposition::Retained`]), its caller
//! makes the agreement whose hole is the oldest ([`RxBlockAckStorage::hole_until`]) stop
//! waiting for it ([`RxBlockAckStorage::hole_gives_way`]): what its gap's
//! timeout would do later. A frame that its caller cannot keep at all ([`Stay::Never`]) is
//! never retained: behind a hole its window begins at it.
//!
//! The owner keeps the handles of the frames it retains, never their bytes,
//! and reads no frame: its caller says whose and which it is
//! ([`RxBlockAckStorage::receive`]).
//!
//! A reply has a place for each peer and TID, so none is queued and none is
//! refused for want of room ([`RxBlockAckStorage::replies`]).

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    ADDBA_ACTION_BODY_LEN, BlockAckAction, BlockAckWindow, BufferSize, DELBA_ACTION_BODY_LEN,
    DelbaInitiator, encode_delba,
};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::{sequence::SequenceNumber, status::ReasonCode};

use super::{
    AddbaResponse, AddbaStatus, AmsduInAmpdu, Arrival, Passage, Received, RxAddbaRequest,
    RxBlockAckNegotiation, RxBlockAckSession, RxReorderError, RxReorderMoved, RxReorderMpdu, Stay,
};
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AgreementData, AgreementDataMut, AgreementIs, AgreementNext, AgreementPlace, AgreementSlot,
    Ieee80211Capabilities, InterfaceRole, LinkCommands, Stopped, SupportedBlockAck, SupportedTid,
};

/// Whether a peer's receive agreements are admitted now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxAgreements {
    Admitted,
    Declined,
}

/// What the receive agreements decided, reported to the sink the caller lends
/// a call. The owner keeps no count of these.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxBlockAckEvent<const PEERS: usize> {
    /// One reorder decision of the agreement of `lane`. `released` counts
    /// MPDUs the reorder owner released, not application deliveries;
    /// `missing` counts skipped sequences, not dropped buffered MPDUs.
    Reordered {
        lane: RxLane<PEERS>,
        cause: ReorderCause,
        held: u8,
        released: u8,
        missing: u16,
    },
    /// An agreement became active: the logical owner, not a confirmed
    /// hardware register write.
    Started {
        lane: RxLane<PEERS>,
        window: BlockAckWindow,
    },
    /// An agreement ended.
    Stopped {
        lane: RxLane<PEERS>,
        reason: AgreementStop,
    },
    /// A frame of its peer showed the agreement's window wrong: it begins at
    /// `start` now ([`RxBlockAckSession::arrives`]).
    Restarted {
        lane: RxLane<PEERS>,
        start: SequenceNumber,
    },
    /// One ADDBA Request taken: its peer and TID, the Buffer Size it asked for as
    /// received and what became of it. A started agreement
    /// reports [`Self::Started`] first.
    Requested {
        lane: RxLane<PEERS>,
        requested: BufferSize,
        outcome: AddbaOutcome,
    },
}

/// What became of one ADDBA Request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddbaOutcome {
    /// A new agreement started with `window`; its success response is owed.
    Accepted { window: BlockAckWindow },
    /// The running agreement's own request again: its success response,
    /// with the agreement's `window`, is owed once more.
    Repeated { window: BlockAckWindow },
    /// A refusal response with this status is owed.
    Refused(AddbaStatus),
}

/// What a reorder decision answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReorderCause {
    Receive,
    /// The reorder gap timed out: buffered MPDUs are released and missing
    /// sequences skipped.
    Timeout,
    Bar,
    /// The window was wrong and began anew.
    Restart,
    Stop,
    /// A buffered duplicate.
    Duplicate,
    /// A frame behind the window.
    Behind,
    /// A frame took the last place of the pool: this agreement's hole was
    /// the oldest, and it stopped waiting.
    LastPlace,
    /// The key the agreement's frames came under is replaced: every hole was
    /// given up.
    KeyReplaced,
    /// Every cell of the owner's holds a frame: the received one goes back. One that
    /// passes the window at once needs no cell and never meets it.
    Full,
}

/// Why an agreement ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgreementStop {
    Peer,
    Replaced,
    Timeout,
    /// Its peer's link ended, or the key its frames came under is removed.
    LinkEnded,
}

/// The receive window a composition takes when it names none: 16 MPDUs.
/// The window (`WINDOW` of [`RxBlockAckStorage`]) is the most frames one
/// agreement retains and what each is granted at most;
/// it is the composition's choice, from 1 to the capabilities'
/// `rx_block_ack_max_window`, and at most the retained frames.
pub const RX_BLOCK_ACK_WINDOW: usize = 16;

/// The MPDUs of the largest window; none when no agreement runs.
const fn most_of(max_window: Option<BlockAckWindow>) -> usize {
    match max_window {
        Some(window) => window.get() as usize,
        None => 0,
    }
}

/// What is wrong with a receive window of `window` over `frames` retained
/// frames under a capability of `max_window`, if anything: the window is 1
/// to the capability, the retained frames hold a whole window, and a byte
/// numbers them ([`Cell::Released`]).
pub(crate) const fn window_refusal(
    window: usize,
    frames: usize,
    max_window: Option<BlockAckWindow>,
) -> Option<&'static str> {
    if window == 0 || window > most_of(max_window) {
        Some("the receive window is 1 to the capabilities' rx_block_ack_max_window")
    } else if frames < window {
        Some("the retained frames hold a whole window: WINDOW <= FRAMES")
    } else if frames > 1 << u8::BITS {
        Some("a byte numbers the released frames: FRAMES <= 256")
    } else {
        None
    }
}

/// The types an integration gives the receive agreements.
pub trait RxBlockAckTypes {
    /// A received MPDU's owner, a handle the reorder names: the agreements
    /// know nothing of it.
    type Frame;
    /// The capabilities that bound an agreement's TID and window.
    type Caps: Ieee80211Capabilities;
}

/// The agreement of one peer's frames of one TID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxLane<const PEERS: usize> {
    pub peer: Index<PEERS>,
    pub tid: Tid,
}

/// How a frame of `lane` arrives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxArrival<const PEERS: usize> {
    pub lane: RxLane<PEERS>,
    pub arrival: Arrival,
    /// Whether its caller can keep it behind a hole.
    pub stay: Stay,
}

/// How many agreements one peer may have at once: the composition's. The
/// banks are few, and one peer has sixteen TIDs to ask for them with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BankShare(u8);

impl BankShare {
    /// At most `banks`; none, and every request is declined.
    pub const fn new(banks: u8) -> Self {
        Self(banks)
    }
}

/// Who offers a Block Ack Action, as its link knows it.
#[derive(Clone, Copy, Debug)]
pub struct RxOffer<const PEERS: usize> {
    pub peer: Index<PEERS>,
    /// The address its frames come from.
    pub address: IndividualAddress,
    pub agreements: RxAgreements,
}

type Session<const WINDOW: usize, const FRAMES: usize> = RxBlockAckSession<WINDOW, FRAMES>;

/// What the owner keeps of a running agreement, in its bank's place.
struct Active<K, const PEERS: usize, const FRAMES: usize, const WINDOW: usize> {
    peer: Index<PEERS>,
    /// As it was negotiated: a window that was wrong is written anew of it.
    agreement: SupportedBlockAck<K>,
    session: Session<WINDOW, FRAMES>,
}

impl<K, const PEERS: usize, const FRAMES: usize, const WINDOW: usize>
    Active<K, PEERS, FRAMES, WINDOW>
{
    const fn lane(&self) -> RxLane<PEERS> {
        RxLane {
            peer: self.peer,
            tid: self.session.tid(),
        }
    }
}

/// The reply to one peer of one TID: the last one, since a newer request
/// is answered in place of the older, and one that asks anew needs no DELBA
/// of what ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owed {
    Nothing,
    /// It is to be written.
    Yet(Reply),
    /// It was written, and lies with its holder until it went.
    Written(Reply),
}

/// Why this end sends a DELBA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tears {
    /// It ended the agreement.
    GaveUp,
    /// It has none, and the peer uses one.
    Unknown,
}

impl Tears {
    const fn reason(self) -> ReasonCode {
        match self {
            Self::GaveUp => ReasonCode::TIMEOUT,
            Self::Unknown => ReasonCode::UNKNOWN_BLOCK_ACK,
        }
    }
}

/// What a peer is replied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply {
    /// The running agreement's own response, which its session has: nothing
    /// once it ended.
    Acceptance,
    Decline(AddbaResponse),
    /// A DELBA, and why.
    Delba(Tears),
}

/// A place of a retained frame.
///
/// Its tag is its own and nought for a free one, so that a table of them is a clear and no copy of
/// constant memory.
#[repr(u8)]
enum Cell<F> {
    Free,
    /// In its agreement's window.
    Retained(F),
    /// Released, the one of this turn: they leave in that order ([`Ready`]).
    Released(F, u8),
}

/// The released frames as a queue: whose turn is next, and how many there are. A turn is a byte that
/// wraps, of which more are there than frames.
#[derive(Clone, Copy)]
struct Ready {
    next: u8,
    count: u8,
}

impl Ready {
    const NONE: Self = Self { next: 0, count: 0 };

    /// The turn of one that is released now.
    const fn joins(&mut self) -> u8 {
        let turn = self.next.wrapping_add(self.count);
        self.count = self.count.saturating_add(1);
        turn
    }

    /// The turn that leaves now; `None` where none waits.
    const fn leaves(&mut self) -> Option<u8> {
        let Some(count) = self.count.checked_sub(1) else {
            return None;
        };
        let turn = self.next;
        *self = Self {
            next: turn.wrapping_add(1),
            count,
        };
        Some(turn)
    }
}

/// What takes the frames that the window releases: each goes behind what was released before it, in
/// the delivery order.
fn deliver<F, const FRAMES: usize>(
    cells: &mut [Cell<F>; FRAMES],
    ready: &mut Ready,
) -> impl FnMut(RxReorderMpdu<FRAMES>) {
    move |mpdu| {
        let cell = mpdu.slot.slot(cells);
        if let Some(frame) = cell.take() {
            *cell = Cell::Released(frame, ready.joins());
        }
    }
}

/// `kept` without the one that was taken out.
const fn one_less<const FRAMES: usize>(kept: Length<FRAMES>) -> Length<FRAMES> {
    Length::clamped(kept.get().saturating_sub(1))
}

/// What an operation did to the window of `lane`.
fn reordered<const PEERS: usize>(
    lane: RxLane<PEERS>,
    cause: ReorderCause,
    moved: &RxReorderMoved,
) -> RxBlockAckEvent<PEERS> {
    RxBlockAckEvent::Reordered {
        lane,
        cause,
        held: u8::from(moved.received == Received::Buffered),
        released: moved.released.to_u8(),
        missing: moved.missing,
    }
}

impl<F> Cell<F> {
    /// The frame, taken out.
    fn take(&mut self) -> Option<F> {
        match core::mem::replace(self, Self::Free) {
            Self::Free => None,
            Self::Retained(frame) | Self::Released(frame, _) => Some(frame),
        }
    }
}

/// One bank: the contract's place of an agreement's slot, the owner's data
/// of a running agreement beside it.
type Bank<'id, I, K, const PEERS: usize, const FRAMES: usize, const WINDOW: usize> =
    AgreementPlace<'id, I, (), Active<K, PEERS, FRAMES, WINDOW>>;

/// The running agreement's data of `bank`, if one runs.
fn active<'b, I, K, const PEERS: usize, const FRAMES: usize, const WINDOW: usize>(
    bank: &'b Occupied<'_, Bank<'_, I, K, PEERS, FRAMES, WINDOW>>,
) -> Option<&'b Active<K, PEERS, FRAMES, WINDOW>> {
    match bank.data() {
        AgreementData::Running(active) => Some(active),
        AgreementData::Slot(()) => None,
    }
}

/// The same, lent.
fn active_mut<'b, I, K, const PEERS: usize, const FRAMES: usize, const WINDOW: usize>(
    bank: &'b mut Occupied<'_, Bank<'_, I, K, PEERS, FRAMES, WINDOW>>,
) -> Option<&'b mut Active<K, PEERS, FRAMES, WINDOW>> {
    match bank.data_mut() {
        AgreementDataMut::Running(active) => Some(active),
        AgreementDataMut::Slot(()) => None,
    }
}

/// Placed backing selected by an image: `BANKS` agreement slots for the
/// agreements of `PEERS` peers, `FRAMES` retained frames and the receive
/// window `WINDOW`. Frame storage holds the frames' handles, never their
/// bytes.
///
/// Its tables lie in an [`RxBlockAckRoom`], which it holds for `'r`: let go, it drops the frames
/// that they retain.
pub struct RxBlockAckStorage<
    'r,
    'id,
    I,
    T: RxBlockAckTypes,
    const PEERS: usize,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> {
    gap_timeout: NonZeroDuration,
    share: BankShare,
    banks: [Occupied<'r, Bank<'id, I, T::Caps, PEERS, FRAMES, WINDOW>>; BANKS],
    tables: Occupied<'r, Tables<T::Frame, PEERS, FRAMES>>,
    /// The relations were checked: no storage is built without them.
    _fits: WindowFits,
}

/// The tables that are alike for every storage at its beginning.
struct Tables<F, const PEERS: usize, const FRAMES: usize> {
    frames: [Cell<F>; FRAMES],
    /// How many of them hold one: it is asked for each unit that comes and for each that leaves.
    kept: Length<FRAMES>,
    ready: Ready,
    /// A reply's place for each peer and TID.
    replies: [[Owed; TIDS]; PEERS],
}

impl<F, const PEERS: usize, const FRAMES: usize> Tables<F, PEERS, FRAMES> {
    const EMPTY: Self = Self {
        frames: [const { Cell::Free }; FRAMES],
        kept: Length::ZERO,
        ready: Ready::NONE,
        replies: [[Owed::Nothing; TIDS]; PEERS],
    };
}

/// The places of an [`RxBlockAckStorage`]'s tables.
pub struct RxBlockAckRoom<
    'id,
    I,
    T: RxBlockAckTypes,
    const PEERS: usize,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> {
    banks: [MaybeUninit<Bank<'id, I, T::Caps, PEERS, FRAMES, WINDOW>>; BANKS],
    tables: MaybeUninit<Tables<T::Frame, PEERS, FRAMES>>,
}

impl<
    I,
    T: RxBlockAckTypes,
    const PEERS: usize,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RxBlockAckRoom<'_, I, T, PEERS, BANKS, FRAMES, WINDOW>
{
    /// Nothing lies in it.
    pub const EMPTY: Self = Self {
        banks: [const { MaybeUninit::uninit() }; BANKS],
        tables: MaybeUninit::uninit(),
    };
}

/// The TIDs a frame can name.
const TIDS: usize = 1 << Tid::BITS;

/// The proof that a storage's relations hold, of no size: made only by
/// [`RxBlockAckStorage::GEOMETRY`], and held by every storage.
#[derive(Clone, Copy, Debug)]
pub struct WindowFits(());

/// Whether a step left its peer owed a reply it was not owed before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a reply told to nobody is not sent"]
pub enum RxReplyOwed {
    Owed,
    Nothing,
}

/// A reply's Action body: an ADDBA Response or a DELBA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxBlockAckReply {
    Response([u8; ADDBA_ACTION_BODY_LEN]),
    Delba([u8; DELBA_ACTION_BODY_LEN]),
}

impl RxBlockAckReply {
    /// The octets of the longest: a response's.
    pub const LONGEST: usize = ADDBA_ACTION_BODY_LEN;

    /// The body to send.
    pub const fn body(&self) -> &[u8] {
        match self {
            Self::Response(body) => body,
            Self::Delba(body) => body,
        }
    }
}

/// What becomes of one received MPDU.
pub enum RxDisposition<T: RxBlockAckTypes> {
    /// Deliver it now, in order.
    Deliver(T::Frame),
    /// The reorder retains it, and let nothing go for it.
    Retained,
    /// The reorder took it and let frames go, it among them or not
    /// ([`RxBlockAckStorage::pop_ready`]).
    Released,
    /// It came behind holes and may not stay ([`Stay::Never`]): the window waits for them no
    /// more, and it is released behind what was retained before it.
    PastHoles,
    /// Give its owner back without delivery.
    Recycle(T::Frame),
}

impl<
    'r,
    'id,
    I: InterfaceRole,
    T: RxBlockAckTypes,
    const PEERS: usize,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RxBlockAckStorage<'r, 'id, I, T, PEERS, BANKS, FRAMES, WINDOW>
{
    /// The storage's relations, checked where it is built
    /// ([`window_refusal`]).
    pub const GEOMETRY: WindowFits = {
        if let Some(refusal) = window_refusal(WINDOW, FRAMES, T::Caps::CAPS.rx_block_ack_max_window)
        {
            panic!("{}", refusal);
        }
        WindowFits(())
    };

    /// The banks of `slots`, each free, their tables made in `room`: a peer has at most
    /// `share` of them, and a hole is waited for `gap_timeout`.
    pub fn new(
        room: &'r mut RxBlockAckRoom<'id, I, T, PEERS, BANKS, FRAMES, WINDOW>,
        slots: [AgreementSlot<'id, I>; BANKS],
        gap_timeout: NonZeroDuration,
        share: BankShare,
    ) -> Self {
        let RxBlockAckRoom { banks, tables } = room;
        Self {
            gap_timeout,
            share,
            banks: AgreementSlot::onto(slots, banks.each_mut(), |place, slot| {
                Occupied::fill(place, AgreementPlace::new(slot, ()))
            }),
            tables: Occupied::fill(tables, Tables::EMPTY),
            _fits: Self::GEOMETRY,
        }
    }

    /// Whether every bank is free: no agreement runs.
    pub fn is_free(&self) -> bool {
        self.banks.iter().all(|bank| bank.is() == AgreementIs::Slot)
    }

    /// The reunion of [`Self::new`]: every slot back, each running
    /// agreement ended through `port` first, and the frames the agreements
    /// still retained. It cannot refuse. The engine holds its storage for
    /// the installation's life and rests it at the radio's stop
    /// ([`Self::rest`]).
    pub fn into_slots(
        self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
    ) -> ([AgreementSlot<'id, I>; BANKS], [Option<T::Frame>; FRAMES]) {
        let slots = self.banks.map(|bank| {
            // The frames a running agreement retained lie in `frames`,
            // given back whole below: its release is not needed.
            let (bank, _) = bank.vacate();
            let (slot, ()) = bank.into_slot(port, |active| {
                active.session.stop(|_| {});
            });
            slot
        });
        (
            slots,
            self.tables.vacate().0.frames.map(|mut cell| cell.take()),
        )
    }

    /// The radio stopped: every bank rests free, its running agreement
    /// ended with the radio's stop, and nothing is owed. The data's stop
    /// gave the retained frames back first ([`Self::held`]); it cannot
    /// refuse.
    pub fn rest(&mut self, stopped: &Stopped<'id>) {
        for bank in &mut self.banks {
            bank.rest(stopped, |active| {
                // Its retained frames lie in `frames`, given back by the
                // data's stop: their release is not needed.
                active.session.stop(|_| {});
            });
        }
        self.tables.replies = [[Owed::Nothing; TIDS]; PEERS];
    }

    /// The earliest inactivity or reorder-gap deadline of the running
    /// agreements: the one place it is read.
    pub fn deadline(&self) -> Option<Instant> {
        self.banks
            .iter()
            .filter_map(|bank| active(bank)?.session.deadline())
            .min()
    }

    /// The next frame released in sequence order.
    pub fn pop_ready(&mut self) -> Option<T::Frame> {
        let Tables {
            frames,
            ready,
            kept,
            ..
        } = &mut *self.tables;
        let turn = ready.leaves()?;
        let mut cells = frames.iter_mut();
        let frame = cells
            .find(|cell| matches!(cell, Cell::Released(_, of) if *of == turn))?
            .take()?;
        *kept = one_less(*kept);
        Some(frame)
    }

    /// The frames the agreements retain: in a reorder window or in delivery
    /// order.
    pub fn retained(&self) -> Length<FRAMES> {
        #[cfg(test)]
        {
            let cells = self.tables.frames.iter();
            let kept = cells.filter(|cell| !matches!(cell, Cell::Free)).count();
            assert_eq!(self.tables.kept.get(), kept);
        }
        self.tables.kept
    }

    /// The frames the agreements retain, taken out undelivered, in a reorder
    /// window or in delivery order: for the data's stop, whose agreements
    /// end with the radio's ([`Self::rest`]).
    pub fn held(&mut self) -> impl Iterator<Item = T::Frame> + '_ {
        let Tables {
            frames,
            ready,
            kept,
            ..
        } = &mut *self.tables;
        *ready = Ready::NONE;
        frames.iter_mut().filter_map(|cell| {
            let frame = cell.take()?;
            *kept = one_less(*kept);
            Some(frame)
        })
    }

    /// The bank of `lane`'s running agreement.
    fn bank(&self, lane: RxLane<PEERS>) -> Option<Index<BANKS>> {
        Index::every().find(|index: &Index<BANKS>| {
            active(index.entry(&self.banks)).is_some_and(|active| active.lane() == lane)
        })
    }

    /// Whether a running agreement orders the frames of `lane`.
    pub fn orders(&self, lane: RxLane<PEERS>) -> bool {
        self.bank(lane).is_some()
    }

    /// The peer of `lane` sent something of its TID at `now`, whatever becomes of it: the inactivity of
    /// its agreement restarts.
    pub fn heard(&mut self, now: Instant, lane: RxLane<PEERS>) {
        if let Some(active) = self
            .bank(lane)
            .and_then(|index| active_mut(index.slot(&mut self.banks)))
        {
            active.session.heard(now);
        }
    }

    /// The peer of `lane` uses an agreement that this end does not have: it sent a frame that asks for
    /// a BlockAck alone, or a BlockAckReq. It is owed a DELBA; one that is owed another reply of the
    /// TID learns of it by that.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.5.4 (a recipient without an active agreement).
    pub fn not_agreed(&mut self, lane: RxLane<PEERS>) -> RxReplyOwed {
        let place = self.reply(lane);
        match place {
            Owed::Nothing => {
                *place = Owed::Yet(Reply::Delba(Tears::Unknown));
                RxReplyOwed::Owed
            }
            Owed::Yet(_) | Owed::Written(_) => RxReplyOwed::Nothing,
        }
    }

    /// The link of `peer` ended, or the key its frames came under is
    /// removed: its agreements end, each through `port` at once, and it is
    /// owed nothing. What they retained is released ([`Self::pop_ready`]),
    /// for the caller to give back undelivered.
    pub fn end(
        &mut self,
        peer: Index<PEERS>,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        for index in Index::<BANKS>::every() {
            if active(index.entry(&self.banks)).is_some_and(|active| active.peer == peer) {
                self.stop(index, AgreementStop::LinkEnded, port, events);
            }
        }
        *peer.slot(&mut self.tables.replies) = [Owed::Nothing; TIDS];
    }

    /// The key the frames of `peer` came under is about to be replaced: its
    /// agreements stay and retain nothing. Their holes are given up, what
    /// waited behind them is released in order ([`Self::pop_ready`]), for the
    /// caller to deliver under that key's numbers, and their windows begin
    /// after it.
    ///
    /// No key ends an agreement: its DELBA, its inactivity and the
    /// association's end do (IEEE Std 802.11-2024, 10.25.4, 11.5.4).
    pub fn give_up_holes(
        &mut self,
        peer: Index<PEERS>,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        for index in Index::<BANKS>::every() {
            let Tables { frames, ready, .. } = &mut *self.tables;
            if let Some(active) = active_mut(index.slot(&mut self.banks))
                && active.peer == peer
                && let Some(moved) = active.session.give_up_holes(deliver(frames, ready))
            {
                let lane = active.lane();
                report(events, || {
                    reordered(lane, ReorderCause::KeyReplaced, &moved)
                });
            }
        }
    }

    /// Take one Block Ack Action of a receive agreement, `from` its peer:
    /// the agreement it adds or ends is written through `port` at once. The
    /// answer says whether a reply is owed ([`Self::replies`]): a request
    /// is always answered.
    #[inline(never)]
    pub fn offer(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        from: RxOffer<PEERS>,
        action: BlockAckAction,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) -> RxReplyOwed {
        let peer = from.peer;
        if let BlockAckAction::Delba {
            tid,
            initiator: DelbaInitiator::Originator,
            ..
        } = action
            && let Some(index) = self.bank(RxLane { peer, tid })
        {
            self.stop(index, AgreementStop::Peer, port, events);
        }
        let Some(asked) = RxAddbaRequest::from_action(action) else {
            return RxReplyOwed::Nothing;
        };
        let lane = RxLane {
            peer,
            tid: asked.tid(),
        };
        let (outcome, reply) = match self.request(port, now, lane, from, asked, events) {
            Ok(outcome) => (outcome, Reply::Acceptance),
            Err(declined) => (
                AddbaOutcome::Refused(declined.status),
                Reply::Decline(declined),
            ),
        };
        *self.reply(lane) = Owed::Yet(reply);
        report(events, || RxBlockAckEvent::Requested {
            lane,
            requested: asked.window(),
            outcome,
        });
        if let AddbaOutcome::Accepted { window } = outcome {
            report(events, || RxBlockAckEvent::Started { lane, window });
        }
        RxReplyOwed::Owed
    }

    /// Answer one ADDBA Request: start or repeat its agreement, a started
    /// one added through `port` at once. A running agreement of the lane
    /// asked anew with other parameters ends in the same step, once the new one is
    /// accepted: a refused request leaves it as it was.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 10.25.2 (a block ack agreement that is modified).
    ///
    /// # Errors
    ///
    /// The response that refuses it.
    fn request(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        lane: RxLane<PEERS>,
        from: RxOffer<PEERS>,
        asked: RxAddbaRequest,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) -> Result<AddbaOutcome, AddbaResponse> {
        let runs = self.bank(lane);
        if let Some(active) = runs.and_then(|index| active(index.entry(&self.banks)))
            && let Some(response) = active.session.repeated_request(asked)
        {
            return match response.status {
                AddbaStatus::Success => Ok(AddbaOutcome::Repeated {
                    window: active.session.window(),
                }),
                AddbaStatus::RequestDeclined | AddbaStatus::InvalidParameters => Err(response),
            };
        }
        if from.agreements == RxAgreements::Declined {
            return Err(asked.declined());
        }
        let others = |active: &Active<_, PEERS, FRAMES, WINDOW>| {
            active.peer == lane.peer && active.lane() != lane
        };
        let its = self
            .banks
            .iter()
            .filter(|bank| active(bank).is_some_and(others))
            .count();
        let free = self.banks.iter().any(|bank| bank.is() == AgreementIs::Slot);
        if its >= usize::from(self.share.0) || (runs.is_none() && !free) {
            return Err(asked.declined());
        }
        let Some(tid) = SupportedTid::<T::Caps>::new(lane.tid) else {
            return Err(asked.declined());
        };
        let negotiation = RxBlockAckNegotiation::<WINDOW>::request(
            asked,
            if T::Caps::CAPS.rx_amsdu_in_ampdu {
                AmsduInAmpdu::Delivered
            } else {
                AmsduInAmpdu::NotDelivered
            },
            now,
        )?;
        let window = negotiation.window();
        let agreement =
            SupportedBlockAck::new(from.address, tid, negotiation.starting_sequence(), window);
        // A lane has at most one running agreement: the one before ends here, its slot free.
        if let Some(index) = runs {
            self.stop(index, AgreementStop::Replaced, port, events);
        }
        // The first bank that is free takes it; a running one stays.
        let added = self.banks.iter_mut().find_map(|bank| {
            bank.write(
                port,
                |()| {
                    let active = Active {
                        peer: lane.peer,
                        agreement,
                        session: RxBlockAckSession::activate(negotiation),
                    };
                    Some((agreement, active))
                },
                |_| AgreementNext::Stays,
            )
        });
        if added.is_none() {
            return Err(asked.declined());
        }
        Ok(AddbaOutcome::Accepted {
            window: window.window(),
        })
    }

    /// The window of the running agreement of `index` was wrong and begins at
    /// `start`, in the hardware's scoreboard too, which acknowledges nothing
    /// behind its own (IEEE Std 802.11-2024, 10.25.6.3): the agreement ends
    /// and begins anew through `port` at once. What was retained is released.
    fn restart(
        &mut self,
        index: Index<BANKS>,
        start: SequenceNumber,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        let bank = index.slot(&mut self.banks);
        let mut begun = None;
        let Tables { frames, ready, .. } = &mut *self.tables;
        bank.write(
            port,
            |()| None,
            |active| {
                let moved = active.session.restart(start, deliver(frames, ready));
                begun = Some((active.lane(), moved));
                AgreementNext::BeginsAnew(active.agreement.starting_at(start))
            },
        );
        let Some((lane, moved)) = begun else {
            return;
        };
        report(events, || RxBlockAckEvent::Restarted { lane, start });
        report(events, || reordered(lane, ReorderCause::Restart, &moved));
    }

    /// End the running agreement of `index` through `port` at once: what it
    /// retained is released in order, and what its peer is owed follows from
    /// who ended it.
    fn stop(
        &mut self,
        index: Index<BANKS>,
        reason: AgreementStop,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        let bank = index.slot(&mut self.banks);
        let mut stopped = None;
        let Tables { frames, ready, .. } = &mut *self.tables;
        bank.write(
            port,
            |()| None,
            |active| {
                let moved = active.session.stop(deliver(frames, ready));
                stopped = Some((active.lane(), moved));
                AgreementNext::Ends(())
            },
        );
        let Some((lane, moved)) = stopped else {
            return;
        };
        if reason == AgreementStop::Timeout {
            // This end gave it up: its peer is told.
            *self.reply(lane) = Owed::Yet(Reply::Delba(Tears::GaveUp));
        }
        report(events, || RxBlockAckEvent::Stopped { lane, reason });
        report(events, || reordered(lane, ReorderCause::Stop, &moved));
    }

    /// The place of the reply owed to `lane`.
    fn reply(&mut self, lane: RxLane<PEERS>) -> &mut Owed {
        lane.tid
            .select_mut(lane.peer.slot(&mut self.tables.replies))
    }

    /// Whether `peer` is owed a reply ([`Self::replies`]).
    pub fn owes_reply(&self, peer: Index<PEERS>) -> bool {
        let replies = peer.entry(&self.tables.replies);
        replies.iter().any(|owed| matches!(owed, Owed::Yet(_)))
    }

    /// The replies `peer` is owed, by their TIDs, each with its lane, until
    /// [`Self::written`] says that it lies.
    pub fn replies(
        &self,
        peer: Index<PEERS>,
    ) -> impl Iterator<Item = (RxLane<PEERS>, RxBlockAckReply)> {
        let replies = peer.entry(&self.tables.replies);
        (0..=u8::MAX).map_while(Tid::new).filter_map(move |tid| {
            let lane = RxLane { peer, tid };
            let response = |response: AddbaResponse| RxBlockAckReply::Response(response.encode());
            let reply = match tid.select(replies) {
                Owed::Nothing | Owed::Written(_) => return None,
                Owed::Yet(Reply::Acceptance) => {
                    let bank = self.bank(lane)?.entry(&self.banks);
                    response(active(bank)?.session.response())
                }
                Owed::Yet(Reply::Decline(declined)) => response(*declined),
                Owed::Yet(Reply::Delba(why)) => RxBlockAckReply::Delba(encode_delba(
                    tid,
                    DelbaInitiator::Recipient,
                    why.reason(),
                )),
            };
            Some((lane, reply))
        })
    }

    /// The reply owed to `lane` was written.
    pub fn written(&mut self, lane: RxLane<PEERS>) {
        let place = self.reply(lane);
        if let Owed::Yet(reply) = *place {
            *place = Owed::Written(reply);
        }
    }

    /// Whether what was written for `lane` is its reply still: the peer did not ask anew, and an
    /// agreement that was accepted runs.
    pub fn lies(&self, lane: RxLane<PEERS>) -> bool {
        match lane.tid.select(lane.peer.entry(&self.tables.replies)) {
            Owed::Written(Reply::Acceptance) => self.bank(lane).is_some(),
            Owed::Written(Reply::Decline(_) | Reply::Delba(_)) => true,
            Owed::Nothing | Owed::Yet(_) => false,
        }
    }

    /// The reply that was written for `lane` went.
    pub fn sent(&mut self, lane: RxLane<PEERS>) {
        let place = self.reply(lane);
        if let Owed::Written(_) = *place {
            *place = Owed::Nothing;
        }
    }

    /// The reply that was written for `lane` did not go: it is owed again, unless the peer asked
    /// anew meanwhile.
    pub fn unsent(&mut self, lane: RxLane<PEERS>) {
        let place = self.reply(lane);
        if let Owed::Written(reply) = *place {
            *place = Owed::Yet(reply);
        }
    }

    /// Expire inactive agreements, each ended through `port` with a DELBA,
    /// and reorder gaps. Whether a peer is owed one.
    #[inline(never)]
    pub fn tick(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) -> RxReplyOwed {
        let mut owed = RxReplyOwed::Nothing;
        for index in Index::<BANKS>::every() {
            let Some(active) = active_mut(index.slot(&mut self.banks)) else {
                continue;
            };
            let lane = active.lane();
            if !active.session.expired(now) {
                let Tables { frames, ready, .. } = &mut *self.tables;
                let session = &mut active.session;
                if let Some(moved) =
                    session.expire_gap(now, self.gap_timeout, deliver(frames, ready))
                {
                    report(events, || reordered(lane, ReorderCause::Timeout, &moved));
                }
                continue;
            }
            self.stop(index, AgreementStop::Timeout, port, events);
            owed = RxReplyOwed::Owed;
        }
        owed
    }

    /// Take a whole MPDU, which its caller checked and which came as
    /// `arrival` says. An agreement whose window it shows wrong begins anew at it,
    /// through `port`.
    #[inline(never)]
    pub fn receive(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        RxArrival {
            lane,
            arrival,
            stay,
        }: RxArrival<PEERS>,
        frame: T::Frame,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) -> RxDisposition<T> {
        let Some(index) = self.bank(lane) else {
            return RxDisposition::Deliver(frame);
        };
        let start = active_mut(index.slot(&mut self.banks))
            .and_then(|active| active.session.arrives(arrival));
        if let Some(start) = start {
            self.restart(index, start, port, events);
        }
        let Some(session) =
            active_mut(index.slot(&mut self.banks)).map(|active| &mut active.session)
        else {
            return RxDisposition::Deliver(frame);
        };
        // The common in-order MPDU, with no frame released ahead of it,
        // goes out at once: it takes no cell and no place in delivery
        // order, so none is looked for. Any other MPDU, or a refusal, is
        // judged for admission.
        if self.tables.ready.count == 0
            && session.pass(now, arrival.sequence, self.gap_timeout) == Passage::AtOnce
        {
            report(events, || RxBlockAckEvent::Reordered {
                lane,
                cause: ReorderCause::Receive,
                held: 0,
                released: 1,
                missing: 0,
            });
            return RxDisposition::Deliver(frame);
        }
        let refused = |cause| RxBlockAckEvent::Reordered {
            lane,
            cause,
            held: 0,
            released: 0,
            missing: 0,
        };
        let Some(cell) = Index::<FRAMES>::every()
            .find(|cell| matches!(cell.entry(&self.tables.frames), Cell::Free))
        else {
            report(events, || refused(ReorderCause::Full));
            return RxDisposition::Recycle(frame);
        };
        let mpdu = RxReorderMpdu {
            sequence: arrival.sequence,
            slot: cell,
        };
        let admitted = match session.admit(now, mpdu, self.gap_timeout) {
            Ok(admitted) => admitted,
            Err(refusal) => {
                let cause = match refusal {
                    RxReorderError::DuplicateSequence(_) => ReorderCause::Duplicate,
                    RxReorderError::Behind(_) => ReorderCause::Behind,
                };
                report(events, || refused(cause));
                return RxDisposition::Recycle(frame);
            }
        };
        // Its cell first: the taking may release it.
        *cell.slot(&mut self.tables.frames) = Cell::Retained(frame);
        let kept = self.tables.kept.get();
        self.tables.kept = Length::clamped(kept.saturating_add(1));
        let Tables { frames, ready, .. } = &mut *self.tables;
        let moved = admitted.take(stay, deliver(frames, ready));
        report(events, || reordered(lane, ReorderCause::Receive, &moved));
        match (stay, moved.missing) {
            _ if moved.released == Length::ZERO => RxDisposition::Retained,
            (Stay::Never, 1..) => RxDisposition::PastHoles,
            (Stay::Never, 0) | (Stay::Allowed, _) => RxDisposition::Released,
        }
    }

    /// When the wait for the oldest hole of the agreements ends; `None` without one. Every
    /// hole waits for one time, so the oldest is the one whose wait ends first.
    pub fn hole_until(&self) -> Option<Instant> {
        self.banks
            .iter()
            .filter_map(|bank| active(bank)?.session.hole_until())
            .min()
    }

    /// The agreement whose hole is the oldest stops waiting: its window
    /// moves past the hole, and what it retained behind it is released
    /// ([`Self::pop_ready`]).
    pub fn hole_gives_way(
        &mut self,
        now: Instant,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        let oldest = self
            .banks
            .iter_mut()
            .filter_map(|bank| active_mut(bank))
            .filter_map(|active| Some((active.session.hole_until()?, active)))
            .min_by_key(|(until, _)| *until);
        if let Some((_, active)) = oldest {
            let lane = active.lane();
            let Tables { frames, ready, .. } = &mut *self.tables;
            let session = &mut active.session;
            let moved = session.give_up_hole(now, self.gap_timeout, deliver(frames, ready));
            report(events, || reordered(lane, ReorderCause::LastPlace, &moved));
        }
    }

    /// The peer of `lane` moved its window to `sequence` by a BlockAckReq:
    /// what lies before it is released.
    pub fn block_ack_request(
        &mut self,
        now: Instant,
        lane: RxLane<PEERS>,
        sequence: SequenceNumber,
        events: &mut impl EventSink<RxBlockAckEvent<PEERS>>,
    ) {
        let Tables { frames, ready, .. } = &mut *self.tables;
        if let Some(active) = self
            .banks
            .iter_mut()
            .filter_map(|bank| active_mut(bank))
            .find(|active| active.lane() == lane)
            && let Some(moved) = active.session.block_ack_request(
                now,
                sequence,
                self.gap_timeout,
                deliver(frames, ready),
            )
        {
            report(events, || reordered(lane, ReorderCause::Bar, &moved));
        }
    }
}

#[cfg(test)]
mod tests;
