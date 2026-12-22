//! The application's numbers: every time and count the access point waits
//! by. The core names none of them; the crate's README lists the vendor's.

use oer_portable_time::Duration;
use oer_protocols_ieee80211_core_security_rsn::authenticator::RSN_AP_REPLAY_WINDOW;

/// The values of an [`ApPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicyValues {
    /// How long a client that authenticated may take to associate, and an
    /// accepted association to hear its response.
    pub association: Duration,
    /// How long the first transmission of a handshake message awaits its
    /// answer.
    pub handshake_first: Duration,
    /// How long every later one does, and an acknowledged first Message 1.
    pub handshake_later: Duration,
    /// How many times a handshake message is repeated before the client is
    /// given up.
    pub handshake_repeats: u8,
    /// How long an authorized client may stay unheard.
    pub inactivity: Duration,
}

/// The application's numbers, checked: every time is nonzero, and each
/// transmission of a handshake message stays awaited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicy(ApPolicyValues);

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApPolicyError {
    /// A time is zero.
    ZeroTime,
    /// The first transmission and its repeats are more than the answers a
    /// handshake awaits ([`RSN_AP_REPLAY_WINDOW`]).
    TooManyRepeats,
}

impl ApPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// A value is out of its range.
    pub const fn new(values: ApPolicyValues) -> Result<Self, ApPolicyError> {
        if values.association.as_micros() == 0
            || values.handshake_first.as_micros() == 0
            || values.handshake_later.as_micros() == 0
            || values.inactivity.as_micros() == 0
        {
            return Err(ApPolicyError::ZeroTime);
        }
        if values.handshake_repeats as usize >= RSN_AP_REPLAY_WINDOW {
            return Err(ApPolicyError::TooManyRepeats);
        }
        Ok(Self(values))
    }

    /// Its values.
    pub const fn values(&self) -> &ApPolicyValues {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_has_no_zero_time_and_no_repeat_outside_the_awaited_window() {
        let values = ApPolicyValues {
            association: Duration::from_secs(1),
            handshake_first: Duration::from_millis(1),
            handshake_later: Duration::from_millis(2),
            handshake_repeats: 3,
            inactivity: Duration::from_secs(2),
        };
        assert_eq!(
            ApPolicy::new(values).map(|policy| *policy.values()),
            Ok(values)
        );
        assert_eq!(
            ApPolicy::new(ApPolicyValues {
                handshake_repeats: 4,
                ..values
            }),
            Err(ApPolicyError::TooManyRepeats)
        );
        for zero in [
            ApPolicyValues {
                association: Duration::ZERO,
                ..values
            },
            ApPolicyValues {
                handshake_first: Duration::ZERO,
                ..values
            },
            ApPolicyValues {
                handshake_later: Duration::ZERO,
                ..values
            },
            ApPolicyValues {
                inactivity: Duration::ZERO,
                ..values
            },
        ] {
            assert_eq!(ApPolicy::new(zero), Err(ApPolicyError::ZeroTime));
        }
    }
}
