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

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};

/// The numbers of an association, the application's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaAssociationPolicy {
    /// How long the answer is awaited, from the acknowledgement of the request on. One that was heard is not repeated before:
    /// an access point that still has an association of the station takes that down first, and a second request would cross
    /// its answer. SOURCE: run station-fails-1798837485317217293, 2027-01-01: 147 to 203 ms; of three answers that a repeat
    /// at 200 ms crossed two had no Message 1 behind them.
    pub answer: NonZeroDuration,
    /// How many requests there are in all, and as many behind a comeback: one that nobody heard, or nobody answered in time,
    /// is followed by the next.
    pub requests: NonZeroU8,
    /// The longest comeback time of a temporary refusal that is waited for.
    pub comeback: ComebackTime,
    /// How long after the named comeback time the station comes back.
    pub comeback_margin: ComebackTime,
}

/// Protocol-level reason why an Association epoch ended unsuccessfully.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaAssociationFailure {
    /// No request was heard or answered in time.
    Timeout,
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

/// The association of a join: its requests, their answer's time and what ends it. It changes where it
/// lies: it says whether it owes a request, takes each management frame of the
/// access point, and names the instant at which it is to be asked next
/// ([`Self::next_deadline`]). Behind its success or its failure nothing more is asked of it.
///
/// The end of a request is of the one that is out: the station has one block for its frames, so the
/// next request goes behind the last one's end.
#[derive(Debug)]
pub struct StaAssociationRuntime {
    local: OwnAddress,
    bssid: Bssid,
    security: LinkProtection,
    /// The requests that are left behind the last one.
    left: u8,
    at: At,
    refusal: Refusal,
}

/// Where the last request stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum At {
    /// The next one is to go.
    Owed,
    /// The access point put the station off, and the next one is to go then.
    PutOff(Instant),
    /// It is on its way.
    Out,
    /// It was heard, and its answer is awaited until then.
    Heard(Instant),
}

/// Whether the access point refused the station for a while already.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    None,
    Once,
}

impl StaAssociationRuntime {
    /// Its first request is owed.
    pub const fn new(
        local: OwnAddress,
        bssid: Bssid,
        security: LinkProtection,
        policy: &StaAssociationPolicy,
    ) -> Self {
        Self {
            local,
            bssid,
            security,
            left: policy.requests.get(),
            at: At::Owed,
            refusal: Refusal::None,
        }
    }

    /// Whether a request is to go at `now`.
    pub fn owes_request(&self, now: Instant) -> bool {
        match self.at {
            At::Owed => true,
            At::PutOff(until) => until <= now,
            At::Out | At::Heard(_) => false,
        }
    }

    /// A request that was owed goes at `now`.
    pub fn request_goes(&mut self, now: Instant) {
        if self.owes_request(now) {
            self.left = self.left.saturating_sub(1);
            self.at = At::Out;
        }
    }

    /// The access point acknowledged the request that is out, at `now`: its answer is awaited for `within`.
    pub fn request_heard(&mut self, now: Instant, within: Duration) {
        if self.at == At::Out {
            self.at = At::Heard(now.saturating_add(within));
        }
    }

    /// Nobody acknowledged the request that is out.
    ///
    /// # Errors
    ///
    /// The association is over: no request is left.
    pub const fn request_unheard(&mut self) -> Result<(), StaAssociationFailure> {
        match self.at {
            At::Out => self.again(),
            At::Owed | At::PutOff(_) | At::Heard(_) => Ok(()),
        }
    }

    /// Whether a request is out.
    pub const fn request_out(&self) -> bool {
        matches!(self.at, At::Out)
    }

    /// When the association is to be asked next: at the end of a comeback's wait, or of an answer's.
    pub const fn next_deadline(&self) -> Option<Instant> {
        match self.at {
            At::PutOff(until) | At::Heard(until) => Some(until),
            At::Owed | At::Out => None,
        }
    }

    /// The access point did not answer in time, or the time came to which it put the station off, when it is `now`. The
    /// request is owed then, and its time asks for nothing more: the last one may still be out.
    ///
    /// # Errors
    ///
    /// The association is over: no request is left.
    pub fn on_deadline(&mut self, now: Instant) -> Result<(), StaAssociationFailure> {
        match self.at {
            At::Heard(until) if until <= now => self.again(),
            At::PutOff(until) if until <= now => {
                self.at = At::Owed;
                Ok(())
            }
            At::Heard(_) | At::Owed | At::PutOff(_) | At::Out => Ok(()),
        }
    }

    /// The next request is owed, if one is left.
    const fn again(&mut self) -> Result<(), StaAssociationFailure> {
        if self.left == 0 {
            return Err(StaAssociationFailure::Timeout);
        }
        self.at = At::Owed;
        Ok(())
    }

    /// Classify one extracted management frame for the selected peer,
    /// received at `now`. An answer may come before its request's end is told.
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
    /// with as many requests as at first, as the vendor's `sta_recv_assoc` does: it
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
        if self.refusal == Refusal::Once || comeback > policy.comeback {
            return Self::fail(StaAssociationFailure::ComebackRefused { comeback });
        }
        // The station waits on its own clock, the image's monotonic time.
        let wait = comeback
            .span::<oer_portable_time_values::Monotonic>()
            .saturating_add(policy.comeback_margin.span());
        self.refusal = Refusal::Once;
        self.left = policy.requests.get();
        self.at = At::PutOff(now.saturating_add(wait));
        StaAssociationEvent::Going
    }

    const fn fail(failure: StaAssociationFailure) -> StaAssociationEvent {
        StaAssociationEvent::Failed { failure }
    }
}

#[cfg(test)]
mod tests;
