//! The Open System authentication of a join: its attempts, their deadline and what ends it.

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::station::{
    StaDisconnect, parse_open_authentication_response, parse_sta_disconnect,
};
use oer_protocols_ieee80211_wire::status::StatusCode;

use super::STA_RESPONSE_TIMEOUT;

/// How many requests a join sends at the most.
pub const STA_AUTHENTICATION_ATTEMPT_LIMIT: u8 = 3;

/// Why the authentication ended without its success.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaAuthenticationFailure {
    /// No request was heard or answered in time.
    Timeout,
    /// The time until when the answer is awaited does not fit the clock.
    DeadlineOverflow,
    PeerDisconnect(StaDisconnect),
    Rejected {
        status_code: StatusCode,
    },
}

/// What an input made of the authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum StaAuthenticationEvent {
    /// It goes on, changed or not: ask whether it owes a request.
    Going,
    /// The access point took the station, and the authentication is over.
    Authenticated,
    /// The authentication is over.
    Failed(StaAuthenticationFailure),
}

/// Where the last request stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum At {
    /// The next one is to go.
    Owed,
    /// It is on its way.
    Out,
    /// It was heard, and its answer is awaited until then.
    Heard(Instant),
    /// The authentication is over: it owes nothing and takes nothing.
    Over,
}

/// One Open System authentication. It changes where it lies.
///
/// A request that nobody heard or answered in time, or that the access point answered with a
/// disconnection, is sent again, [`STA_AUTHENTICATION_ATTEMPT_LIMIT`] times in all. One that was
/// refused is not.
///
/// The end of a request is of the one that is out: the station has one block for its frames, so the
/// next request goes behind the last one's end.
///
/// SOURCE(esp32s31): complete `libnet80211.a[ieee80211_sta.o]::
/// ieee80211_sta_new_state` ordinary Authentication branch arms the 1,000-ms
/// state timer. The limit of three attempts is ours.
#[derive(Debug)]
pub struct StaOpenAuthentication {
    /// The requests that went.
    sent: u8,
    at: At,
}

impl StaOpenAuthentication {
    /// Its first request is owed.
    pub const fn new() -> Self {
        Self {
            sent: 0,
            at: At::Owed,
        }
    }

    /// Whether a request is to go.
    pub const fn owes_request(&self) -> bool {
        matches!(self.at, At::Owed)
    }

    /// A request that was owed goes.
    pub const fn request_goes(&mut self) {
        if self.owes_request() {
            self.sent = self.sent.saturating_add(1);
            self.at = At::Out;
        }
    }

    /// The access point acknowledged the request that is out, at `now`.
    pub fn request_heard(&mut self, now: Instant) -> StaAuthenticationEvent {
        if self.at != At::Out {
            return StaAuthenticationEvent::Going;
        }
        match now.checked_add(STA_RESPONSE_TIMEOUT) {
            Some(until) => {
                self.at = At::Heard(until);
                StaAuthenticationEvent::Going
            }
            None => self.fails(StaAuthenticationFailure::DeadlineOverflow),
        }
    }

    /// Nobody acknowledged the request that is out.
    pub const fn request_unheard(&mut self) -> StaAuthenticationEvent {
        match self.at {
            At::Out => self.again(StaAuthenticationFailure::Timeout),
            At::Owed | At::Heard(_) | At::Over => StaAuthenticationEvent::Going,
        }
    }

    /// Whether a request is out.
    pub const fn request_out(&self) -> bool {
        matches!(self.at, At::Out)
    }

    /// Until when the answer is awaited, if one is.
    pub const fn next_deadline(&self) -> Option<Instant> {
        match self.at {
            At::Heard(until) => Some(until),
            At::Owed | At::Out | At::Over => None,
        }
    }

    /// The access point did not answer in time, when it is `now`.
    pub fn on_deadline(&mut self, now: Instant) -> StaAuthenticationEvent {
        if self.next_deadline().is_some_and(|until| until <= now) {
            self.again(StaAuthenticationFailure::Timeout)
        } else {
            StaAuthenticationEvent::Going
        }
    }

    /// Take one received management frame. Before a request went nothing is of this authentication.
    pub fn observe_management_frame(
        &mut self,
        frame: &[u8],
        local: OwnAddress,
        bssid: Bssid,
    ) -> StaAuthenticationEvent {
        if matches!(self.at, At::Owed | At::Over) {
            return StaAuthenticationEvent::Going;
        }
        if let Some(disconnect) = parse_sta_disconnect(frame, local, bssid) {
            return self.again(StaAuthenticationFailure::PeerDisconnect(disconnect));
        }
        let Some(response) = parse_open_authentication_response(frame, local.get(), bssid.get())
        else {
            return StaAuthenticationEvent::Going;
        };
        if response.status_code == StatusCode::SUCCESS {
            self.at = At::Over;
            StaAuthenticationEvent::Authenticated
        } else {
            self.fails(StaAuthenticationFailure::Rejected {
                status_code: response.status_code,
            })
        }
    }

    /// The attempt ended with `failure`: the next request is owed, or none is left.
    const fn again(&mut self, failure: StaAuthenticationFailure) -> StaAuthenticationEvent {
        if self.sent < STA_AUTHENTICATION_ATTEMPT_LIMIT {
            self.at = At::Owed;
            StaAuthenticationEvent::Going
        } else {
            self.fails(failure)
        }
    }

    const fn fails(&mut self, failure: StaAuthenticationFailure) -> StaAuthenticationEvent {
        self.at = At::Over;
        StaAuthenticationEvent::Failed(failure)
    }
}

impl Default for StaOpenAuthentication {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
