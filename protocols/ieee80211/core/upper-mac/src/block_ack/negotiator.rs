//! The transmit Block Ack agreements of one peer: which of its eight TIDs have one, and the
//! negotiation of the next.
//!
//! A [`Negotiator`] is one for a station's access point and for each client of an access point. It
//! reads no time and sends nothing: its owner tells it what came, and asks what is owed. The data
//! engine says which TIDs want an agreement and which are idle ([`Negotiator::watch`]), writes the
//! ADDBA Request, which has the number that the agreement begins with, and holds the window.
//!
//! **One negotiation at a time.** A TID that wants an agreement meanwhile says so again behind it: the
//! engine keeps that its data came. So a peer needs one Dialog Token, one deadline and one count of
//! attempts, and eight small states.
//!
//! **Every end is told.** The engine lets a TID rest for its request, so it hears of each end of a
//! negotiation, whatever it came to, and of each end of an agreement ([`Negotiator::tells`]).

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    ADDBA_ACTION_BODY_LEN, AddbaParameters, AmsduSupport, BlockAckAction, BlockAckPolicy,
    BlockAckTimeout, BlockAckWindow, BufferSize, DELBA_ACTION_BODY_LEN, DelbaInitiator,
    encode_addba_request, encode_delba,
};
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

/// The largest originator window: what one BlockAck's bitmap answers for.
pub const MAX_TX_BLOCK_ACK_WINDOW: u16 = 64;

/// How many requests a negotiation makes at most, and how long after one that failed the next is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckRetry {
    pub attempts: NonZeroU8,
    pub interval: Duration,
}

/// After how long without a BlockAck an agreement ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Idleness {
    Never,
    After(TimeUnits),
}

/// The values of a [`TxBlockAckPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckPolicyValues {
    /// The window that every request asks for: at most what the port's aggregates carry.
    pub window: BlockAckWindow,
    /// How long a request that was delivered waits for the peer's ADDBA Response.
    pub negotiation_timeout: Duration,
    pub retry: TxBlockAckRetry,
    /// When an agreement ends that the peer named no timeout for, or a longer one.
    pub idle: Idleness,
    /// How often an aggregate's missing member is sent again. How long is its access category's MSDU
    /// lifetime.
    pub member_attempts: NonZeroU8,
}

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckPolicyError {
    /// A window wider than [`MAX_TX_BLOCK_ACK_WINDOW`].
    InvalidWindow(BlockAckWindow),
    /// A negotiation would wait for no time.
    ZeroTimeout,
    /// An idle agreement would end at once.
    ZeroIdleness,
}

/// What a role asks its peers for and how, checked. Who negotiates by it holds a reference to it and
/// no copy of its values.
///
/// A constant of values that are no policy does not build:
///
/// ```compile_fail,E0080
/// use core::num::NonZeroU8;
/// use oer_portable_time_values::Duration;
/// use oer_protocols_ieee80211_core_upper_mac::block_ack::{
///     Idleness, TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckRetry,
/// };
/// use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
/// const POLICY: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
///     window: BlockAckWindow::constant::<65>(),
///     negotiation_timeout: Duration::from_millis(100),
///     retry: TxBlockAckRetry {
///         attempts: NonZeroU8::MIN,
///         interval: Duration::from_secs(1),
///     },
///     idle: Idleness::Never,
///     member_attempts: NonZeroU8::MIN,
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
    /// The window is wider than [`MAX_TX_BLOCK_ACK_WINDOW`], or a time in which something is waited
    /// for is none.
    pub const fn new(values: TxBlockAckPolicyValues) -> Result<Self, TxBlockAckPolicyError> {
        if values.window.get() > MAX_TX_BLOCK_ACK_WINDOW {
            return Err(TxBlockAckPolicyError::InvalidWindow(values.window));
        }
        if values.negotiation_timeout.is_zero() {
            return Err(TxBlockAckPolicyError::ZeroTimeout);
        }
        if let Idleness::After(idle) = values.idle
            && idle.get() == 0
        {
            return Err(TxBlockAckPolicyError::ZeroIdleness);
        }
        Ok(Self(values))
    }

    /// How often an aggregate's missing member is sent again.
    pub const fn member_attempts(&self) -> NonZeroU8 {
        self.0.member_attempts
    }

    /// When an agreement ends for which the peer named `timeout`, and with which Reason Code. The
    /// timer that the two agreed on has TIMEOUT; ending one sooner is our wish alone, which that timer
    /// says nothing of, and has END_BA.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.5.4 (the originator's inactivity timer and its Reason Code),
    /// 9.4.1.14 (a Block Ack Timeout of zero disables it), 9.4.1.7 (Reason Codes 37 and 39).
    fn idles(&self, timeout: BlockAckTimeout) -> (Idleness, ReasonCode) {
        match (timeout.after(), self.0.idle) {
            (Some(agreed), Idleness::After(own)) if own.get() < agreed.get() => {
                (Idleness::After(own), ReasonCode::END_BLOCK_ACK)
            }
            (Some(agreed), _) => (Idleness::After(agreed), ReasonCode::TIMEOUT),
            (None, own) => (own, ReasonCode::END_BLOCK_ACK),
        }
    }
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

/// What the engine hears of a TID as its negotiation or its agreement ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Agreed {
    /// The peer granted this window, for as long as it is not idle.
    Window(BlockAckWindow, Idleness),
    /// There is no agreement.
    Nothing,
}

/// Whether an association admits Block Ack agreements: one with QoS and of an HT or HE format does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockAckAdmission {
    Admitted,
    Refused,
}

/// What a request came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestEnd {
    /// The peer has it, and may answer.
    Delivered,
    /// It went, and nobody acknowledged it.
    Unanswered,
    /// It did not go: the peer was never asked. Its negotiation is over, and data asks for another, as
    /// the peer can be asked again.
    NotSent,
}

/// A DELBA that is owed: the originator's, of this TID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwedDelba {
    pub tid: WmmUserPriority,
    pub reason: ReasonCode,
}

impl OwedDelba {
    /// Its body (IEEE Std 802.11-2024, 9.6.4.4).
    pub fn body(&self) -> [u8; DELBA_ACTION_BODY_LEN] {
        encode_delba(self.tid.tid(), DelbaInitiator::Originator, self.reason)
    }
}

/// What a TID has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    /// No agreement: data asks for one.
    Open,
    /// This one.
    Agreed(BlockAckWindow, BlockAckTimeout),
    /// None, and the peer is owed a DELBA: ours was idle.
    Ended(ReasonCode),
    /// None, and the peer is owed a DELBA: it granted what cannot be used, and may keep it. No other
    /// is asked for.
    Unusable,
    /// None in this association: the peer refused it, or answered no attempt.
    Closed,
}

/// The negotiation that goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Negotiation {
    Nothing,
    /// A request is due at this moment.
    Due(Attempt, Instant),
    /// The engine has the request.
    Asks(Attempt, DialogToken),
    /// The peer has it, until this moment.
    Awaits(Attempt, DialogToken, Instant),
}

/// The TID that is negotiated, and how many of its requests are left, this one among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Attempt {
    tid: WmmUserPriority,
    left: NonZeroU8,
}

/// The transmit agreements of one peer.
pub struct Negotiator {
    policy: &'static TxBlockAckPolicy,
    stands: [Stands; WmmUserPriority::ALL.len()],
    negotiation: Negotiation,
    /// The Dialog Token of the next request: a late answer to an earlier one names another.
    token: DialogToken,
    /// Of these TIDs the engine has not heard what they have.
    untold: Priorities,
}

impl Negotiator {
    /// The agreements by `policy` of a peer without an association: there are none, and none is asked
    /// for.
    pub const fn new(policy: &'static TxBlockAckPolicy) -> Self {
        Self {
            policy,
            stands: [Stands::Closed; WmmUserPriority::ALL.len()],
            negotiation: Negotiation::Nothing,
            token: DialogToken::new(1),
            untold: Priorities::EMPTY,
        }
    }

    /// By which policy it negotiates.
    pub const fn policy(&self) -> &'static TxBlockAckPolicy {
        self.policy
    }

    /// An association begins, and what the last one had is gone with it: the peer is owed nothing, and
    /// the engine, whose link is a new one, neither.
    pub fn associate(&mut self, admission: BlockAckAdmission) {
        self.stands = [match admission {
            BlockAckAdmission::Admitted => Stands::Open,
            BlockAckAdmission::Refused => Stands::Closed,
        }; WmmUserPriority::ALL.len()];
        self.negotiation = Negotiation::Nothing;
        self.untold = Priorities::EMPTY;
    }

    /// Of which TIDs the engine is to say that data came or that they are idle; `None` while anything
    /// is owed or negotiated, and where nothing can come of it.
    ///
    /// Nothing but the peer's own DELBA changes a TID while it says nothing, and one that a DELBA
    /// ended is among them: its next data is said.
    pub fn watch(&self) -> Option<Priorities> {
        if self.negotiation != Negotiation::Nothing
            || self.delba().is_some()
            || self.untold != Priorities::EMPTY
        {
            return None;
        }
        let mut of = Priorities::EMPTY;
        for tid in WmmUserPriority::ALL {
            match tid.select(&self.stands) {
                Stands::Open | Stands::Agreed(..) => of = of.with(tid),
                Stands::Ended(_) | Stands::Unusable | Stands::Closed => {}
            }
        }
        (of != Priorities::EMPTY).then_some(of)
    }

    /// Data of `tids` came at `now`, and the engine has no agreement of them: the first of them is
    /// negotiated. One that the peer granted and the engine has none of was answered as the TID's
    /// numbers had gone on: it is of no use, and ends first.
    pub fn wants(&mut self, tids: Priorities, now: Instant) {
        if self.negotiation != Negotiation::Nothing {
            return;
        }
        for tid in tids.each() {
            if let Stands::Agreed(..) = tid.select(&self.stands) {
                self.is(tid, Stands::Ended(ReasonCode::END_BLOCK_ACK));
            }
        }
        let open = |tid: &WmmUserPriority| *tid.select(&self.stands) == Stands::Open;
        if let Some(tid) = tids.each().find(open) {
            let left = self.policy.0.retry.attempts;
            self.negotiation = Negotiation::Due(Attempt { tid, left }, now);
        }
    }

    /// The agreements of `tids` had no BlockAck for as long as they may: they end.
    pub fn idle(&mut self, tids: Priorities) {
        for tid in tids.each() {
            if let Stands::Agreed(_, timeout) = *tid.select(&self.stands) {
                let (_, reason) = self.policy.idles(timeout);
                self.is(tid, Stands::Ended(reason));
            }
        }
    }

    /// The request that is due at `now`: whoever takes it hands it to the engine, and tells what came
    /// of it ([`Self::asked`]). None before the engine heard of what was before.
    pub fn asks(&mut self, now: Instant) -> Option<AgreementAsk> {
        let Negotiation::Due(attempt, at) = self.negotiation else {
            return None;
        };
        if now < at || self.untold != Priorities::EMPTY {
            return None;
        }
        let dialog_token = self.token;
        self.token = dialog_token.next_nonzero();
        self.negotiation = Negotiation::Asks(attempt, dialog_token);
        Some(AgreementAsk {
            tid: attempt.tid,
            dialog_token,
            window: self.policy.0.window,
            amsdu: AmsduSupport::NotSupported,
            timeout: BlockAckTimeout::NEVER,
        })
    }

    /// The request came to `end` at `now`. One whose answer came sooner is none any more.
    pub fn asked(&mut self, end: RequestEnd, now: Instant) {
        let Negotiation::Asks(attempt, token) = self.negotiation else {
            return;
        };
        match end {
            RequestEnd::Delivered => {
                let until = now.saturating_add(self.policy.0.negotiation_timeout);
                self.negotiation = Negotiation::Awaits(attempt, token, until);
            }
            RequestEnd::Unanswered => self.failed(attempt, now),
            RequestEnd::NotSent => {
                self.negotiation = Negotiation::Nothing;
                self.is(attempt.tid, Stands::Open);
            }
        }
    }

    /// The time is `now`: an answer that did not come is waited for no more.
    pub fn tick(&mut self, now: Instant) {
        if let Negotiation::Awaits(attempt, _, until) = self.negotiation
            && now >= until
        {
            self.failed(attempt, now);
        }
    }

    /// A request got no answer: the next one, or none any more.
    fn failed(&mut self, Attempt { tid, left }: Attempt, now: Instant) {
        match NonZeroU8::new(left.get().saturating_sub(1)) {
            Some(left) => self.again(Attempt { tid, left }, now),
            None => {
                self.negotiation = Negotiation::Nothing;
                self.is(tid, Stands::Closed);
            }
        }
    }

    /// The next request is due after the policy's interval, and until then the TID's data goes.
    fn again(&mut self, attempt: Attempt, now: Instant) {
        let at = now.saturating_add(self.policy.0.retry.interval);
        self.negotiation = Negotiation::Due(attempt, at);
        self.is(attempt.tid, Stands::Open);
    }

    /// `tid` has `what` now, and the engine is to hear of it.
    fn is(&mut self, tid: WmmUserPriority, what: Stands) {
        *tid.select_mut(&mut self.stands) = what;
        self.untold = self.untold.with(tid);
    }

    /// The peer sent `action`: its answer to the request, or the end of an agreement by its recipient.
    /// Every other is no agreement's of ours, and so is an answer that names no request of ours: it
    /// changes nothing.
    ///
    /// A DELBA of the TID that is negotiated is of an agreement before, which ours takes the place of.
    ///
    /// Who parses the action reads the fixed fields of an ADDBA Response alone: an HE peer appends an
    /// ADDBA Extension element, as Linux does (`net/mac80211/agg-rx.c`,
    /// `ieee80211_send_addba_resp`), and an AX211 at HE20 did on the air. It changes nothing here: it
    /// has the high bits of a window over 1024, and ours is the smaller of the two.
    pub fn heard(&mut self, action: BlockAckAction) {
        match action {
            BlockAckAction::AddbaResponse {
                dialog_token,
                status,
                parameters,
                timeout,
            } => {
                let (Negotiation::Asks(Attempt { tid, .. }, token)
                | Negotiation::Awaits(Attempt { tid, .. }, token, _)) = self.negotiation
                else {
                    return;
                };
                if dialog_token != token {
                    return;
                }
                self.negotiation = Negotiation::Nothing;
                let what = if status != StatusCode::SUCCESS {
                    Stands::Closed
                } else if let Some(window) = usable(tid, parameters) {
                    // SOURCE: IEEE Std 802.11-2024, 10.25.2: the recipient's room bounds ours, and a
                    // larger one than was asked for changes nothing.
                    Stands::Agreed(window.at_most(self.policy.0.window), timeout)
                } else {
                    Stands::Unusable
                };
                self.is(tid, what);
            }
            BlockAckAction::Delba {
                tid,
                initiator: DelbaInitiator::Recipient,
                ..
            } => {
                if let Some(tid) = tid.user_priority()
                    && let Stands::Agreed(..) = tid.select(&self.stands)
                {
                    self.is(tid, Stands::Open);
                }
            }
            BlockAckAction::AddbaRequest { .. } | BlockAckAction::Delba { .. } => {}
        }
    }

    /// What the engine is to hear next, of which TID. It is owed until [`Self::told`].
    pub fn tells(&self) -> Option<(WmmUserPriority, Agreed)> {
        let tid = self.untold.each().next()?;
        let agreed = match *tid.select(&self.stands) {
            Stands::Agreed(window, timeout) => Agreed::Window(window, self.policy.idles(timeout).0),
            Stands::Open | Stands::Ended(_) | Stands::Unusable | Stands::Closed => Agreed::Nothing,
        };
        Some((tid, agreed))
    }

    /// The engine hears of `tid`.
    pub fn told(&mut self, tid: WmmUserPriority) {
        self.untold = self.untold.without(tid);
    }

    /// The DELBA that the peer is owed. It is owed until [`Self::delba_went`].
    pub fn delba(&self) -> Option<OwedDelba> {
        WmmUserPriority::ALL.into_iter().find_map(|tid| {
            let reason = match *tid.select(&self.stands) {
                Stands::Ended(reason) => reason,
                Stands::Unusable => ReasonCode::END_BLOCK_ACK,
                Stands::Open | Stands::Agreed(..) | Stands::Closed => return None,
            };
            Some(OwedDelba { tid, reason })
        })
    }

    /// The DELBA of `tid` went, or cannot be made.
    pub fn delba_went(&mut self, tid: WmmUserPriority) {
        let stands = tid.select_mut(&mut self.stands);
        *stands = match *stands {
            Stands::Ended(_) => Stands::Open,
            Stands::Unusable => Stands::Closed,
            other => other,
        };
    }

    /// When [`Self::tick`] is due.
    pub const fn deadline(&self) -> Option<Instant> {
        match self.negotiation {
            Negotiation::Awaits(_, _, until) => Some(until),
            Negotiation::Nothing | Negotiation::Due(..) | Negotiation::Asks(..) => None,
        }
    }

    /// From when on the peer is owed a frame, a DELBA or a request; [`Instant::EPOCH`]: at once.
    pub fn owes_at(&self) -> Option<Instant> {
        if self.delba().is_some() {
            return Some(Instant::EPOCH);
        }
        match self.negotiation {
            // The engine hears of the last end first ([`Self::asks`]).
            Negotiation::Due(_, at) if self.untold == Priorities::EMPTY => Some(at),
            Negotiation::Due(..)
            | Negotiation::Nothing
            | Negotiation::Asks(..)
            | Negotiation::Awaits(..) => None,
        }
    }
}

/// The window of an acceptance of `tid`'s that can be used: an immediate agreement of that TID, with a
/// window.
fn usable(tid: WmmUserPriority, parameters: AddbaParameters) -> Option<BlockAckWindow> {
    if parameters.policy() != BlockAckPolicy::Immediate || parameters.tid() != tid.tid() {
        return None;
    }
    match parameters.buffer_size() {
        BufferSize::Window(window) => Some(window),
        BufferSize::Unnamed => None,
    }
}

#[cfg(test)]
mod tests;
