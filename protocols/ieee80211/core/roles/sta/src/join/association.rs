//! Association epoch, retransmission schedule and terminal response policy.

use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::status::StatusCode;
use oer_protocols_ieee80211_wire::tsf::ComebackTime;
use oer_protocols_ieee80211_wire::{
    security::LinkProtection,
    station::{
        AssociationResponse, StaDisconnect, parse_association_response, parse_sta_disconnect,
    },
};

use oer_portable_time_values::{Duration, Instant};

/// The times of an association, the application's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaAssociationPolicy {
    /// How long the answer is awaited, from the first request on.
    pub answer: Duration,
    /// The time from one request to the next, while the answer is awaited.
    pub retry: Duration,
    /// The longest comeback time of a temporary refusal that is waited for.
    pub comeback: ComebackTime,
    /// How long after the named comeback time the station comes back.
    pub comeback_margin: ComebackTime,
}

impl StaAssociationPolicy {
    /// When the `ordinal`th request (from one) of an epoch is due, measured
    /// from the epoch's start, while it falls before the epoch's deadline.
    pub const fn offset(&self, ordinal: u16) -> Option<Duration> {
        if ordinal == 0 {
            return None;
        }
        let offset = self
            .retry
            .saturating_mul((ordinal as u64).saturating_sub(1));
        if offset.is_shorter_than(self.answer) {
            Some(offset)
        } else {
            None
        }
    }
}

/// One uniquely numbered Association transmission inside a state epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaAssociationAttempt {
    pub ordinal: u16,
    /// When the request was due, from the start of its epoch.
    pub offset: Duration,
}

/// Protocol-level reason why an Association epoch ended unsuccessfully.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaAssociationFailure {
    Timeout,
    /// The complete response/comeback deadline cannot fit monotonic time.
    DeadlineOverflow,
    PeerDisconnect(StaDisconnect),
    Rejected {
        status_code: StatusCode,
    },
    /// The access point refused the association temporarily with a comeback
    /// time the station does not wait for: longer than its policy's, or a second
    /// refusal after the station already came back once.
    ComebackRefused {
        comeback: ComebackTime,
    },
    /// A successful response contradicted the exact security mode selected
    /// from the scan record. Treating this as association success would make
    /// the following key/plaintext transition an implicit downgrade.
    SecurityModeMismatch,
}

/// Result of observing a management frame.
#[derive(Debug)]
#[must_use]
pub enum StaAssociationEvent {
    /// It goes on, changed or not.
    Going,
    Associated {
        response: AssociationResponse,
    },
    Failed {
        failure: StaAssociationFailure,
    },
}

/// What the association asks for at one instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum StaAssociationPoll {
    Idle,
    /// Send this Association Request now.
    Transmit(StaAssociationAttempt),
    Failed {
        failure: StaAssociationFailure,
    },
}

/// The association of a join: its requests, their deadline and what ends it. It changes where it
/// lies: it is asked at each instant for the request that is due, takes each management frame of the
/// access point, and names the instant at which it is to be asked next
/// ([`Self::next_deadline`]). Behind its success or its failure nothing more is asked of it.
#[derive(Debug)]
pub struct StaAssociationRuntime {
    local: OwnAddress,
    bssid: Bssid,
    security: LinkProtection,
    stage: AssociationStage,
}

#[derive(Debug)]
enum AssociationStage {
    Initial(RequestEpoch),
    /// The one behind a temporary refusal, which starts at its comeback time.
    Returned(RequestEpoch),
}

#[derive(Clone, Copy, Debug)]
struct RequestEpoch {
    start: Instant,
    deadline: Instant,
    sent: u16,
}

impl RequestEpoch {
    const fn new(
        start: Instant,
        policy: &StaAssociationPolicy,
    ) -> Result<Self, StaAssociationFailure> {
        let Some(deadline) = start.checked_add(policy.answer) else {
            return Err(StaAssociationFailure::DeadlineOverflow);
        };
        Ok(Self {
            start,
            deadline,
            sent: 0,
        })
    }

    fn next_deadline(&self, policy: &StaAssociationPolicy) -> Instant {
        policy.offset(self.sent.saturating_add(1)).map_or(
            self.deadline,
            // Construction checked the whole deadline. Every
            // offset is strictly smaller, so this addition cannot saturate.
            |offset| self.start.saturating_add(offset),
        )
    }
}

impl StaAssociationRuntime {
    pub const fn new(
        local: OwnAddress,
        bssid: Bssid,
        security: LinkProtection,
        now: Instant,
        policy: &StaAssociationPolicy,
    ) -> Result<Self, StaAssociationFailure> {
        let epoch = match RequestEpoch::new(now, policy) {
            Ok(epoch) => epoch,
            Err(error) => return Err(error),
        };
        Ok(Self {
            local,
            bssid,
            security,
            stage: AssociationStage::Initial(epoch),
        })
    }

    /// Advance to `now`: expire the epoch started at construction, or say when a new request is due.
    pub fn poll(&mut self, now: Instant, policy: &StaAssociationPolicy) -> StaAssociationPoll {
        let epoch = match &mut self.stage {
            AssociationStage::Initial(epoch) | AssociationStage::Returned(epoch) => epoch,
        };
        if now >= epoch.deadline {
            return StaAssociationPoll::Failed {
                failure: StaAssociationFailure::Timeout,
            };
        }
        let ordinal = epoch.sent.saturating_add(1);
        match policy.offset(ordinal) {
            Some(offset) if now >= epoch.next_deadline(policy) => {
                epoch.sent = ordinal;
                StaAssociationPoll::Transmit(StaAssociationAttempt { ordinal, offset })
            }
            _ => StaAssociationPoll::Idle,
        }
    }

    /// When the association next needs a poll: the end of a comeback wait,
    /// the next scheduled request or the epoch's deadline.
    pub fn next_deadline(&self, policy: &StaAssociationPolicy) -> Instant {
        match &self.stage {
            AssociationStage::Initial(epoch) | AssociationStage::Returned(epoch) => {
                epoch.next_deadline(policy)
            }
        }
    }

    /// The state deadline remains active while a request waits for a TX
    /// credit. A retry's earlier due time is not a wake source in that wait.
    pub(crate) fn response_deadline(&self) -> Instant {
        match &self.stage {
            AssociationStage::Initial(epoch) | AssociationStage::Returned(epoch) => epoch.deadline,
        }
    }

    /// Classify one extracted management frame for the selected peer,
    /// received at `now`.
    pub fn observe_management_frame(
        &mut self,
        frame: &[u8],
        now: Instant,
        policy: &StaAssociationPolicy,
    ) -> StaAssociationEvent {
        if let Some(disconnect) = parse_sta_disconnect(frame, self.local, self.bssid) {
            return Self::fail(StaAssociationFailure::PeerDisconnect(disconnect));
        }
        let Some(response) = parse_association_response(frame, self.local.get(), self.bssid.get())
        else {
            return StaAssociationEvent::Going;
        };
        if response.status_code == StatusCode::REFUSED_TEMPORARILY
            && let Some(comeback) = response.association_comeback
        {
            return self.come_back(comeback, now, policy);
        }
        if response.status_code != StatusCode::SUCCESS {
            return Self::fail(StaAssociationFailure::Rejected {
                status_code: response.status_code,
            });
        }
        if !response.matches_security(self.security) {
            return Self::fail(StaAssociationFailure::SecurityModeMismatch);
        }
        StaAssociationEvent::Associated { response }
    }

    /// Wait out one temporary refusal, then send a fresh Association Request
    /// under a fresh deadline, as the vendor's `sta_recv_assoc` does: it
    /// disarms the association timer and arms `sta_assoc_comeback` for the
    /// comeback time and a margin. A second refusal, or one longer than the
    /// policy waits for, ends the association.
    ///
    /// SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_sta.o]::
    /// sta_recv_assoc` and `sta_assoc_comeback`.
    fn come_back(
        &mut self,
        comeback: ComebackTime,
        now: Instant,
        policy: &StaAssociationPolicy,
    ) -> StaAssociationEvent {
        if !matches!(self.stage, AssociationStage::Initial(_)) || comeback > policy.comeback {
            return Self::fail(StaAssociationFailure::ComebackRefused { comeback });
        }
        // The station waits on its own clock, the image's monotonic time.
        let wait = comeback
            .span::<oer_portable_time_values::Monotonic>()
            .saturating_add(policy.comeback_margin.span());
        let Some(until) = now.checked_add(wait) else {
            return Self::fail(StaAssociationFailure::DeadlineOverflow);
        };
        let epoch = match RequestEpoch::new(until, policy) {
            Ok(epoch) => epoch,
            Err(error) => return Self::fail(error),
        };
        self.stage = AssociationStage::Returned(epoch);
        StaAssociationEvent::Going
    }

    const fn fail(failure: StaAssociationFailure) -> StaAssociationEvent {
        StaAssociationEvent::Failed { failure }
    }
}

#[cfg(test)]
mod tests;
