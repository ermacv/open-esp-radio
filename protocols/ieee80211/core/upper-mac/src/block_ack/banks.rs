//! The receive Block Ack agreements of one association: ADDBA negotiation,
//! reorder, BlockAckReq, inactivity, DELBA and the replies they owe.
//!
//! Each bank is a place of the port's contract ([`AgreementPlace`]): it
//! holds the agreement's slot or the running agreement, and beside it what
//! the owner keeps of the agreement (its session and its owed reply). The
//! owner decides every agreement edge and writes it at once in the step
//! that decides it, lent the port's link writes ([`LinkCommands`]): as the
//! vendor programs an agreement in the ADDBA Request's handler. It keeps
//! the handles of the frames it retains; a caller that ends the agreements
//! takes them first ([`RxBlockAckView::held`]).
//! A received frame is read in place for the length of a call (its view and
//! its metadata by reference); the owner keeps its handle alone, never its
//! bytes. A frame it would retain is taken only while the caller has room
//! beyond the place it keeps for the frame that closes the hole
//! ([`RetainRoom`]).

use oer_portable_events::{EventSink, report};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::block_ack::frame::{BlockAckWindow, BufferSize};
use oer_protocols_ieee80211_wire::frame::DataSubtype;
use oer_protocols_ieee80211_wire::qos::Tid;

use super::{
    AddbaResponse, AddbaStatus, AmsduInAmpdu, BankRoom, Received, RxAddbaRequest,
    RxBlockAckNegotiation, RxBlockAckSession, RxReorderMpdu, RxReorderRelease,
};
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_contracts_port::{
    Aggregation, AgreementData, AgreementDataMut, AgreementIs, AgreementNow, AgreementPlace,
    AgreementSlot, Ieee80211Capabilities, InterfaceRole, LinkCommands, RxCryptoStatus, RxEvidence,
    RxHead, RxHeader, RxMetadata, Stopped, SupportedBlockAck,
};
use oer_protocols_ieee80211_wire::{
    address::Bssid,
    block_ack::frame::{
        ADDBA_ACTION_BODY_LEN, BlockAckAction, encode_delba, parse_compressed_block_ack_request,
    },
    sequence::SequenceNumber,
    status::ReasonCode,
};

/// Whether the station admits receive agreements now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxAgreements {
    Admitted,
    Declined,
}

/// What the receive agreements decided, reported to the sink the caller lends
/// a call. The owner keeps no count of these.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxBlockAckEvent {
    /// A received MPDU's aggregation evidence, for each admitted MPDU, never
    /// a physical aggregate or member count. `bytes` is the port's MPDU
    /// length, `None` when it does not fit.
    Contained {
        aggregation: RxEvidence<Aggregation>,
        bytes: Option<u32>,
    },
    /// One reorder decision of the agreement for `tid`. `released` counts
    /// MPDUs the reorder owner released, not application deliveries;
    /// `missing` counts skipped sequences, not dropped buffered MPDUs.
    Reordered {
        tid: Tid,
        cause: ReorderCause,
        held: u8,
        released: u8,
        missing: u16,
    },
    /// An agreement became active: the logical owner, not a confirmed
    /// hardware register write.
    Started { tid: Tid, window: BlockAckWindow },
    /// An agreement ended.
    Stopped { tid: Tid, reason: AgreementStop },
    /// One ADDBA Request taken: its TID, the Buffer Size it asked for as
    /// received and what became of it. A started agreement
    /// reports [`Self::Started`] first.
    Requested {
        tid: Tid,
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
    /// A refusal response with this status is queued.
    Refused(AddbaStatus),
    /// No reply place or bank remained ([`RxBlockAckCapacity`]): no
    /// response leaves, and the access point asks again.
    Unanswered,
}

/// What a reorder decision answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReorderCause {
    Receive,
    /// The reorder gap timed out: buffered MPDUs are released and missing
    /// sequences skipped.
    Timeout,
    Bar,
    Stop,
    /// Clear recycles its buffered owners.
    Clear,
    /// A buffered duplicate.
    Duplicate,
    /// Other rejected or stale input.
    Rejected,
    /// A frame that would be retained found no place: the caller's room
    /// for the hole's frame, or the owner's frames.
    Full,
}

/// Why an agreement ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgreementStop {
    Peer,
    Replaced,
    Timeout,
    InvalidGap,
    Clear,
}

/// The receive window a composition takes when it names none: 16 MPDUs.
/// The window (`WINDOW` of [`RxBlockAckStorage`]) is the most frames one
/// agreement retains and the most in-order releases waiting for delivery;
/// it is the composition's choice, from 1 to the capabilities'
/// `rx_block_ack_max_window`, and at most the retained frames.
pub const RX_BLOCK_ACK_WINDOW: usize = 16;
/// What is wrong with a receive window of `window` over `frames` retained
/// frames under a capability of `max_window`, if anything: the window is 1
/// to the capability, the retained frames hold a whole window, and the
/// in-order releases are counted in a byte.
pub(crate) const fn window_refusal(
    window: usize,
    frames: usize,
    max_window: u16,
) -> Option<&'static str> {
    if window == 0 || window > max_window as usize {
        Some("the receive window is 1 to the capabilities' rx_block_ack_max_window")
    } else if frames < window {
        Some("the retained frames hold a whole window: WINDOW <= FRAMES")
    } else if window > u8::MAX as usize {
        Some("the in-order releases are counted in a byte")
    } else {
        None
    }
}

/// Encoded replies waiting for a control transmit credit.
const PENDING: usize = 8;

/// The types an integration gives the receive agreements.
pub trait RxBlockAckTypes {
    /// A received MPDU's owner, a handle the reorder names: the agreements
    /// know nothing of it, and decide from its view ([`RxView`]).
    type Frame;
    /// The capabilities that bound an agreement's TID and window.
    type Caps: Ieee80211Capabilities;
}

/// A received MPDU read in place, beside its owner: its header, decoded
/// once, and its bytes. Nothing of it is kept.
#[derive(Clone, Copy, Debug)]
pub struct RxView<'a> {
    /// What it is, classified once.
    pub head: &'a RxHead,
    /// The MPDU, from its header to the end of its body.
    pub bytes: &'a [u8],
}

type Session<const WINDOW: usize> = RxBlockAckSession<WINDOW, WINDOW>;

/// Whether an agreement's success response is owed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply {
    Owed,
    Sent,
}

/// What the owner keeps of a running agreement, in its bank's place.
struct Active<const WINDOW: usize> {
    session: Session<WINDOW>,
    reply: Reply,
}

/// One bank: the contract's place of an agreement's slot, the owner's data
/// of a running agreement beside it.
type Bank<'id, I, const WINDOW: usize> = AgreementPlace<'id, I, (), Active<WINDOW>>;

/// The running agreement's data of `bank`, if one runs.
fn active<'b, I, const WINDOW: usize>(bank: &'b Bank<'_, I, WINDOW>) -> Option<&'b Active<WINDOW>> {
    match bank.data() {
        AgreementData::Running(active) => Some(active),
        AgreementData::Slot(()) => None,
    }
}

/// The same, lent.
fn active_mut<'b, I, const WINDOW: usize>(
    bank: &'b mut Bank<'_, I, WINDOW>,
) -> Option<&'b mut Active<WINDOW>> {
    match bank.data_mut() {
        AgreementDataMut::Running(active) => Some(active),
        AgreementDataMut::Slot(()) => None,
    }
}

/// Whether the caller has a place for one more retained frame: the reorder
/// retains a frame that does not close its window's hole only while a place
/// stays free for the one that does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetainRoom {
    /// A place is free beyond the one kept for the hole.
    Free,
    /// Only the hole's place is free: a frame that would be retained is
    /// given back.
    Full,
}

struct Header<E, const WINDOW: usize> {
    association: Option<(E, Bssid)>,
    pending: heapless::Deque<[u8; ADDBA_ACTION_BODY_LEN], PENDING>,
    ready: [u8; WINDOW],
    ready_len: u8,
    failed: bool,
    gap_timeout: Duration,
}

/// Placed backing selected by an image: `BANKS` agreement slots, `FRAMES`
/// retained frames of association identity `E` and the receive window
/// `WINDOW`. Frame storage holds the frames' handles, never their bytes.
pub struct RxBlockAckStorage<
    'id,
    I,
    T: RxBlockAckTypes,
    E,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> {
    header: Header<E, WINDOW>,
    banks: [Bank<'id, I, WINDOW>; BANKS],
    frames: [Option<T::Frame>; FRAMES],
    /// The relations were checked: no storage is built without them.
    _fits: WindowFits,
}

/// The proof that a storage's relations hold, of no size: made only by
/// [`RxBlockAckStorage::GEOMETRY`], and held by every storage.
#[derive(Clone, Copy, Debug)]
pub struct WindowFits(());

impl<
    'id,
    I: InterfaceRole,
    T: RxBlockAckTypes,
    E: Copy + Eq,
    const BANKS: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RxBlockAckStorage<'id, I, T, E, BANKS, FRAMES, WINDOW>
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

    /// The banks of `slots`, each free.
    pub fn new(slots: [AgreementSlot<'id, I>; BANKS], gap_timeout: Duration) -> Self {
        Self {
            header: Header {
                association: None,
                pending: heapless::Deque::new(),
                ready: [0; WINDOW],
                ready_len: 0,
                failed: false,
                gap_timeout,
            },
            banks: slots.map(|slot| AgreementPlace::new(slot, ())),
            frames: [const { None }; FRAMES],
            _fits: Self::GEOMETRY,
        }
    }

    pub fn view(&mut self) -> RxBlockAckView<'_, 'id, I, T, E, WINDOW> {
        RxBlockAckView {
            header: &mut self.header,
            banks: &mut self.banks,
            frames: &mut self.frames,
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
            let (slot, ()) = bank.into_slot(port, |active| {
                active.session.stop();
            });
            slot
        });
        (slots, self.frames)
    }

    /// The radio stopped: every bank rests free, its running agreement
    /// ended with the radio's stop, and the association is forgotten. The
    /// data's stop gave the retained frames back first
    /// ([`RxBlockAckView::held`]); it cannot refuse.
    pub fn rest(&mut self, stopped: &Stopped<'id>) {
        for bank in &mut self.banks {
            bank.rest(stopped, |active| {
                // Its retained frames lie in `frames`, given back by the
                // data's stop: their release is not needed.
                active.session.stop();
            });
        }
        self.header.association = None;
        self.header.pending.clear();
        self.header.ready_len = 0;
        self.header.failed = false;
    }

    /// The earliest inactivity or reorder-gap deadline of the running
    /// agreements: the one place it is read.
    pub fn deadline(&self) -> Option<Instant> {
        self.banks
            .iter()
            .filter_map(|bank| active(bank)?.session.deadline())
            .min()
    }
}

/// The loans a service carries, including through stop and restart.
pub struct RxBlockAckView<'a, 'id, I, T: RxBlockAckTypes, E, const WINDOW: usize> {
    header: &'a mut Header<E, WINDOW>,
    banks: &'a mut [Bank<'id, I, WINDOW>],
    frames: &'a mut [Option<T::Frame>],
}

/// Where the reply [`RxBlockAckView::next_reply`] returned waits: a TID's
/// bank, or the queue of refusals and DELBAs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplyPlace {
    Queued,
    Bank(usize),
}

/// One reply the association owes: an ADDBA Response or a DELBA body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxBlockAckReplyBody<E> {
    pub place: ReplyPlace,
    pub association: E,
    pub bssid: Bssid,
    pub body: [u8; ADDBA_ACTION_BODY_LEN],
}

/// What becomes of one received MPDU.
pub enum RxDisposition<T: RxBlockAckTypes> {
    /// Deliver it now, in order.
    Deliver(T::Frame),
    /// The reorder retains it.
    Retained,
    /// Give its owner back without delivery.
    Recycle(T::Frame),
}

/// No reply place or bank remains for an admitted request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxBlockAckCapacity;

/// Why [`RxBlockAckView::offer`] did not take an Action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxBlockAckRefused {
    /// No reply place or bank remains for an admitted request.
    Capacity(RxBlockAckCapacity),
}

impl<'id, I: InterfaceRole, T: RxBlockAckTypes, E: Copy + Eq, const WINDOW: usize>
    RxBlockAckView<'_, 'id, I, T, E, WINDOW>
{
    fn queue(&mut self, response: [u8; ADDBA_ACTION_BODY_LEN]) -> bool {
        self.header.pending.push_back(response).is_ok()
    }

    /// Whether a management Action can be handled now: its reply has a place.
    pub fn can_receive_management(&self) -> bool {
        !self.header.pending.is_full()
    }

    /// A release overflowed its delivery order: the service must stop.
    pub fn failed(&self) -> bool {
        self.header.failed
    }

    /// Report one reorder decision and queue what it released.
    fn released<const N: usize>(
        &mut self,
        release: RxReorderRelease<N>,
        tid: Tid,
        cause: ReorderCause,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) {
        report(events, || RxBlockAckEvent::Reordered {
            tid,
            cause,
            held: u8::from(release.received == Received::Buffered),
            released: u8::try_from(release.iter().count()).unwrap_or(u8::MAX),
            missing: release.missing,
        });
        self.release(release);
    }

    fn release<const N: usize>(&mut self, release: RxReorderRelease<N>) {
        for frame in release.iter() {
            if let Some(place) = self
                .header
                .ready
                .get_mut(usize::from(self.header.ready_len))
            {
                *place = frame.slot;
                self.header.ready_len = self.header.ready_len.saturating_add(1);
            } else {
                // Every released slot still owns its frame in `frames`.
                // A capacity violation poisons the service rather than
                // losing an owner or delivering outside sequence order.
                self.header.failed = true;
            }
        }
    }

    /// The next frame released in sequence order.
    pub fn pop_ready(&mut self) -> Option<T::Frame> {
        let (first, rest) = self.header.ready.split_first_mut()?;
        if self.header.ready_len == 0 {
            return None;
        }
        let slot = usize::from(*first);
        let mut previous = first;
        for next in rest {
            *previous = *next;
            previous = next;
        }
        self.header.ready_len = self.header.ready_len.saturating_sub(1);
        self.frames.get_mut(slot)?.take()
    }

    /// Whether a frame waits in delivery order ([`Self::pop_ready`]).
    pub fn has_ready(&self) -> bool {
        self.header.ready_len != 0
    }

    /// The frames the agreements retain: in a reorder window or in delivery
    /// order.
    pub fn retained(&self) -> usize {
        self.frames.iter().filter(|frame| frame.is_some()).count()
    }

    /// The frames the agreements retain, taken out, in a reorder window or
    /// in delivery order: a caller that ends the agreements
    /// ([`Self::clear`], or [`Self::offer`] for another association) takes
    /// them first, undelivered.
    pub fn held(&mut self) -> impl Iterator<Item = T::Frame> + '_ {
        self.header.ready_len = 0;
        self.frames.iter_mut().filter_map(Option::take)
    }

    /// End this role's agreements, each through `port` at once, and forget
    /// its association: the frames they retained stay until [`Self::held`]
    /// takes them, and none is delivered.
    pub fn clear(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) {
        for bank in self.banks.iter_mut() {
            let AgreementNow::Running(live) = bank.now() else {
                continue;
            };
            let mut stopped = None;
            live.end(port, |active| {
                stopped = Some((active.session.tid(), active.session.stop()));
            });
            if let Some((tid, freed)) = stopped {
                report(events, || RxBlockAckEvent::Stopped {
                    tid,
                    reason: AgreementStop::Clear,
                });
                report(events, || RxBlockAckEvent::Reordered {
                    tid,
                    cause: ReorderCause::Clear,
                    held: 0,
                    released: u8::try_from(freed.iter().count()).unwrap_or(u8::MAX),
                    missing: 0,
                });
            }
        }
        self.header.association = None;
        self.header.pending.clear();
        self.header.ready_len = 0;
        self.header.failed = false;
    }

    /// Whether a running agreement orders the frames of `tid`.
    pub fn orders(&self, tid: Tid) -> bool {
        self.banks
            .iter()
            .any(|bank| active(bank).is_some_and(|active| active.session.tid() == tid))
    }

    /// The association the agreements belong to.
    pub fn association(&self) -> Option<E> {
        self.header.association.map(|(association, _)| association)
    }

    /// Take one Block Ack Action the station validated for `association`
    /// with `bssid`; `agreements` is whether the station admits them. Each
    /// agreement it adds or ends is written through `port` at once. A new
    /// association first ends every agreement of the previous one
    /// ([`Self::clear`]): the caller took their frames ([`Self::held`]).
    #[inline(never)]
    #[expect(
        clippy::too_many_arguments,
        reason = "the port's link writes, the validated action's fields and the caller's event sink"
    )]
    pub fn offer(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        association: E,
        bssid: Bssid,
        action: BlockAckAction,
        agreements: RxAgreements,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> Result<(), RxBlockAckRefused> {
        if self.association() != Some(association) {
            self.clear(port, events);
            self.header.association = Some((association, bssid));
        }
        match action {
            BlockAckAction::Delba { .. } => {
                let found = self.banks.iter().position(|bank| {
                    active(bank).is_some_and(|active| active.session.peer_delba(action))
                });
                if let Some(index) = found {
                    self.stop(index, AgreementStop::Peer, port, events);
                }
                return Ok(());
            }
            BlockAckAction::AddbaResponse { .. } => return Ok(()),
            BlockAckAction::AddbaRequest { .. } => {}
        }
        let Some(parsed) = RxAddbaRequest::from_action(action) else {
            return Ok(());
        };
        let answered = self.request(port, now, bssid, parsed, agreements, events);
        report(events, || RxBlockAckEvent::Requested {
            tid: parsed.tid(),
            requested: parsed.window(),
            outcome: match answered {
                Ok(outcome) => outcome,
                Err(RxBlockAckCapacity) => AddbaOutcome::Unanswered,
            },
        });
        if let Ok(AddbaOutcome::Accepted { window }) = answered {
            report(events, || RxBlockAckEvent::Started {
                tid: parsed.tid(),
                window,
            });
        }
        answered.map(|_| ()).map_err(RxBlockAckRefused::Capacity)
    }

    /// Answer one ADDBA Request: start, repeat or refuse its agreement, a
    /// started one added through `port` at once. A running agreement of the
    /// TID asked anew with other parameters is ended first, in the same
    /// step.
    fn request(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        bssid: Bssid,
        parsed: RxAddbaRequest,
        agreements: RxAgreements,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> Result<AddbaOutcome, RxBlockAckCapacity> {
        if let Some((index, response, window)) =
            self.banks.iter().enumerate().find_map(|(index, bank)| {
                let active = active(bank)?;
                active
                    .session
                    .repeated_request(parsed)
                    .map(|response| (index, response, active.session.window()))
            })
        {
            if response.status == AddbaStatus::Success {
                if let Some(active) = self.banks.get_mut(index).and_then(active_mut) {
                    active.reply = Reply::Owed;
                }
                return Ok(AddbaOutcome::Repeated { window });
            }
            return self.queue_response(response);
        }
        // A TID has at most one running agreement: one asked anew with
        // other parameters ends here, its slot free for the new one.
        let tid = parsed.tid();
        if let Some(existing) = self
            .banks
            .iter()
            .position(|bank| active(bank).is_some_and(|active| active.session.tid() == tid))
        {
            self.stop(existing, AgreementStop::Replaced, port, events);
        }
        let available = self
            .banks
            .iter()
            .position(|bank| bank.is() == AgreementIs::Slot);
        let reserved: usize = self
            .banks
            .iter()
            .filter_map(active)
            .map(|active| usize::from(active.session.window().get()).saturating_sub(1))
            .sum();
        // At most the window, which is at most the capabilities' (`new`).
        let capacity = self.frames.len().saturating_sub(reserved).min(WINDOW);
        let capacity = u16::try_from(capacity).unwrap_or(u16::MAX);
        let negotiation = match RxBlockAckNegotiation::request(
            parsed,
            T::Caps::CAPS.rx_block_ack_max_tid,
            if T::Caps::CAPS.rx_amsdu_in_ampdu {
                AmsduInAmpdu::Delivered
            } else {
                AmsduInAmpdu::NotDelivered
            },
            capacity,
            match (available, agreements) {
                (Some(_), RxAgreements::Admitted) => BankRoom::Free,
                _ => BankRoom::Exhausted,
            },
            now,
        ) {
            Ok(negotiation) => negotiation,
            Err(response) => return self.queue_response(response),
        };
        let response = negotiation.response();
        let window = negotiation.window();
        let declined = AddbaResponse {
            status: AddbaStatus::RequestDeclined,
            ..response
        };
        let Some(agreement) = SupportedBlockAck::<T::Caps>::new(
            bssid.individual(),
            response.tid,
            negotiation.starting_sequence(),
            window,
        ) else {
            return self.queue_response(declined);
        };
        // A geometry the session refuses is declined before anything is
        // written.
        let Ok(session) = RxBlockAckSession::activate(negotiation) else {
            return self.queue_response(declined);
        };
        let Some(bank) = available.and_then(|index| self.banks.get_mut(index)) else {
            return Err(RxBlockAckCapacity);
        };
        let AgreementNow::Slot(free) = bank.now() else {
            // Found free above: this does not happen. Should it, nothing is
            // written and the peer asks again.
            return Err(RxBlockAckCapacity);
        };
        let window = session.window();
        free.add(port, &agreement, |()| Active {
            session,
            reply: Reply::Owed,
        });
        Ok(AddbaOutcome::Accepted { window })
    }

    fn queue_response(
        &mut self,
        response: AddbaResponse,
    ) -> Result<AddbaOutcome, RxBlockAckCapacity> {
        if self.queue(response.encode()) {
            Ok(AddbaOutcome::Refused(response.status))
        } else {
            Err(RxBlockAckCapacity)
        }
    }

    /// End the running agreement of `index` through `port` at once: what it
    /// retained is released in order.
    fn stop(
        &mut self,
        index: usize,
        reason: AgreementStop,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) {
        let Some(bank) = self.banks.get_mut(index) else {
            return;
        };
        let AgreementNow::Running(live) = bank.now() else {
            return;
        };
        let mut stopped = None;
        live.end(port, |active| {
            stopped = Some((active.session.tid(), active.session.stop()));
        });
        if let Some((tid, released)) = stopped {
            report(events, || RxBlockAckEvent::Stopped { tid, reason });
            self.released(released, tid, ReorderCause::Stop, events);
        }
    }

    /// The next reply the association owes, until [`Self::sent`] retires it.
    pub fn next_reply(&self) -> Option<RxBlockAckReplyBody<E>> {
        let (association, bssid) = self.header.association?;
        if let Some(body) = self.header.pending.front().copied() {
            return Some(RxBlockAckReplyBody {
                place: ReplyPlace::Queued,
                association,
                bssid,
                body,
            });
        }
        self.banks.iter().enumerate().find_map(|(index, bank)| {
            let active = active(bank).filter(|active| active.reply == Reply::Owed)?;
            let body = active.session.response().encode();
            Some(RxBlockAckReplyBody {
                place: ReplyPlace::Bank(index),
                association,
                bssid,
                body,
            })
        })
    }

    /// The reply at `place` left, or will never be owed again.
    pub fn sent(&mut self, place: ReplyPlace) {
        match place {
            ReplyPlace::Queued => {
                let _sent = self.header.pending.pop_front();
            }
            ReplyPlace::Bank(index) => {
                if let Some(active) = self.banks.get_mut(index).and_then(active_mut) {
                    active.reply = Reply::Sent;
                }
            }
        }
    }

    /// Expire inactive agreements, each ended through `port` with a DELBA,
    /// and reorder gaps.
    #[inline(never)]
    pub fn tick(
        &mut self,
        port: &mut impl LinkCommands<'id, Caps = T::Caps>,
        now: Instant,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) {
        for index in 0..self.banks.len() {
            let Some(active) = self.banks.get(index).and_then(active) else {
                continue;
            };
            if active.session.expired(now) {
                if !self.can_receive_management() {
                    continue;
                }
                let tid = active.session.tid();
                self.stop(index, AgreementStop::Timeout, port, events);
                let delba = encode_delba(
                    tid,
                    oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Recipient,
                    ReasonCode::TIMEOUT,
                );
                // The reply queue holds ADDBA-sized bodies; the DELBA fills
                // its prefix.
                let mut body = [0; ADDBA_ACTION_BODY_LEN];
                for (target, source) in body.iter_mut().zip(delba) {
                    *target = source;
                }
                let _queued = self.queue(body);
            } else if let Some(active) = self.banks.get_mut(index).and_then(active_mut) {
                match active.session.expire_gap(now, self.header.gap_timeout) {
                    Ok(Some(release)) => {
                        let tid = active.session.tid();
                        self.released(release, tid, ReorderCause::Timeout, events);
                    }
                    Ok(None) => {}
                    Err(_) => self.stop(index, AgreementStop::InvalidGap, port, events),
                }
            } else {
                // No active agreement at this index: no gap expires.
            }
        }
    }

    /// Take one received data MPDU or BlockAckReq for the station whose own
    /// address is `local` (`None` before it has a link); `room` says whether
    /// a frame that would be retained has a place. The metadata is read for
    /// the length of the call.
    #[inline(never)]
    #[expect(
        clippy::too_many_arguments,
        reason = "the frame's owner, view and metadata, the caller's room and event sink"
    )]
    pub fn receive<M: RxMetadata>(
        &mut self,
        now: Instant,
        local: Option<Eui48>,
        frame: T::Frame,
        view: RxView<'_>,
        meta: &M,
        room: RetainRoom,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> RxDisposition<T> {
        report(events, || {
            let common = meta.common();
            RxBlockAckEvent::Contained {
                aggregation: common.aggregation,
                bytes: u32::try_from(view.bytes.len()).ok(),
            }
        });
        match local {
            Some(local) => self.ingest(now, local, frame, view, meta, room, events),
            None => RxDisposition::Deliver(frame),
        }
    }

    /// The bank and the sequence a QoS Data MPDU of the association is
    /// reordered at, from its header: `None` for any other frame.
    fn reorder_key<M: RxMetadata>(
        &self,
        header: &RxHeader,
        local: Eui48,
        meta: &M,
    ) -> Option<(usize, SequenceNumber)> {
        let (_, bssid) = self.header.association?;
        let control = header.control;
        let fragment = header.sequence_control.fragment();
        // QoS Data subtypes 8 to 11 from the DS (IEEE Std 802.11-2020,
        // 9.2.4.1.3, Table 9-1).
        if !control.is_data()
            || control.ds() != 2
            || control.more_fragments()
            || fragment != 0
            || header.transmitter != bssid.get()
            || header.receiver != local
            || !matches!(
                control.data_subtype(),
                DataSubtype::QosData
                    | DataSubtype::QosDataCfAck
                    | DataSubtype::QosDataCfPoll
                    | DataSubtype::QosDataCfAckCfPoll
            )
            || (control.protected()
                && !matches!(
                    meta.common().crypto,
                    RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified)
                        | RxEvidence::ProtocolValidated(
                            RxCryptoStatus::DecryptedAndIntegrityVerified
                        )
                ))
        {
            return None;
        }
        let tid = header.qos?.tid();
        let index = self
            .banks
            .iter()
            .position(|bank| active(bank).is_some_and(|active| active.session.tid() == tid))?;
        Some((
            index,
            SequenceNumber::from_sequence_control(header.sequence_control),
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the frame's owner, view and metadata, the caller's room and event sink"
    )]
    fn ingest<M: RxMetadata>(
        &mut self,
        now: Instant,
        local: Eui48,
        frame: T::Frame,
        view: RxView<'_>,
        meta: &M,
        room: RetainRoom,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> RxDisposition<T> {
        if let Some((tid, sequence)) = self.bar(view.bytes, local) {
            if let Some(active) = self
                .banks
                .iter_mut()
                .find_map(|bank| active_mut(bank).filter(|active| active.session.tid() == tid))
                .map(|active| &mut active.session)
                && let Ok(Some(release)) =
                    active.block_ack_request(now, sequence, self.header.gap_timeout)
            {
                self.released(release, tid, ReorderCause::Bar, events);
            }
            return RxDisposition::Recycle(frame);
        }
        let key = match view.head {
            RxHead::Frame(header) => self.reorder_key(header, local, meta),
            RxHead::Control(_) => None,
        };
        let Some((bank_index, sequence)) = key else {
            return RxDisposition::Deliver(frame);
        };
        let Some(active) = self
            .banks
            .get_mut(bank_index)
            .and_then(active_mut)
            .map(|active| &mut active.session)
        else {
            return RxDisposition::Deliver(frame);
        };
        // A frame that would be retained needs a place beyond the one the
        // caller keeps for the frame that closes the hole, and a frame
        // place here; else it goes back.
        let free = self.frames.iter().position(Option::is_none);
        let retains = active.retains(sequence).unwrap_or(false);
        let (slot, slot_id) = match (
            free.and_then(|slot| Some((slot, u8::try_from(slot).ok()?))),
            room,
        ) {
            (Some(found), RetainRoom::Free) => found,
            (Some(found), RetainRoom::Full) if !retains => found,
            _ => {
                let tid = active.tid();
                report(events, || RxBlockAckEvent::Reordered {
                    tid,
                    cause: ReorderCause::Full,
                    held: 0,
                    released: 0,
                    missing: 0,
                });
                return RxDisposition::Recycle(frame);
            }
        };
        // The common in-order MPDU, with no frame released ahead of it,
        // goes out at once: it takes no slot and no place in delivery
        // order. Any other MPDU, or a refusal, takes the full ingest.
        if self.header.ready_len == 0
            && let Ok(true) = active.try_ingest_immediate(
                now,
                RxReorderMpdu {
                    sequence,
                    slot: slot_id,
                },
            )
        {
            let tid = active.tid();
            report(events, || RxBlockAckEvent::Reordered {
                tid,
                cause: ReorderCause::Receive,
                held: 0,
                released: 1,
                missing: 0,
            });
            return RxDisposition::Deliver(frame);
        }
        let release = active.ingest(
            now,
            RxReorderMpdu {
                sequence,
                slot: slot_id,
            },
            self.header.gap_timeout,
        );
        let tid = active.tid();
        match release {
            Ok(release) if !matches!(release.received, Received::Rejected(_)) => {
                if let Some(place) = self.frames.get_mut(slot) {
                    *place = Some(frame);
                }
                self.released(release, tid, ReorderCause::Receive, events);
                RxDisposition::Retained
            }
            other => {
                let cause = if matches!(
                    other,
                    Err(super::RxBlockAckError::Reorder(
                        super::RxReorderError::DuplicateSequence(_)
                    ))
                ) {
                    ReorderCause::Duplicate
                } else {
                    ReorderCause::Rejected
                };
                report(events, || RxBlockAckEvent::Reordered {
                    tid,
                    cause,
                    held: 0,
                    released: 0,
                    missing: 0,
                });
                RxDisposition::Recycle(frame)
            }
        }
    }

    fn bar(&self, bytes: &[u8], local: Eui48) -> Option<(Tid, SequenceNumber)> {
        let (_, bssid) = self.header.association?;
        let request = parse_compressed_block_ack_request(bytes)?;
        if request.receiver != local || request.transmitter != bssid.get() {
            return None;
        }
        Some((request.tid, request.starting_sequence))
    }
}

#[cfg(test)]
mod tests;
