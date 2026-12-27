//! The station's transmit Block Ack agreements with its access point: one
//! originator ([`TxBlockAckOriginator`]) of the eight TIDs, negotiated when
//! data of a TID comes and torn down when it stays idle.
//!
//! The composition lends its checked policy ([`StaTxBlockAckPolicy`]) in the
//! station's configuration; `None` negotiates nothing. The station makes
//! [`StaTxBlockAck`] by it in a place of its own, reads the policy where it lies,
//! starts it afresh at each association, admits agreements only with an HT
//! access point of a QoS BSS, and owns its timing: the negotiations and the
//! response deadlines of [`TxBlockAckOriginator`], and the inactivity after
//! which an idle agreement ends with a DELBA. The access point's DELBA as
//! the recipient ends an agreement without an answer; a TID it refused, or
//! whose attempts ran out, is offered no more in that association.

use oer_portable_time_values::{Duration, Instant};

use super::block_ack::{BlockAckAdmission, SendRoom};
use super::{Owing, Told};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    TX_BLOCK_ACK_MAX_TIDS, TxBlockAckEnded, TxBlockAckError, TxBlockAckOriginator,
    TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckResponse, TxBlockAckResponseDisposition,
    TxBlockAckRetry, TxNotQueued,
};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

/// Every QoS TID, in the order their negotiations go out.
const ALL_TIDS: [WmmUserPriority; TX_BLOCK_ACK_MAX_TIDS] = WmmUserPriority::ALL;

/// The values of a [`StaTxBlockAckPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTxBlockAckPolicyValues {
    /// The window the ADDBA Request asks for: at most what the port's
    /// aggregates carry, 1 to 64.
    pub window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow,
    /// How long a negotiation waits for the ADDBA Response.
    pub negotiation_timeout: Duration,
    /// How many requests one negotiation makes and how far apart.
    pub retry: TxBlockAckRetry,
    /// How long an agreement may go without a BlockAck before the station ends it, unless the access
    /// point's Block Ack Timeout ends it sooner.
    pub inactivity: Duration,
    /// How often an aggregate's missing member is retried; how long is its
    /// access category's MSDU lifetime, of the link's EDCA set.
    pub retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry,
}

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaTxBlockAckPolicyError {
    /// The window or negotiation timeout is outside the agreement's range.
    Agreement(TxBlockAckError),
    /// An idle agreement would end at once.
    ZeroInactivity,
    /// A missing aggregate member would never be retried.
    NoMemberRetry,
}

/// The composition's policy for the station's transmit agreements, checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTxBlockAckPolicy {
    agreements: TxBlockAckPolicy,
    inactivity: Duration,
    retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry,
}

impl StaTxBlockAckPolicy {
    /// The policy of `values`, which may carry no A-MSDU. In a const item values that are none do not
    /// build.
    ///
    /// # Errors
    ///
    /// The window or the timeout is outside the agreement's range, the inactivity is zero, or an
    /// aggregate's missing member would never be retried.
    pub const fn new(values: StaTxBlockAckPolicyValues) -> Result<Self, StaTxBlockAckPolicyError> {
        if values.inactivity.is_zero() {
            return Err(StaTxBlockAckPolicyError::ZeroInactivity);
        }
        if values.retry_members.attempts == 0 {
            return Err(StaTxBlockAckPolicyError::NoMemberRetry);
        }
        let agreements = TxBlockAckPolicy::new(TxBlockAckPolicyValues {
            window: values.window,
            negotiation_timeout: values.negotiation_timeout,
            retry: values.retry,
            amsdu_tids: &[],
        });
        match agreements {
            Ok(agreements) => Ok(Self {
                agreements,
                inactivity: values.inactivity,
                retry_members: values.retry_members,
            }),
            Err(why) => Err(StaTxBlockAckPolicyError::Agreement(why)),
        }
    }
}

/// What the station's agreements owe the access point now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TxBlockAckOwed {
    /// A DELBA, as the originator, ending `tid`'s agreement.
    Delba { tid: WmmUserPriority },
    /// An ADDBA Request negotiating `tid`, which the caller begins.
    Negotiate { tid: WmmUserPriority },
}

/// The station's transmit Block Ack originator and its per-association state.
pub(crate) struct StaTxBlockAck {
    policy: &'static StaTxBlockAckPolicy,
    originator: TxBlockAckOriginator,
    /// When a BlockAck of each TID last came, or its agreement began.
    answered: [Option<Instant>; TX_BLOCK_ACK_MAX_TIDS],
    /// Whether each TID's ended agreement owes the access point a DELBA.
    delba: [Owing; TX_BLOCK_ACK_MAX_TIDS],
    /// The current association admits agreements: an HT access point of a QoS BSS.
    admitted: BlockAckAdmission,
    /// The earliest instant the agreements' timing (a response deadline, an
    /// inactivity end) may change, so [`Self::poll`] scans it only then;
    /// `None` while none is set. Every change that may set an earlier one
    /// moves it earlier.
    timing: Option<Instant>,
    /// When the earliest queued negotiation is due, as the originator holds
    /// it: taken again after every change of its queue, so a turn with
    /// nothing due scans no agreement.
    pending: Option<Instant>,
}

impl StaTxBlockAck {
    /// The agreements by `policy`, with no association.
    pub(crate) fn new(policy: &'static StaTxBlockAckPolicy) -> Self {
        Self {
            policy,
            originator: TxBlockAckOriginator::new(&policy.agreements),
            answered: [None; TX_BLOCK_ACK_MAX_TIDS],
            delba: [Owing::Clear; TX_BLOCK_ACK_MAX_TIDS],
            admitted: BlockAckAdmission::Refused,
            timing: None,
            pending: None,
        }
    }

    /// A new association: every agreement of the previous one is gone with
    /// it, and none is owed a DELBA. `admitted` is whether this one admits
    /// agreements.
    pub(crate) fn associate(&mut self, admitted: BlockAckAdmission) {
        self.originator.stop_all();
        self.answered = [None; TX_BLOCK_ACK_MAX_TIDS];
        self.delba = [Owing::Clear; TX_BLOCK_ACK_MAX_TIDS];
        self.admitted = admitted;
        self.retime();
    }

    /// Take the timing and the queued negotiations again after a change of
    /// the agreements.
    fn retime(&mut self) {
        self.timing = self.next_timing();
        self.pending = self.originator.next_pending_deadline();
    }

    /// The earliest response deadline or inactivity end.
    fn next_timing(&self) -> Option<Instant> {
        let idle = ALL_TIDS
            .into_iter()
            .filter_map(|tid| self.idle_until(tid))
            .min();
        [self.originator.earliest_alarm_deadline(), idle]
            .into_iter()
            .flatten()
            .min()
    }

    /// Data of `tid` came: a TID without an agreement negotiates. Whether that changed what [`Self::poll`] owes or when.
    pub(crate) fn traffic(&mut self, tid: WmmUserPriority) -> bool {
        if self.admitted == BlockAckAdmission::Refused {
            return false;
        }
        match self.originator.queue(tid) {
            Ok(()) => {
                self.pending = self.originator.next_pending_deadline();
                true
            }
            // Its normal state: data comes to a TID that has its agreement,
            // asks for one, or was refused.
            Err(TxNotQueued::Negotiating | TxNotQueued::Operational | TxNotQueued::Closed) => false,
        }
    }

    /// A BlockAck of `tid` came at `now`: its agreement is not idle.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.5.4 (the inactivity timer at the originator).
    pub(crate) fn answered(&mut self, tid: WmmUserPriority, now: Instant) {
        // The timing that is set comes too early now, and is taken again as it comes.
        *tid.select_mut(&mut self.answered) = Some(now);
    }

    /// How long an aggregate's missing member is retried.
    pub(crate) const fn retry_members(
        &self,
    ) -> oer_protocols_ieee80211_core_datapath::AggregateRetry {
        self.policy.retry_members
    }

    /// Whether [`Self::poll`] at `now` may change the agreements or owe the
    /// access point a frame: their timing is due, a DELBA
    /// is owed, or a negotiation is due. `false` is the common turn's cheap
    /// answer: nothing to scan.
    pub(crate) fn may_owe(&self, now: Instant) -> bool {
        let due = |at: Option<Instant>| at.is_some_and(|at| now >= at);
        due(self.timing) || due(self.pending) || self.owes_delba()
    }

    /// What the engine is to hold of `tid`'s agreement.
    pub(crate) fn stands(&self, tid: WmmUserPriority) -> Told {
        match self.originator.operational(tid) {
            Some(agreement) => Told::Window(agreement.window),
            None if self.originator.alarm(tid).is_some() => Told::Rests,
            None => Told::Nothing,
        }
    }

    /// Advance the agreements' timing to `now`: overdue responses end their
    /// negotiations, idle agreements end and owe a DELBA. Then what is owed:
    /// a DELBA first, then a due negotiation, which takes one of its
    /// attempts. While the station has no `room` to send nothing is taken.
    pub(crate) fn poll(&mut self, now: Instant, room: SendRoom) -> Option<TxBlockAckOwed> {
        if self.timing.is_some_and(|at| now >= at) {
            // At most one expiry per agreement.
            for _ in ALL_TIDS {
                if self.originator.expire_next(now).is_none() {
                    break;
                }
            }
            for tid in ALL_TIDS {
                if self.idle_until(tid).is_some_and(|until| now >= until)
                    && let TxBlockAckEnded::Agreement(_) = self.originator.stop(tid)
                {
                    *tid.select_mut(&mut self.delba) = Owing::Owed;
                }
            }
            self.retime();
        }
        if room == SendRoom::Blocked {
            return None;
        }
        if let Some(tid) = ALL_TIDS
            .into_iter()
            .find(|tid| *tid.select(&self.delba) == Owing::Owed)
        {
            return Some(TxBlockAckOwed::Delba { tid });
        }
        if !self.pending.is_some_and(|at| now >= at) {
            return None;
        }
        let tid = self.originator.take_pending(now);
        self.pending = self.originator.next_pending_deadline();
        tid.map(|tid| TxBlockAckOwed::Negotiate { tid })
    }

    /// The DELBA of `tid` went to the port.
    pub(crate) fn delba_sent(&mut self, tid: WmmUserPriority) {
        *tid.select_mut(&mut self.delba) = Owing::Clear;
    }

    /// Begin `tid`'s negotiation: what the access point is to be asked.
    pub(crate) fn begin(
        &mut self,
        tid: WmmUserPriority,
        now: Instant,
    ) -> Result<oer_protocols_ieee80211_core_upper_mac::block_ack::AddbaRequest, TxBlockAckError>
    {
        let request = self.originator.begin(tid, now);
        self.retime();
        request
    }

    /// `tid`'s request did not leave: its next attempt is due after the
    /// retry interval while attempts remain.
    pub(crate) fn request_failed(&mut self, tid: WmmUserPriority, now: Instant) {
        self.originator.transmit_failed(tid, now);
        self.retime();
    }

    /// Take the access point's answer to the station's agreements: an ADDBA
    /// Response, or its DELBA as the recipient. `false` for every other
    /// action, which belongs to the receive agreements. A response that
    /// breaks the agreement's rules ends the TID's negotiation, closes it
    /// and owes a DELBA, so the access point keeps no agreement of its own.
    pub(crate) fn on_action(&mut self, action: BlockAckAction, now: Instant) -> bool {
        let taken = self.take_action(action, now);
        self.retime();
        taken
    }

    fn take_action(&mut self, action: BlockAckAction, now: Instant) -> bool {
        match action {
            BlockAckAction::AddbaResponse { .. } => {
                match self.originator.on_response_action(action) {
                    TxBlockAckResponseDisposition::Matched(matched) => {
                        if let TxBlockAckResponse::Operational(agreement) = matched.response {
                            // The agreement is idle from its start.
                            *agreement.tid.select_mut(&mut self.answered) = Some(now);
                        }
                    }
                    // A token that owns no live negotiation is stale.
                    TxBlockAckResponseDisposition::StaleDialogToken(_)
                    | TxBlockAckResponseDisposition::NotAResponse => {}
                    // The access point may keep an agreement the station does
                    // not.
                    TxBlockAckResponseDisposition::Unusable { tid, .. } => {
                        *tid.select_mut(&mut self.delba) = Owing::Owed;
                    }
                }
                true
            }
            BlockAckAction::Delba {
                tid,
                initiator: oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Recipient,
                ..
            } => {
                if let Some(tid) = tid.user_priority() {
                    self.originator.stop(tid);
                }
                true
            }
            BlockAckAction::AddbaRequest { .. } | BlockAckAction::Delba { .. } => false,
        }
    }

    /// The earliest instant the agreements need [`Self::poll`]: a response
    /// deadline, an agreement's inactivity end, and while there is `room`
    /// to send a due negotiation or an owed DELBA.
    pub(crate) fn deadline(&self, room: SendRoom) -> Option<Instant> {
        let due = if room == SendRoom::Blocked {
            None
        } else if self.owes_delba() {
            Some(Instant::EPOCH)
        } else {
            self.pending
        };
        crate::time::earliest(self.timing, due)
    }

    /// Whether an ended agreement owes the access point a DELBA.
    fn owes_delba(&self) -> bool {
        self.delba.contains(&Owing::Owed)
    }

    /// When `tid`'s operational agreement ends for inactivity.
    fn idle_until(&self, tid: WmmUserPriority) -> Option<Instant> {
        let agreement = self.originator.operational(tid)?;
        let last = (*tid.select(&self.answered))?;
        Some(last.saturating_add(agreement.idles(self.policy.inactivity)))
    }
}

#[cfg(test)]
pub(crate) mod tests;
