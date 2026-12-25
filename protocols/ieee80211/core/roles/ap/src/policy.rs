//! The application's numbers: every time and count the access point waits
//! by. The core names none of them; the crate's README lists the vendor's.

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_core_security_rsn::authenticator::RSN_AP_REPLAY_WINDOW;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::SaePolicy;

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
    /// given up: with its first transmission, no more than the answers a
    /// handshake awaits, by its type.
    pub handshake_repeats: Index<RSN_AP_REPLAY_WINDOW>,
    /// How long an authorized client may stay unheard.
    pub inactivity: Duration,
    /// How long a frame of the access point's with no deadline of its own may wait for the air.
    pub frame: Duration,
    /// How long a Probe Response may: who looks for a network listens on a channel no longer.
    pub answer: Duration,
    /// The numbers of the SAE exchanges of a WPA3 network.
    pub sae: SaePolicy,
    /// The numbers of the SA Query a WPA3 network asks its client by, when
    /// an association request comes in the client's name.
    pub sa_query: SaQueryNumbers,
}

/// The application's numbers, checked: every time is nonzero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicy(ApPolicyValues);

/// A time of the values is zero: they are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicyZeroTime;

impl ApPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// A time is zero.
    pub const fn new(values: ApPolicyValues) -> Result<Self, ApPolicyZeroTime> {
        if values.association.is_zero()
            || values.handshake_first.is_zero()
            || values.handshake_later.is_zero()
            || values.inactivity.is_zero()
            || values.frame.is_zero()
            || values.answer.is_zero()
            || values.sae.kept.is_zero()
            || values.sa_query.retry.is_zero()
            || values.sa_query.timeout.is_zero()
        {
            return Err(ApPolicyZeroTime);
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
    use oer_protocols_ieee80211_core_security_rsn::sae::anti_clogging::SaeTokenPeriod;

    #[test]
    fn a_policy_has_no_zero_time() {
        let values = ApPolicyValues {
            association: Duration::from_secs(1),
            handshake_first: Duration::from_millis(1),
            handshake_later: Duration::from_millis(2),
            handshake_repeats: Index::constant::<3>(),
            inactivity: Duration::from_secs(2),
            frame: Duration::from_millis(3),
            answer: Duration::from_millis(4),
            sae: SaePolicy {
                open: 0,
                kept: Duration::from_secs(3),
                token_period: SaeTokenPeriod::new(Duration::from_secs(60)).unwrap(),
            },
            sa_query: SaQueryNumbers {
                retry: Duration::from_millis(1),
                timeout: Duration::from_millis(2),
                requests: core::num::NonZeroU8::MIN,
            },
        };
        assert_eq!(
            ApPolicy::new(values).map(|policy| *policy.values()),
            Ok(values)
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
            ApPolicyValues {
                frame: Duration::ZERO,
                ..values
            },
            ApPolicyValues {
                answer: Duration::ZERO,
                ..values
            },
            ApPolicyValues {
                sae: SaePolicy {
                    kept: Duration::ZERO,
                    ..values.sae
                },
                ..values
            },
            ApPolicyValues {
                sa_query: SaQueryNumbers {
                    retry: Duration::ZERO,
                    ..values.sa_query
                },
                ..values
            },
            ApPolicyValues {
                sa_query: SaQueryNumbers {
                    timeout: Duration::ZERO,
                    ..values.sa_query
                },
                ..values
            },
        ] {
            assert_eq!(ApPolicy::new(zero), Err(ApPolicyZeroTime));
        }
    }
}
