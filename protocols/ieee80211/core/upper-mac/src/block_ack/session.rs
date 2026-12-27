//! One bounded TX Block Ack negotiation and operational session.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    ADDBA_ACTION_BODY_LEN, AmsduSupport, BlockAckAction, BlockAckTimeout, BlockAckWindow,
    BufferSize, encode_addba_request, parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::status::StatusCode;

/// The largest originator window: what one BlockAck's bitmap answers for.
pub const MAX_TX_BLOCK_ACK_WINDOW: u16 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckError {
    /// A window wider than [`MAX_TX_BLOCK_ACK_WINDOW`].
    InvalidWindow(BlockAckWindow),
    ZeroTimeout,
    DeadlineOverflow,
    MalformedResponse,
    UnexpectedResponse,
    DelayedPolicyUnsupported,
    /// An acceptance that names no window.
    NoWindow,
}

/// The values of a [`TxBlockAckPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckPolicyValues {
    /// The window that every request asks for.
    pub window: BlockAckWindow,
    /// How long a negotiation waits for the peer's ADDBA Response.
    pub negotiation_timeout: Duration,
    /// How many requests a negotiation makes, and how far apart.
    pub retry: TxBlockAckRetry,
    /// The TIDs whose agreements may carry A-MSDUs.
    pub amsdu_tids: &'static [WmmUserPriority],
}

/// How many attempts a queued negotiation gets and how long a failed one
/// waits before the next is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckRetry {
    pub attempts: NonZeroU8,
    pub interval: Duration,
}

/// What an originator asks its peer for and how, checked. Who negotiates by it holds a reference to it
/// and no copy of its values.
///
/// A constant of values that are no policy does not build:
///
/// ```compile_fail,E0080
/// use oer_portable_time_values::Duration;
/// use oer_protocols_ieee80211_core_upper_mac::block_ack::{
///     TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckRetry,
/// };
/// use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
/// const POLICY: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
///     window: BlockAckWindow::constant::<65>(),
///     negotiation_timeout: Duration::from_millis(100),
///     retry: TxBlockAckRetry {
///         attempts: core::num::NonZeroU8::MIN,
///         interval: Duration::from_secs(1),
///     },
///     amsdu_tids: &[],
/// }) {
///     Ok(policy) => policy,
///     Err(_) => panic!("the window is what one BlockAck answers for"),
/// };
/// let _ = POLICY;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckPolicy(TxBlockAckPolicyValues);

impl TxBlockAckPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// The window is wider than [`MAX_TX_BLOCK_ACK_WINDOW`], or a negotiation would wait for no time.
    pub const fn new(values: TxBlockAckPolicyValues) -> Result<Self, TxBlockAckError> {
        if values.window.get() > MAX_TX_BLOCK_ACK_WINDOW {
            return Err(TxBlockAckError::InvalidWindow(values.window));
        }
        if values.negotiation_timeout.is_zero() {
            return Err(TxBlockAckError::ZeroTimeout);
        }
        Ok(Self(values))
    }

    pub(super) const fn retry(&self) -> TxBlockAckRetry {
        self.0.retry
    }

    /// Whether the agreement of `tid` may carry A-MSDUs.
    fn amsdu(&self, tid: WmmUserPriority) -> AmsduSupport {
        if self.0.amsdu_tids.contains(&tid) {
            AmsduSupport::Supported
        } else {
            AmsduSupport::NotSupported
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckAlarm {
    pub generation: u32,
    /// When the outstanding negotiation times out.
    pub deadline: Instant,
}

/// What an alarm did ([`TxBlockAckSession::on_alarm`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckAlarmed {
    /// It cancelled the negotiation it was set for, which had no answer.
    Cancelled,
    /// That negotiation ended before: nothing changed.
    Stale,
}

/// An agreement asked of a peer, to send it the TID's data in aggregates (IEEE Std 802.11-2024,
/// 9.6.4.2). Its first Sequence Number is whose who numbers the data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgreementAsk {
    pub tid: WmmUserPriority,
    /// What the answer names the request by.
    pub dialog_token: DialogToken,
    /// The window asked for.
    pub window: BlockAckWindow,
    pub amsdu: AmsduSupport,
    /// After how long without a frame of it the agreement ends.
    pub timeout: BlockAckTimeout,
}

impl AgreementAsk {
    /// The body of the ADDBA Request whose data begins at `first`.
    pub fn body(&self, first: SequenceNumber) -> [u8; ADDBA_ACTION_BODY_LEN] {
        encode_addba_request(
            self.dialog_token,
            self.tid.tid(),
            self.window,
            self.timeout,
            self.amsdu,
            first,
        )
    }
}

/// A negotiation that began.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddbaRequest {
    /// What the peer is to be asked.
    pub ask: AgreementAsk,
    /// When its answer comes too late.
    pub alarm: TxBlockAckAlarm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OperationalTxBlockAck {
    pub tid: WmmUserPriority,
    pub window: BlockAckWindow,
    pub timeout: BlockAckTimeout,
    pub amsdu: AmsduSupport,
}

impl OperationalTxBlockAck {
    /// After how long without a BlockAck of it the agreement ends: the peer's Block Ack Timeout, when
    /// it named one, and no longer than `own`, the originator's policy.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.14 (Block Ack Timeout Value field: zero disables it) and
    /// 11.5.4 (each side of an agreement has its inactivity timer).
    pub fn idles(&self, own: Duration) -> Duration {
        match self.timeout.after() {
            Some(peers) => own.min(peers.span::<oer_portable_time_values::Monotonic>()),
            None => own,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckResponse {
    Operational(OperationalTxBlockAck),
    Rejected(StatusCode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TxBlockAckPhase {
    Idle,
    Awaiting(DialogToken),
    Operational(OperationalTxBlockAck),
}

/// One statically owned TX BlockAck agreement for one user priority's TID.
///
/// Timer expiry is an externally delivered edge; this type never reads time, sleeps, or retries.
/// What it asks for is the policy's, which each call that needs it is lent.
/// The window's head is whose who numbers the data.
pub struct TxBlockAckSession {
    tid: WmmUserPriority,
    generation: u32,
    next_dialog_token: DialogToken,
    phase: TxBlockAckPhase,
}

impl TxBlockAckSession {
    /// The agreement of `tid`, idle.
    pub const fn new(tid: WmmUserPriority) -> Self {
        Self {
            tid,
            generation: 0,
            next_dialog_token: DialogToken::new(1),
            phase: TxBlockAckPhase::Idle,
        }
    }

    pub(super) const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    pub fn begin(
        &mut self,
        policy: &TxBlockAckPolicy,
        now: Instant,
    ) -> Result<AddbaRequest, TxBlockAckError> {
        let dialog_token = self.next_dialog_token;
        self.next_dialog_token = dialog_token.next_nonzero();
        self.begin_with_dialog_token(policy, now, dialog_token)
    }

    /// Start negotiation with a token supplied by a shared multi-TID owner.
    ///
    /// A caller that has more than one live TID must obtain this value from
    /// its shared token-allocation policy. The session still exclusively owns
    /// its timeout generation and operational agreement.
    pub fn begin_with_dialog_token(
        &mut self,
        policy: &TxBlockAckPolicy,
        now: Instant,
        dialog_token: DialogToken,
    ) -> Result<AddbaRequest, TxBlockAckError> {
        let deadline = now
            .checked_add(policy.0.negotiation_timeout)
            .ok_or(TxBlockAckError::DeadlineOverflow)?;
        self.generation = next_generation(self.generation);
        self.phase = TxBlockAckPhase::Awaiting(dialog_token);
        Ok(AddbaRequest {
            ask: AgreementAsk {
                tid: self.tid,
                dialog_token,
                window: policy.0.window,
                amsdu: policy.amsdu(self.tid),
                timeout: BlockAckTimeout::NEVER,
            },
            alarm: TxBlockAckAlarm {
                generation: self.generation,
                deadline,
            },
        })
    }

    pub fn on_response(
        &mut self,
        policy: &TxBlockAckPolicy,
        body: &[u8],
    ) -> Result<TxBlockAckResponse, TxBlockAckError> {
        // The nine-byte ADDBA response is a fixed prefix, not the complete
        // action-body length. An HE peer may append an ADDBA Extension IE
        // (element 159). Linux `net/mac80211/agg-rx.c`::
        // `ieee80211_send_addba_resp` does exactly that after the fixed
        // response fields. A controlled AX211 HE20 hardware test reached
        // `parse_block_ack_action(AddbaResponse)` and then failed only an
        // exact-length check. We deliberately consume only the fixed
        // prefix here: the negotiated low ten-bit window remains bounded by
        // the policy's window; a future owner of extended (>1024) windows
        // must parse the IE separately.
        let action = parse_block_ack_action(body).ok_or(TxBlockAckError::MalformedResponse)?;
        self.on_response_action(policy, action)
    }

    /// Apply the fixed fields of an already parsed ADDBA response.
    pub fn on_response_action(
        &mut self,
        policy: &TxBlockAckPolicy,
        action: BlockAckAction,
    ) -> Result<TxBlockAckResponse, TxBlockAckError> {
        let BlockAckAction::AddbaResponse {
            dialog_token: response_dialog_token,
            status,
            parameters,
            timeout,
        } = action
        else {
            return Err(TxBlockAckError::MalformedResponse);
        };
        let TxBlockAckPhase::Awaiting(dialog_token) = self.phase else {
            return Err(TxBlockAckError::UnexpectedResponse);
        };
        if response_dialog_token != dialog_token {
            return Err(TxBlockAckError::UnexpectedResponse);
        }
        let (tid, immediate, amsdu, window) = (
            parameters.tid(),
            parameters.policy()
                == oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            parameters.amsdu_support(),
            parameters.buffer_size(),
        );

        if status != StatusCode::SUCCESS {
            self.phase = TxBlockAckPhase::Idle;
            self.generation = next_generation(self.generation);
            return Ok(TxBlockAckResponse::Rejected(status));
        }

        if !immediate {
            return Err(TxBlockAckError::DelayedPolicyUnsupported);
        }
        if tid != self.tid.tid() {
            return Err(TxBlockAckError::UnexpectedResponse);
        }
        // What the recipient has room for bounds ours, and a larger room changes nothing.
        // SOURCE: IEEE Std 802.11-2024, 10.25.2 (the originator's transmission window).
        let window = match window {
            BufferSize::Window(window) => window.at_most(policy.0.window),
            BufferSize::Unnamed => return Err(TxBlockAckError::NoWindow),
        };
        let agreement = OperationalTxBlockAck {
            tid: self.tid,
            window,
            timeout,
            amsdu: match policy.amsdu(self.tid) {
                AmsduSupport::Supported => amsdu,
                AmsduSupport::NotSupported => AmsduSupport::NotSupported,
            },
        };
        self.phase = TxBlockAckPhase::Operational(agreement);
        self.generation = next_generation(self.generation);
        Ok(TxBlockAckResponse::Operational(agreement))
    }

    /// Consume one exact async timer edge: it cancels the negotiation it was
    /// set for, while that is the one out.
    pub fn on_alarm(&mut self, alarm: TxBlockAckAlarm) -> TxBlockAckAlarmed {
        if alarm.generation != self.generation
            || !matches!(self.phase, TxBlockAckPhase::Awaiting(_))
        {
            return TxBlockAckAlarmed::Stale;
        }
        self.phase = TxBlockAckPhase::Idle;
        self.generation = next_generation(self.generation);
        TxBlockAckAlarmed::Cancelled
    }

    pub fn stop(&mut self) {
        self.phase = TxBlockAckPhase::Idle;
        self.generation = next_generation(self.generation);
    }

    /// Identity of the current phase. Every negotiation, response, alarm and
    /// stop advances it, so an unchanged generation of an operational session
    /// names exactly the agreement that was operational when it was read.
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn operational(&self) -> Option<OperationalTxBlockAck> {
        match self.phase {
            TxBlockAckPhase::Operational(agreement) => Some(agreement),
            _ => None,
        }
    }

    pub const fn is_awaiting(&self) -> bool {
        matches!(self.phase, TxBlockAckPhase::Awaiting(_))
    }

    /// Dialog Token currently owned by an outstanding negotiation.
    ///
    /// A multi-TID dispatcher can use this before calling [`Self::on_response`]
    /// so a response is delivered to exactly one session.
    pub const fn awaiting_dialog_token(&self) -> Option<DialogToken> {
        match self.phase {
            TxBlockAckPhase::Awaiting(dialog_token) => Some(dialog_token),
            _ => None,
        }
    }
}

const fn next_generation(current: u32) -> u32 {
    let next = current.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

#[cfg(test)]
mod tests;
