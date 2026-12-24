//! Receive Block Ack negotiation, inactivity and reorder for one association.
//!
//! The integration supplies an existing bank token and retained-frame slots.
//! This module allocates no frame backing and never reads a clock.

use super::{
    AdmittedMpdu, Passage, RxReorderBuffer, RxReorderError, RxReorderMoved, RxReorderMpdu, Stay,
};
use crate::sequence::SequenceSpace;
use core::num::NonZeroU64;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::{
    block_ack::frame::{
        ADDBA_ACTION_BODY_LEN, BlockAckAction, BlockAckPolicy, BlockAckWindow, BufferSize,
        WindowWithin, encode_addba_response,
    },
    sequence::SequenceNumber,
    status::StatusCode,
    tsf::TimeUnits,
};

/// The window a request of no Buffer Size gets (IEEE Std 802.11-2020,
/// 9.4.1.13, leaves it to the recipient), and the widest this recipient
/// grants: 64, the most a full-state recipient's scoreboard has (10.25.6.3)
/// and a Compressed BlockAck's bitmap names (9.3.1.8.2); Linux mac80211
/// `agg-rx.c` `__ieee80211_start_rx_ba_session`.
const DEFAULT_WINDOW: BlockAckWindow = BlockAckWindow::constant::<64>();

/// IEEE 802.11 ADDBA response status, separate from a local parsing error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddbaStatus {
    Success,
    RequestDeclined,
    InvalidParameters,
}

impl AddbaStatus {
    /// The Status Code that says it.
    pub const fn code(self) -> StatusCode {
        match self {
            Self::Success => StatusCode::SUCCESS,
            Self::RequestDeclined => StatusCode::REQUEST_DECLINED,
            Self::InvalidParameters => StatusCode::INVALID_PARAMETERS,
        }
    }
}

/// The A-MSDU Supported subfield of a Block Ack Parameter Set (IEEE Std
/// 802.11-2020, 9.4.1.13): whether A-MSDUs may go under the agreement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Amsdu {
    Permitted,
    NotPermitted,
}

/// Whether the backend delivers an MPDU carrying an A-MSDU inside an
/// A-MPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmsduInAmpdu {
    Delivered,
    NotDelivered,
}

/// Fixed fields of one parsed ADDBA Request, without another action variant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxAddbaRequest {
    dialog_token: DialogToken,
    tid: Tid,
    policy: BlockAckPolicy,
    amsdu: Amsdu,
    window: BufferSize,
    timeout: TimeUnits,
    starting_sequence: SequenceNumber,
}

impl RxAddbaRequest {
    pub const fn from_action(action: BlockAckAction) -> Option<Self> {
        match action {
            BlockAckAction::AddbaRequest {
                dialog_token,
                parameters,
                timeout,
                starting_sequence,
            } => Some(Self {
                dialog_token,
                tid: parameters.tid(),
                policy: parameters.policy(),
                amsdu: if parameters.amsdu() {
                    Amsdu::Permitted
                } else {
                    Amsdu::NotPermitted
                },
                window: parameters.buffer_size(),
                timeout,
                starting_sequence,
            }),
            _ => None,
        }
    }

    /// The TID the request names.
    pub const fn tid(&self) -> Tid {
        self.tid
    }

    /// The Buffer Size the request asks for, as received.
    pub const fn window(&self) -> BufferSize {
        self.window
    }

    /// The response that declines it, its parameters as asked.
    pub const fn declined(&self) -> AddbaResponse {
        AddbaResponse {
            dialog_token: self.dialog_token,
            status: AddbaStatus::RequestDeclined,
            tid: self.tid,
            window: self.window,
            timeout: self.timeout,
            amsdu: false,
        }
    }
}

/// A response to one parsed request; refusal retains its dialog and TID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddbaResponse {
    pub dialog_token: DialogToken,
    pub status: AddbaStatus,
    pub tid: Tid,
    pub window: BufferSize,
    pub timeout: TimeUnits,
    pub amsdu: bool,
}

impl AddbaResponse {
    pub const fn encode(self) -> [u8; ADDBA_ACTION_BODY_LEN] {
        encode_addba_response(
            self.dialog_token,
            self.status.code(),
            self.tid,
            self.window,
            self.timeout,
            if self.amsdu {
                oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported
            } else {
                oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported
            },
        )
    }
}

/// Validated recipient parameters of an agreement of at most `WINDOW`
/// MPDUs.
#[derive(Clone, Copy)]
pub struct RxBlockAckNegotiation<const WINDOW: usize> {
    dialog_token: DialogToken,
    tid: Tid,
    window: WindowWithin<WINDOW>,
    timeout: TimeUnits,
    amsdu: bool,
    starting_sequence: SequenceNumber,
    requested_window: BufferSize,
    requested_amsdu: Amsdu,
    inactivity: Inactivity,
}

/// The agreement's inactivity deadline (Block Ack Timeout): off when the
/// agreement names no timeout, or at a nonzero microsecond instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Inactivity {
    Off,
    At(NonZeroU64),
}

/// The reorder gap's wait: idle while no hole is open, or until a nonzero
/// microsecond instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GapWait {
    Idle,
    Until(NonZeroU64),
}

impl<const WINDOW: usize> RxBlockAckNegotiation<WINDOW> {
    /// `amsdu_in_ampdu` is whether the backend delivers an MPDU carrying an
    /// A-MSDU inside an A-MPDU; the response grants A-MSDUs in the
    /// agreement only when the request asks and the backend delivers them.
    pub fn request(
        request: RxAddbaRequest,
        amsdu_in_ampdu: AmsduInAmpdu,
        now: Instant,
    ) -> Result<Self, AddbaResponse> {
        let RxAddbaRequest {
            dialog_token,
            tid,
            policy,
            amsdu,
            window,
            timeout,
            starting_sequence,
        } = request;
        if policy == BlockAckPolicy::Delayed {
            return Err(request.declined());
        }
        let inactivity = if timeout == TimeUnits::ZERO {
            Inactivity::Off
        } else {
            let Some(deadline) = now
                .checked_add(inactivity_duration(timeout))
                .and_then(|at| NonZeroU64::new(at.as_micros()))
            else {
                return Err(request.declined());
            };
            Inactivity::At(deadline)
        };
        // Buffer Size zero asks for the HT default of 64 positions.
        // IEEE 802.11 ADDBA Parameter Set; Linux mac80211 agg-rx.c
        // __ieee80211_start_rx_ba_session applies the same default before
        // bounding it by the receiver's actual storage capacity.
        let asked = match window {
            BufferSize::Unnamed => DEFAULT_WINDOW,
            BufferSize::Window(window) => window,
        };
        Ok(Self {
            dialog_token,
            tid,
            window: WindowWithin::of(asked.at_most(DEFAULT_WINDOW)),
            timeout,
            amsdu: amsdu == Amsdu::Permitted && amsdu_in_ampdu == AmsduInAmpdu::Delivered,
            starting_sequence,
            requested_window: window,
            requested_amsdu: amsdu,
            inactivity,
        })
    }

    /// The accepting response.
    pub const fn response(&self) -> AddbaResponse {
        AddbaResponse {
            dialog_token: self.dialog_token,
            status: AddbaStatus::Success,
            tid: self.tid,
            window: BufferSize::Window(self.window.window()),
            timeout: self.timeout,
            amsdu: self.amsdu,
        }
    }

    /// The window the agreement takes.
    pub const fn window(&self) -> WindowWithin<WINDOW> {
        self.window
    }

    pub const fn starting_sequence(&self) -> SequenceNumber {
        self.starting_sequence
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxBlockAckError {
    Reorder(RxReorderError),
    DeadlineOverflow,
    ZeroGapTimeout,
}

/// What tells whether a frame behind its agreement's window is an old one, or
/// the window is wrong.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Arrival {
    pub sequence: SequenceNumber,
    pub age: Age,
    pub carried: Carried,
}

/// What a frame's packet number says of its age.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Age {
    /// It is above every one taken of the frame's peer and TID: the frame was
    /// sent after all of them.
    Newest,
    /// It has none.
    Unknown,
}

/// How a frame came, as the vendor's rule of a wrong window asks
/// ([`RxBlockAckSession::arrives`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carried {
    /// Not in an A-MPDU.
    Alone,
    /// In an A-MPDU, or nothing says how.
    Aggregate,
    /// In an A-MPDU of an HE PPDU.
    HeAggregate,
}

/// Whether a frame in an A-MPDU came since the agreement began.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Begun {
    NoAggregateYet,
    Aggregates,
}

/// One receive agreement's software sequence space; the agreement itself
/// lies in its bank's place, beside it.
pub struct RxBlockAckSession<const WINDOW: usize, const SLOTS: usize> {
    reorder: RxReorderBuffer<WINDOW, SLOTS>,
    negotiation: RxBlockAckNegotiation<WINDOW>,
    begun: Begun,
    inactivity: Inactivity,
    gap: GapWait,
}

impl<const WINDOW: usize, const SLOTS: usize> RxBlockAckSession<WINDOW, SLOTS> {
    /// The session of `negotiation`, before its agreement is added.
    pub const fn activate(negotiation: RxBlockAckNegotiation<WINDOW>) -> Self {
        Self {
            reorder: RxReorderBuffer::new(negotiation.starting_sequence, negotiation.window),
            negotiation,
            begun: Begun::NoAggregateYet,
            inactivity: negotiation.inactivity,
            gap: GapWait::Idle,
        }
    }

    pub const fn tid(&self) -> Tid {
        self.negotiation.tid
    }

    pub const fn window(&self) -> BlockAckWindow {
        self.reorder.window()
    }

    pub const fn dialog_token(&self) -> DialogToken {
        self.negotiation.dialog_token
    }

    /// A frame arrives: where the window has to begin for it when the window
    /// is wrong; `None` when the frame is within it, ahead of it, or old.
    ///
    /// - **A frame whose packet number is above every one taken is not old**:
    ///   it was sent after all that was taken, so the window is wrong, moved
    ///   ahead by a request nobody can check (an ADDBA Request of a peer that
    ///   does not protect its management frames, a BlockAckReq of any). It
    ///   begins at the frame. A late frame of a hole given up has a lower
    ///   number than what was released past the hole, and is refused before
    ///   it comes here.
    /// - **A frame without a packet number** has the vendor's rule alone: until
    ///   the agreement's first frame in an A-MPDU came, that one included, the
    ///   window goes to a frame behind it.
    ///
    /// SOURCE(esp32s31): `libnet80211[ieee80211_ht.o]::ieee80211_ampdu_reorder`
    /// at esp32-wifi-lib revision `66c5b501748947811e5d6d33f4c70ab3e05944ff`.
    /// `ht_recv_action_ba_addba_request` sets the agreement's flag `0x40` as it
    /// begins (`+0x340`); the first frame in an A-MPDU clears it (`+0x1a0`). A
    /// frame behind the window that is that first one, or that came alone
    /// under the flag (`+0x2ec`), releases what is held (`+0x270`, `+0x2f8`)
    /// and moves the window: to itself when it came alone (`+0x300`) or in a
    /// format past HT and VHT (`+0x280`), else to the negotiated start, or so
    /// that the window ends at it when it is behind that too (`+0x28c` to
    /// `+0x2ae`). Any other is dropped.
    pub fn arrives(&mut self, arrival: Arrival) -> Option<SequenceNumber> {
        let Arrival {
            sequence,
            age,
            carried,
        } = arrival;
        let begun = self.begun;
        if carried != Carried::Alone {
            self.begun = Begun::Aggregates;
        }
        let behind =
            |start: SequenceNumber| start.forward_distance(sequence) >= SequenceNumber::HALF_SPACE;
        if !behind(self.reorder.next_sequence()) {
            return None;
        }
        match (age, begun, carried) {
            (Age::Newest, ..)
            | (Age::Unknown, Begun::NoAggregateYet, Carried::Alone | Carried::HeAggregate) => {
                Some(sequence)
            }
            (Age::Unknown, Begun::NoAggregateYet, Carried::Aggregate) => {
                let negotiated = self.negotiation.starting_sequence;
                Some(if behind(negotiated) {
                    // A window is at least one, so this does not wrap.
                    sequence.wrapping_sub(self.window().get().wrapping_sub(1))
                } else {
                    negotiated
                })
            }
            (Age::Unknown, Begun::Aggregates, _) => None,
        }
    }

    /// The window begins at `start`: every retained frame is released to `out`, in
    /// order.
    pub fn restart(
        &mut self,
        start: SequenceNumber,
        out: impl FnMut(RxReorderMpdu),
    ) -> RxReorderMoved {
        let released = self.reorder.stop(out);
        self.reorder = RxReorderBuffer::new(start, self.negotiation.window);
        self.gap = GapWait::Idle;
        released
    }

    /// A retried dialog may repeat its response without resetting reorder.
    /// Changed parameters under that same dialog are explicitly refused.
    pub fn repeated_request(&self, request: RxAddbaRequest) -> Option<AddbaResponse> {
        let negotiation = &self.negotiation;
        if request.tid != negotiation.tid || request.dialog_token != negotiation.dialog_token {
            return None;
        }
        let identical = request.policy == BlockAckPolicy::Immediate
            && request.amsdu == negotiation.requested_amsdu
            && request.window == negotiation.requested_window
            && request.timeout == negotiation.timeout
            && request.starting_sequence == negotiation.starting_sequence;
        Some(if identical {
            self.response()
        } else {
            request.declined()
        })
    }

    pub const fn response(&self) -> AddbaResponse {
        self.negotiation.response()
    }

    pub fn deadline(&self) -> Option<Instant> {
        // Both deadlines are nonzero microsecond instants; the sooner wins.
        match (self.inactivity, self.gap) {
            (Inactivity::At(inactivity), GapWait::Until(gap)) => {
                Some(Instant::from_micros(inactivity.min(gap).get()))
            }
            (Inactivity::At(deadline), GapWait::Idle)
            | (Inactivity::Off, GapWait::Until(deadline)) => {
                Some(Instant::from_micros(deadline.get()))
            }
            (Inactivity::Off, GapWait::Idle) => None,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        match self.inactivity {
            Inactivity::Off => false,
            Inactivity::At(deadline) => now.as_micros() >= deadline.get(),
        }
    }

    /// Since when the window waits for its hole, by the instant the wait
    /// ends: the earliest is the oldest hole's. `None` while none is open.
    pub fn hole(&self) -> Option<Instant> {
        match self.gap {
            GapWait::Idle => None,
            GapWait::Until(deadline) => Some(Instant::from_micros(deadline.get())),
        }
    }

    /// Let the common in-order MPDU of `sequence` pass ([`RxReorderBuffer::pass`]): it needs
    /// no slot. The agreement's inactivity restarts as for one that is
    /// admitted, and a hole behind it has its own time from now.
    pub fn pass(
        &mut self,
        now: Instant,
        sequence: SequenceNumber,
        gap_timeout: Duration,
    ) -> Result<Passage, RxBlockAckError> {
        let inactivity = self.next_inactivity(now)?;
        let next = gap_deadline(now, gap_timeout)?;
        let passage = self.reorder.pass(sequence);
        if passage == Passage::AtOnce {
            self.inactivity = inactivity;
            self.gap = GapWait::of_another_hole(self.reorder.occupied(), next);
        }
        Ok(passage)
    }

    /// Admit any other MPDU ([`RxReorderBuffer::admit`]). The window does not change
    /// until it is taken ([`AdmittedFrame::take`]). The agreement's inactivity
    /// restarts at once: the MPDU came, and one that the window does not take, a
    /// repeat or one behind it, is as much a sign of the peer (IEEE Std
    /// 802.11-2020, 11.5.4).
    pub fn admit(
        &mut self,
        now: Instant,
        frame: RxReorderMpdu,
        gap_timeout: Duration,
    ) -> Result<AdmittedFrame<'_, WINDOW, SLOTS>, RxBlockAckError> {
        let inactivity = self.next_inactivity(now)?;
        let next_gap = gap_deadline(now, gap_timeout)?;
        self.inactivity = inactivity;
        Ok(AdmittedFrame {
            mpdu: self
                .reorder
                .admit(frame)
                .map_err(RxBlockAckError::Reorder)?,
            hole: (&mut self.gap, next_gap),
        })
    }

    pub fn expire_gap(
        &mut self,
        now: Instant,
        gap_timeout: Duration,
        out: impl FnMut(RxReorderMpdu),
    ) -> Result<Option<RxReorderMoved>, RxBlockAckError> {
        match self.gap {
            GapWait::Idle => return Ok(None),
            GapWait::Until(deadline) if now.as_micros() < deadline.get() => return Ok(None),
            GapWait::Until(_) => {}
        }
        self.give_up_hole(now, gap_timeout, out).map(Some)
    }

    /// Stop waiting for the first hole, due or not: the window moves past
    /// it, and the run behind it is released.
    pub fn give_up_hole(
        &mut self,
        now: Instant,
        gap_timeout: Duration,
        out: impl FnMut(RxReorderMpdu),
    ) -> Result<RxReorderMoved, RxBlockAckError> {
        let next = gap_deadline(now, gap_timeout)?;
        let moved = self.reorder.expire_gap(out);
        self.gap.after(&moved, next);
        Ok(moved)
    }

    /// Stop waiting for every hole: what is retained is released in order, and
    /// the window begins after it. `None`: nothing is retained.
    pub fn give_up_holes(&mut self, out: impl FnMut(RxReorderMpdu)) -> Option<RxReorderMoved> {
        let moved = self.reorder.give_up_holes(out)?;
        self.gap = GapWait::Idle;
        Some(moved)
    }

    /// A forward BAR releases retained MPDUs through the requested start,
    /// then the contiguous run. Stale BARs leave the gap timer unchanged.
    pub fn block_ack_request(
        &mut self,
        now: Instant,
        starting_sequence: SequenceNumber,
        gap_timeout: Duration,
        out: impl FnMut(RxReorderMpdu),
    ) -> Result<Option<RxReorderMoved>, RxBlockAckError> {
        let inactivity = self.next_inactivity(now)?;
        let next = gap_deadline(now, gap_timeout)?;
        let moved = self.reorder.move_window_to(starting_sequence, out);
        self.inactivity = inactivity;
        if let Some(moved) = &moved {
            self.gap.after(moved, next);
        }
        Ok(moved)
    }

    /// Give every retained frame to `out` in order: the session holds none after
    /// it.
    pub fn stop(&mut self, out: impl FnMut(RxReorderMpdu)) -> RxReorderMoved {
        self.reorder.stop(out)
    }

    fn next_inactivity(&self, now: Instant) -> Result<Inactivity, RxBlockAckError> {
        let timeout = self.negotiation.timeout;
        if timeout == TimeUnits::ZERO {
            Ok(Inactivity::Off)
        } else {
            now.checked_add(inactivity_duration(timeout))
                .and_then(|at| NonZeroU64::new(at.as_micros()))
                .map(Inactivity::At)
                .ok_or(RxBlockAckError::DeadlineOverflow)
        }
    }
}

impl GapWait {
    /// The window did as `moved` says. One that went on waits for another hole, which has its
    /// whole time, until `next`. One that stayed waits for the hole it had, and later
    /// traffic postpones nothing.
    fn after(&mut self, moved: &RxReorderMoved, next: NonZeroU64) {
        let went_on = moved.released != Length::ZERO || moved.missing != 0;
        if went_on || moved.held == 0 || *self == Self::Idle {
            *self = Self::of_another_hole(moved.held, next);
        }
    }

    /// The wait at a window's new start, which holds `held` behind it: with none no hole is open.
    const fn of_another_hole(held: u32, next: NonZeroU64) -> Self {
        match held {
            0 => Self::Idle,
            _ => Self::Until(next),
        }
    }
}

/// An MPDU that the agreement takes, with what its taking writes. Dropped, it
/// left the window as it was.
#[must_use = "an admitted MPDU is taken, or its frame is still its caller's"]
pub struct AdmittedFrame<'s, const WINDOW: usize, const SLOTS: usize> {
    mpdu: AdmittedMpdu<'s, WINDOW, SLOTS>,
    /// The hole's place and until when one that opens now waits.
    hole: (&'s mut GapWait, NonZeroU64),
}

impl<const WINDOW: usize, const SLOTS: usize> AdmittedFrame<'_, WINDOW, SLOTS> {
    /// Take it ([`AdmittedMpdu::take`]).
    pub fn take(self, stay: Stay, out: impl FnMut(RxReorderMpdu)) -> RxReorderMoved {
        let Self { mpdu, hole } = self;
        let moved = mpdu.take(stay, out);
        hole.0.after(&moved, hole.1);
        moved
    }
}

// Both relative intervals are nonzero, so a successful absolute deadline
// cannot be epoch zero. The nonzero representation preserves that proof and
// avoids a second machine word for each optional timer on RV32.
fn gap_deadline(now: Instant, timeout: Duration) -> Result<NonZeroU64, RxBlockAckError> {
    if timeout.is_zero() {
        return Err(RxBlockAckError::ZeroGapTimeout);
    }
    now.checked_add(timeout)
        .and_then(|at| NonZeroU64::new(at.as_micros()))
        .ok_or(RxBlockAckError::DeadlineOverflow)
}

/// The inactivity timeout on the station's own clock: the recipient counts
/// it on the image's monotonic time (IEEE Std 802.11-2020 10.25.6.4).
fn inactivity_duration(timeout: TimeUnits) -> Duration {
    timeout.span::<oer_portable_time_values::Monotonic>()
}

#[cfg(test)]
mod tests;
