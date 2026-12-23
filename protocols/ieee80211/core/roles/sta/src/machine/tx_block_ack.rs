//! The station's transmit Block Ack agreements with its access point: one
//! originator ([`TxBlockAckOriginator`]) of the eight TIDs, negotiated when
//! data of a TID comes and torn down when it stays idle.
//!
//! The composition builds [`StaTxBlockAck`] from its policy and hands it to
//! the station in its configuration; `None` negotiates nothing. The station
//! starts it afresh at each association, admits agreements only with an HT
//! access point of a QoS BSS, and owns its timing: the negotiations and the
//! response deadlines of [`TxBlockAckOriginator`], and the inactivity after
//! which an idle agreement ends with a DELBA. The access point's DELBA as
//! the recipient ends an agreement without an answer; a TID it refused, or
//! whose attempts ran out, is offered no more in that association.

use oer_portable_time_values::{Duration, Instant};

use super::block_ack::{BlockAckAdmission, SendRoom};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    DialogTokenSequence, OperationalTxBlockAck, TX_BLOCK_ACK_MAX_TIDS, TxBlockAckConfig,
    TxBlockAckEnded, TxBlockAckOriginator, TxBlockAckOriginatorConfig, TxBlockAckOriginatorError,
    TxBlockAckOriginatorPolicy, TxBlockAckResponse, TxBlockAckResponseDisposition, TxBlockAckRetry,
    TxNotQueued,
};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

/// Every QoS TID, in the order their negotiations go out.
const ALL_TIDS: [WmmUserPriority; TX_BLOCK_ACK_MAX_TIDS] = WmmUserPriority::ALL;

/// The composition's policy for the station's transmit agreements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTxBlockAckPolicy {
    /// The window the ADDBA Request asks for: at most what the port's
    /// aggregates carry, 1 to 64.
    pub window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow,
    /// How long a negotiation waits for the ADDBA Response.
    pub negotiation_timeout: Duration,
    /// How many requests one negotiation makes and how far apart.
    pub retry: TxBlockAckRetry,
    /// How long an agreement may carry no data before the station ends it.
    pub inactivity: Duration,
    /// How often an aggregate's missing member is retried; how long is its
    /// access category's MSDU lifetime, of the link's EDCA set.
    pub retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry,
}

/// Why a policy builds no originator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaTxBlockAckPolicyError {
    /// The window or negotiation timeout is outside the agreement's range.
    Agreement(TxBlockAckOriginatorError),
    /// A negotiation would make no request.
    NoAttempts,
    /// An idle agreement would end at once.
    ZeroInactivity,
    /// A missing aggregate member would never be retried.
    NoMemberRetry,
}

/// What the station's agreements owe the access point now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TxBlockAckOwed {
    /// A DELBA, as the originator, ending `tid`'s agreement.
    Delba { tid: WmmUserPriority },
    /// An ADDBA Request negotiating `tid`, which the caller begins.
    Negotiate { tid: WmmUserPriority },
    /// A BlockAckReq moving the recipient's window of `tid` to `start`.
    Request {
        tid: WmmUserPriority,
        start: oer_protocols_ieee80211_wire::sequence::SequenceNumber,
    },
}

/// The station's transmit Block Ack originator and its per-association state.
pub struct StaTxBlockAck {
    originator: TxBlockAckOriginator<TX_BLOCK_ACK_MAX_TIDS>,
    retry: TxBlockAckRetry,
    inactivity: Duration,
    retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry,
    /// When data of each TID last came while the association admits agreements.
    traffic: [Option<Instant>; TX_BLOCK_ACK_MAX_TIDS],
    /// TIDs whose ended agreement owes the access point a DELBA, one bit each.
    delba: u8,
    /// Where each TID's owed BlockAckReq moves the recipient's window.
    request:
        [Option<oer_protocols_ieee80211_wire::sequence::SequenceNumber>; TX_BLOCK_ACK_MAX_TIDS],
    /// The last head the data plane named for each TID's BlockAckReq.
    heads: [Option<oer_protocols_ieee80211_wire::sequence::SequenceNumber>; TX_BLOCK_ACK_MAX_TIDS],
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
    /// An operational agreement may have started, moved or ended since the
    /// link's holder last heard them all.
    changed: bool,
}

impl StaTxBlockAck {
    /// The originator of `policy`, with no association.
    ///
    /// # Errors
    ///
    /// The policy's window or timeout is outside the agreement's range, it
    /// allows no request, or its inactivity is zero.
    pub fn new(policy: StaTxBlockAckPolicy) -> Result<Self, StaTxBlockAckPolicyError> {
        if policy.retry.attempts == 0 {
            return Err(StaTxBlockAckPolicyError::NoAttempts);
        }
        if policy.inactivity == Duration::ZERO {
            return Err(StaTxBlockAckPolicyError::ZeroInactivity);
        }
        if policy.retry_members.attempts == 0 {
            return Err(StaTxBlockAckPolicyError::NoMemberRetry);
        }
        // Validate before building, so the error names the policy's field.
        TxBlockAckConfig {
            tid: WmmUserPriority::UP0,
            window: policy.window,
            timeout: oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0),
            negotiation_timeout: policy.negotiation_timeout,
            amsdu: false,
        }
        .validate()
        .map_err(|error| {
            StaTxBlockAckPolicyError::Agreement(TxBlockAckOriginatorError::Session {
                tid: WmmUserPriority::UP0,
                error,
            })
        })?;
        let originator = TxBlockAckOriginator::new(
            TxBlockAckOriginatorPolicy {
                tids: &ALL_TIDS,
                dialog_tokens: DialogTokenSequence::NONZERO,
            },
            TxBlockAckOriginatorConfig {
                window: policy.window,
                negotiation_timeout: policy.negotiation_timeout,
                amsdu_tids: &[],
            },
        )
        .map_err(StaTxBlockAckPolicyError::Agreement)?;
        Ok(Self {
            originator,
            retry: policy.retry,
            inactivity: policy.inactivity,
            retry_members: policy.retry_members,
            traffic: [None; TX_BLOCK_ACK_MAX_TIDS],
            delba: 0,
            request: [None; TX_BLOCK_ACK_MAX_TIDS],
            heads: [None; TX_BLOCK_ACK_MAX_TIDS],
            admitted: BlockAckAdmission::Refused,
            timing: None,
            pending: None,
            changed: false,
        })
    }

    /// A new association: every agreement of the previous one is gone with
    /// it, and none is owed a DELBA. `admitted` is whether this one admits
    /// agreements.
    pub(crate) fn associate(&mut self, admitted: BlockAckAdmission) {
        self.originator.stop_all();
        self.traffic = [None; TX_BLOCK_ACK_MAX_TIDS];
        self.delba = 0;
        self.request = [None; TX_BLOCK_ACK_MAX_TIDS];
        self.heads = [None; TX_BLOCK_ACK_MAX_TIDS];
        self.admitted = admitted;
        self.changed = true;
        self.retime();
    }

    /// Whether an operational agreement may have changed since
    /// [`Self::settled`].
    pub(crate) const fn changed(&self) -> bool {
        self.changed
    }

    /// The link's holder heard every operational agreement.
    pub(crate) fn settled(&mut self) {
        self.changed = false;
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

    /// The data plane moved `tid`'s window to `head` past a frame it
    /// dropped: the recipient owes a BlockAckReq to move its own there, and
    /// one that goes unanswered is owed again at that head.
    pub(crate) fn request(
        &mut self,
        tid: WmmUserPriority,
        head: oer_protocols_ieee80211_wire::sequence::SequenceNumber,
    ) {
        if (self.admitted == BlockAckAdmission::Refused)
            || self.originator.operational(tid).is_none()
        {
            return;
        }
        *tid.select_mut(&mut self.request) = Some(head);
        *tid.select_mut(&mut self.heads) = Some(head);
    }

    /// The BlockAckReq of `tid` went to the port.
    pub(crate) fn request_sent(&mut self, tid: WmmUserPriority) {
        *tid.select_mut(&mut self.request) = None;
    }

    /// The BlockAckReq of `tid` went unanswered: it is owed again at the
    /// last head the data plane named while the agreement lives.
    pub(crate) fn request_unanswered(&mut self, tid: WmmUserPriority) {
        let head = self
            .originator
            .operational(tid)
            .and_then(|_| *tid.select(&self.heads));
        let request = tid.select_mut(&mut self.request);
        if request.is_none() {
            *request = head;
        }
    }

    /// Data of `tid` came at `now`: an idle TID negotiates, a live one stays
    /// active. Whether that changed what [`Self::poll`] owes or when.
    pub(crate) fn traffic(&mut self, tid: WmmUserPriority, now: Instant) -> bool {
        if self.admitted == BlockAckAdmission::Refused {
            return false;
        }
        *tid.select_mut(&mut self.traffic) = Some(now);
        let mut changed = false;
        // An operational agreement's inactivity ends no earlier than this.
        if self.originator.operational(tid).is_some() {
            let idle = now.saturating_add(self.inactivity);
            let timing = Some(self.timing.map_or(idle, |at| at.min(idle)));
            changed |= timing != self.timing;
            self.timing = timing;
        }
        match self.originator.queue(tid, self.retry) {
            Ok(()) => {
                self.pending = self.originator.next_pending_deadline();
                changed = true;
            }
            // Its normal state: data comes to a TID that has its agreement,
            // asks for one, or was refused.
            Err(
                TxNotQueued::NotOwned
                | TxNotQueued::Negotiating
                | TxNotQueued::Operational
                | TxNotQueued::Closed
                | TxNotQueued::NoAttempts,
            ) => {}
        }
        changed
    }

    /// How long an aggregate's missing member is retried.
    pub(crate) const fn retry_members(
        &self,
    ) -> oer_protocols_ieee80211_core_datapath::AggregateRetry {
        self.retry_members
    }

    /// Whether [`Self::poll`] at `now` may change the agreements or owe the
    /// access point a frame: their timing is due, a BlockAckReq or a DELBA
    /// is owed, or a negotiation is due. `false` is the common turn's cheap
    /// answer: nothing to scan.
    pub(crate) fn may_owe(&self, now: Instant) -> bool {
        let due = |at: Option<Instant>| at.is_some_and(|at| now >= at);
        due(self.timing)
            || due(self.pending)
            || self.delba != 0
            || self.request.iter().any(Option::is_some)
    }

    /// The operational agreement of `tid`.
    pub(crate) fn operational(&self, tid: WmmUserPriority) -> Option<OperationalTxBlockAck> {
        if self.admitted == BlockAckAdmission::Refused {
            return None;
        }
        self.originator.operational(tid)
    }

    /// Advance the agreements' timing to `now`: overdue responses end their
    /// negotiations, idle agreements end and owe a DELBA. Then what is owed:
    /// a DELBA first, then a due negotiation, which takes one of its
    /// attempts. While the station has no `room` to send nothing is taken.
    pub(crate) fn poll(&mut self, now: Instant, room: SendRoom) -> Option<TxBlockAckOwed> {
        if self.timing.is_some_and(|at| now >= at) {
            self.changed = true;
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
                    self.delba |= bit(tid);
                }
            }
            self.retime();
        }
        if room == SendRoom::Blocked {
            return None;
        }
        for tid in ALL_TIDS {
            if let Some(start) = *tid.select(&self.request) {
                if self.originator.operational(tid).is_some() {
                    return Some(TxBlockAckOwed::Request { tid, start });
                }
                self.request_sent(tid);
            }
        }
        if let Some(tid) = ALL_TIDS.into_iter().find(|tid| self.delba & bit(*tid) != 0) {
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
        self.delba &= !bit(tid);
    }

    /// Begin `tid`'s negotiation from `starting_sequence`.
    pub(crate) fn begin(
        &mut self,
        tid: WmmUserPriority,
        starting_sequence: oer_protocols_ieee80211_wire::sequence::SequenceNumber,
        now: Instant,
    ) -> Result<
        oer_protocols_ieee80211_core_upper_mac::block_ack::AddbaRequest,
        TxBlockAckOriginatorError,
    > {
        let request = self.originator.begin(tid, starting_sequence, now);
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
        self.changed |= taken;
        self.retime();
        taken
    }

    fn take_action(&mut self, action: BlockAckAction, now: Instant) -> bool {
        match action {
            BlockAckAction::AddbaResponse { parameters, .. } => {
                let tid = parameters.tid();
                match self.originator.on_response_action(action) {
                    Ok(TxBlockAckResponseDisposition::Matched(matched)) => {
                        if let TxBlockAckResponse::Operational(agreement) = matched.response {
                            // The agreement is idle from its start.
                            *agreement.tid.select_mut(&mut self.traffic) = Some(now);
                        }
                    }
                    // A token that owns no live negotiation is stale.
                    Ok(TxBlockAckResponseDisposition::StaleDialogToken(_)) => {}
                    Err(TxBlockAckOriginatorError::Session { tid: session, .. }) => {
                        self.refuse(session);
                    }
                    Err(_) => {
                        if let Some(tid) = tid.user_priority() {
                            self.refuse(tid);
                        }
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
        } else if self.delba != 0 || self.request.iter().any(Option::is_some) {
            Some(Instant::EPOCH)
        } else {
            self.pending
        };
        crate::time::earliest(self.timing, due)
    }

    /// When `tid`'s operational agreement ends for inactivity.
    fn idle_until(&self, tid: WmmUserPriority) -> Option<Instant> {
        self.originator.operational(tid)?;
        let last = (*tid.select(&self.traffic))?;
        Some(last.saturating_add(self.inactivity))
    }

    /// End and close `tid` after a response the station cannot accept.
    fn refuse(&mut self, tid: WmmUserPriority) {
        match self.originator.close(tid) {
            // The access point may keep an agreement the station does not.
            TxBlockAckEnded::Nothing
            | TxBlockAckEnded::Negotiation
            | TxBlockAckEnded::Agreement(_) => self.delba |= bit(tid),
            TxBlockAckEnded::NotOwned => {}
        }
    }
}

/// The place of `tid` among the owed DELBAs.
const fn bit(tid: WmmUserPriority) -> u8 {
    // A user priority is below eight.
    1 << tid.value()
}

#[cfg(test)]
pub(crate) mod tests;
