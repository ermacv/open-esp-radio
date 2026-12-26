//! The originator of one peer's TX Block Ack agreements: one agreement for each
//! of the eight QoS TIDs, Dialog Tokens that the agreements share, and a
//! bounded number of negotiation attempts per TID, spaced by a retry
//! interval.
//!
//! Each agreement is a [`TxBlockAckSession`]. How many attempts a negotiation gets
//! and how long a failed one waits is the caller's [`TxBlockAckRetry`],
//! given when it queues the negotiation. The Dialog Tokens go from 1 on and skip zero
//! ([`DialogToken::next_nonzero`]). The originator reads no time and
//! sends nothing: the caller hands it the time, asks it which negotiation
//! is due when it has traffic for the peer ([`TxBlockAckOriginator::take_pending`]),
//! has the requests sent that it returns and reports their outcome. A request
//! that did not leave and a response that did not come each use one attempt
//! and queue the next after the interval; the peer's answer, an agreement or
//! a refusal, ends them.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use super::{
    AddbaRequest, BlockAckAction, OperationalTxBlockAck, TxBlockAckAlarm, TxBlockAckAlarmed,
    TxBlockAckConfig, TxBlockAckError, TxBlockAckResponse, TxBlockAckSession,
};

/// The QoS TIDs: the agreements that an originator owns.
pub const TX_BLOCK_ACK_MAX_TIDS: usize = 8;

/// The agreement parameters every TID of an originator requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckOriginatorConfig {
    pub window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow,
    /// How long a negotiation waits for the ADDBA Response.
    pub negotiation_timeout: Duration,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxBlockAckOriginatorResponse {
    pub tid: WmmUserPriority,
    pub response: TxBlockAckResponse,
}

/// A received ADDBA Response against the negotiations the originator owns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckResponseDisposition {
    Matched(TxBlockAckOriginatorResponse),
    /// The response names no live negotiation, such as one that already
    /// timed out: it changes no agreement and does not end the link.
    StaleDialogToken(DialogToken),
    /// The Action is no ADDBA Response: nothing changed.
    NotAResponse,
    /// The response names the negotiation of this TID and grants what cannot
    /// be used. The negotiation ended and the TID is closed
    /// ([`TxBlockAckOriginator::queue`]); the peer may keep an agreement of
    /// its own, so it is owed a DELBA.
    Unusable {
        tid: WmmUserPriority,
        error: TxBlockAckError,
    },
}

/// Why no negotiation of a TID was queued ([`TxBlockAckOriginator::queue`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxNotQueued {
    /// One is queued or out already.
    Negotiating,
    /// The TID has its agreement.
    Operational,
    /// The peer refused it or granted what cannot be used, or its attempts
    /// ran out.
    Closed,
}

/// What an end of a TID's agreement ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxBlockAckEnded {
    /// The TID had neither an agreement nor a negotiation out.
    Nothing,
    /// The negotiation that was out, which its peer has not answered.
    Negotiation,
    /// This agreement.
    Agreement(OperationalTxBlockAck),
}

struct Agreement {
    tid: WmmUserPriority,
    session: TxBlockAckSession,
    negotiation: Negotiation,
    /// Negotiations left; a peer's answer ends them.
    attempts: u8,
}

/// Where a TID's negotiation stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Negotiation {
    /// None waits, none is out.
    Idle,
    /// The next one is due at this instant; [`Instant::EPOCH`] at once.
    Due(Instant),
    /// One is out, its response awaited until the alarm.
    Awaiting(TxBlockAckAlarm),
    /// The peer refused the TID or its attempts ran out: [`TxBlockAckOriginator::queue`]
    /// offers it no more until [`TxBlockAckOriginator::queue_initial`] or
    /// [`TxBlockAckOriginator::stop_all`].
    Closed,
}

/// One peer's TX Block Ack agreements.
pub struct TxBlockAckOriginator {
    /// Each at its TID's place.
    agreements: [Agreement; TX_BLOCK_ACK_MAX_TIDS],
    /// How long a failed negotiation waits before the next is due.
    retry_interval: Duration,
    next_dialog_token: DialogToken,
}

impl TxBlockAckOriginator {
    /// The idle agreements of every TID, each requesting `config`.
    ///
    /// # Errors
    ///
    /// The window or the negotiation's timeout is outside an agreement's range.
    pub fn new(config: TxBlockAckOriginatorConfig) -> Result<Self, TxBlockAckError> {
        let agreement = |tid| {
            let session = TxBlockAckSession::new(TxBlockAckConfig {
                tid,
                window: config.window,
                timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
                negotiation_timeout: config.negotiation_timeout,
                amsdu: if config.amsdu_tids.contains(&tid) {
                    AmsduSupport::Supported
                } else {
                    AmsduSupport::NotSupported
                },
            })?;
            Ok(Agreement {
                tid,
                session,
                negotiation: Negotiation::Idle,
                attempts: 0,
            })
        };
        let [t0, t1, t2, t3, t4, t5, t6, t7] = WmmUserPriority::ALL;
        Ok(Self {
            agreements: [
                agreement(t0)?,
                agreement(t1)?,
                agreement(t2)?,
                agreement(t3)?,
                agreement(t4)?,
                agreement(t5)?,
                agreement(t6)?,
                agreement(t7)?,
            ],
            retry_interval: Duration::ZERO,
            next_dialog_token: DialogToken::new(1),
        })
    }

    const fn agreement(&self, tid: WmmUserPriority) -> &Agreement {
        tid.select(&self.agreements)
    }

    const fn agreement_mut(&mut self, tid: WmmUserPriority) -> &mut Agreement {
        tid.select_mut(&mut self.agreements)
    }

    /// Queue a negotiation of every TID, due at once, with `retry`'s
    /// attempts and interval.
    pub fn queue_initial(&mut self, retry: TxBlockAckRetry) {
        self.retry_interval = retry.interval;
        for agreement in self.agreements.iter_mut() {
            agreement.attempts = retry.attempts.get();
            // A negotiation already out keeps its alarm.
            if !matches!(agreement.negotiation, Negotiation::Awaiting(_)) {
                agreement.negotiation = Negotiation::Due(Instant::EPOCH);
            }
        }
    }

    /// Queue a negotiation of `tid` alone, due at once, with `retry`'s
    /// attempts and interval, when the TID is idle: no agreement, no
    /// negotiation, none queued and not closed by a refusal or by attempts
    /// that ran out.
    ///
    /// # Errors
    ///
    /// The TID is not idle, or may not negotiate; nothing changed.
    pub fn queue(
        &mut self,
        tid: WmmUserPriority,
        retry: TxBlockAckRetry,
    ) -> Result<(), TxNotQueued> {
        let agreement = self.agreement_mut(tid);
        match agreement.negotiation {
            Negotiation::Idle => {}
            Negotiation::Due(_) | Negotiation::Awaiting(_) => {
                return Err(TxNotQueued::Negotiating);
            }
            Negotiation::Closed => return Err(TxNotQueued::Closed),
        }
        if agreement.session.operational().is_some() {
            return Err(TxNotQueued::Operational);
        }
        if agreement.session.is_awaiting() {
            return Err(TxNotQueued::Negotiating);
        }
        agreement.negotiation = Negotiation::Due(Instant::EPOCH);
        agreement.attempts = retry.attempts.get();
        self.retry_interval = retry.interval;
        Ok(())
    }

    /// Whether `tid` is closed to [`Self::queue`].
    pub fn is_closed(&self, tid: WmmUserPriority) -> bool {
        self.agreement(tid).negotiation == Negotiation::Closed
    }

    /// Whether a negotiation waits to be sent, due or not.
    pub fn has_pending(&self) -> bool {
        self.agreements
            .iter()
            .any(|agreement| matches!(agreement.negotiation, Negotiation::Due(_)))
    }

    /// When the earliest waiting negotiation is due.
    pub fn next_pending_deadline(&self) -> Option<Instant> {
        self.agreements
            .iter()
            .filter_map(|agreement| match agreement.negotiation {
                Negotiation::Due(due) => Some(due),
                Negotiation::Idle | Negotiation::Awaiting(_) | Negotiation::Closed => None,
            })
            .min()
    }

    /// The next TID whose negotiation is due at `now`, in their
    /// order; taking it uses one of its attempts. The caller then
    /// [`Self::begin`]s it.
    pub fn take_pending(&mut self, now: Instant) -> Option<WmmUserPriority> {
        let agreement = self.agreements.iter_mut().find(
            |agreement| matches!(agreement.negotiation, Negotiation::Due(due) if due <= now),
        )?;
        agreement.negotiation = Negotiation::Idle;
        agreement.attempts = agreement.attempts.saturating_sub(1);
        Some(agreement.tid)
    }

    /// Begin the negotiation of `tid`: what its peer is to be asked.
    pub fn begin(
        &mut self,
        tid: WmmUserPriority,
        now: Instant,
    ) -> Result<AddbaRequest, TxBlockAckError> {
        let token = self.next_dialog_token;
        let agreement = self.agreement_mut(tid);
        let request = agreement.session.begin_with_dialog_token(now, token)?;
        agreement.negotiation = Negotiation::Awaiting(request.alarm);
        self.next_dialog_token = token.next_nonzero();
        Ok(request)
    }

    /// The request of `tid` did not leave at `now`: its negotiation ends,
    /// and the next one is due after the interval while attempts remain.
    pub fn transmit_failed(&mut self, tid: WmmUserPriority, now: Instant) {
        let interval = self.retry_interval;
        let agreement = self.agreement_mut(tid);
        agreement.session.stop();
        agreement.retry(now, interval);
    }

    /// Route one parsed ADDBA Response by its Dialog Token. The peer's
    /// answer, an agreement or a refusal, ends the TID's attempts.
    pub fn on_response_action(&mut self, action: BlockAckAction) -> TxBlockAckResponseDisposition {
        let BlockAckAction::AddbaResponse { dialog_token, .. } = action else {
            return TxBlockAckResponseDisposition::NotAResponse;
        };
        let Some(agreement) = self
            .agreements
            .iter_mut()
            .find(|agreement| agreement.session.awaiting_dialog_token() == Some(dialog_token))
        else {
            return TxBlockAckResponseDisposition::StaleDialogToken(dialog_token);
        };
        let tid = agreement.tid;
        let response = agreement.session.on_response_action(action);
        agreement.attempts = 0;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                agreement.session.stop();
                agreement.negotiation = Negotiation::Closed;
                return TxBlockAckResponseDisposition::Unusable { tid, error };
            }
        };
        agreement.negotiation = if matches!(response, TxBlockAckResponse::Rejected(_)) {
            Negotiation::Closed
        } else {
            Negotiation::Idle
        };
        TxBlockAckResponseDisposition::Matched(TxBlockAckOriginatorResponse { tid, response })
    }

    /// Consume at most one negotiation whose response is overdue at `now`
    /// and queue its next attempt after the interval while attempts remain;
    /// its TID.
    pub fn expire_next(&mut self, now: Instant) -> Option<WmmUserPriority> {
        let interval = self.retry_interval;
        for agreement in self.agreements.iter_mut() {
            let Negotiation::Awaiting(alarm) = agreement.negotiation else {
                continue;
            };
            if now < alarm.deadline {
                continue;
            }
            agreement.negotiation = Negotiation::Idle;
            if agreement.session.on_alarm(alarm) == TxBlockAckAlarmed::Cancelled {
                agreement.retry(now, interval);
                return Some(agreement.tid);
            }
        }
        None
    }

    /// End the agreement or negotiation of `tid`, queueing nothing: a queued
    /// attempt or a closed TID stays as it is. What it ended.
    pub fn stop(&mut self, tid: WmmUserPriority) -> TxBlockAckEnded {
        self.agreement_mut(tid).end()
    }

    /// End every agreement and negotiation and drop every queued attempt;
    /// how many were operational or negotiating.
    pub fn stop_all(&mut self) -> u8 {
        let mut active = 0_u8;
        for agreement in self.agreements.iter_mut() {
            if agreement.session.operational().is_some()
                || matches!(agreement.negotiation, Negotiation::Awaiting(_))
            {
                active = active.saturating_add(1);
            }
            agreement.session.stop();
            agreement.negotiation = Negotiation::Idle;
            agreement.attempts = 0;
        }
        active
    }

    pub fn operational(&self, tid: WmmUserPriority) -> Option<OperationalTxBlockAck> {
        self.agreement(tid).session.operational()
    }

    /// The generation of `tid`'s session: with an operational agreement it
    /// names exactly that agreement.
    pub const fn generation(&self, tid: WmmUserPriority) -> u32 {
        self.agreement(tid).session.generation()
    }

    pub fn alarm(&self, tid: WmmUserPriority) -> Option<TxBlockAckAlarm> {
        match self.agreement(tid).negotiation {
            Negotiation::Awaiting(alarm) => Some(alarm),
            Negotiation::Idle | Negotiation::Due(_) | Negotiation::Closed => None,
        }
    }

    /// The earliest negotiation deadline.
    pub fn earliest_alarm_deadline(&self) -> Option<Instant> {
        self.agreements
            .iter()
            .filter_map(|agreement| match agreement.negotiation {
                Negotiation::Awaiting(alarm) => Some(alarm.deadline),
                Negotiation::Idle | Negotiation::Due(_) | Negotiation::Closed => None,
            })
            .min()
    }
}

impl Agreement {
    /// End its session, and with it the negotiation that is out: what ended.
    fn end(&mut self) -> TxBlockAckEnded {
        let ended = match self.session.operational() {
            Some(agreement) => TxBlockAckEnded::Agreement(agreement),
            None if self.session.is_awaiting() => TxBlockAckEnded::Negotiation,
            None => TxBlockAckEnded::Nothing,
        };
        self.session.stop();
        if let Negotiation::Awaiting(_) = self.negotiation {
            self.negotiation = Negotiation::Idle;
        }
        ended
    }

    /// Queue the next attempt `interval` after `now`, while one remains.
    /// The last one closes the TID.
    fn retry(&mut self, now: Instant, interval: Duration) {
        self.negotiation = if self.attempts == 0 {
            Negotiation::Closed
        } else {
            Negotiation::Due(now.saturating_add(interval))
        };
    }
}

#[cfg(test)]
mod tests;
