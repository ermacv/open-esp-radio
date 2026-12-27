//! The application's numbers: every time and count the access point waits
//! by. The core names none of them; the crate's README lists the vendor's.

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_core_datapath::engine::GroupWindow;
use oer_protocols_ieee80211_core_security_rsn::authenticator::RSN_AP_REPLAY_WINDOW;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::SaePolicy;
use oer_protocols_ieee80211_core_upper_mac::block_ack::TxBlockAckPolicy;

/// Whether what goes to the clients may go in aggregates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientAgreements {
    /// Every frame goes alone, and no client is asked for an agreement.
    Nothing,
    /// Each client that can is asked, by this policy.
    By(&'static TxBlockAckPolicy),
}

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
    /// How long a client may sleep before it listens to a beacon, no longer than
    /// [`Self::inactivity`]: what comes for it is kept for as long. An association that asks for a
    /// longer Listen Interval is refused.
    pub sleep: Duration,
    /// How long a frame of the access point's with no deadline of its own may wait for the air.
    pub frame: Duration,
    /// How long a Probe Response may: who looks for a network listens on a channel no longer.
    pub answer: Duration,
    /// The most frames to everybody that go behind one DTIM beacon: the group's share of the air.
    pub group_window: GroupWindow,
    /// The numbers of the SAE exchanges of a WPA3 network.
    pub sae: SaePolicy,
    /// The numbers of the SA Query a WPA3 network asks its client by, when
    /// an association request comes in the client's name.
    pub sa_query: SaQueryNumbers,
    /// Whether it negotiates agreements for what it sends to its clients.
    pub agreements: ClientAgreements,
}

/// The application's numbers, checked: every time is nonzero, and a client is not given up while it
/// sleeps for as long as it may.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicy(ApPolicyValues);

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApPolicyRefused {
    /// A time of them is zero.
    ZeroTime,
    /// A client may sleep for longer than it may stay unheard.
    SleepPastInactivity,
}

impl ApPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// [`ApPolicyRefused`].
    pub const fn new(values: ApPolicyValues) -> Result<Self, ApPolicyRefused> {
        if values.association.is_zero()
            || values.handshake_first.is_zero()
            || values.handshake_later.is_zero()
            || values.inactivity.is_zero()
            || values.sleep.is_zero()
            || values.frame.is_zero()
            || values.answer.is_zero()
            || values.sae.kept.is_zero()
            || values.sa_query.retry.is_zero()
            || values.sa_query.timeout.is_zero()
        {
            return Err(ApPolicyRefused::ZeroTime);
        }
        if values.sleep.as_micros() > values.inactivity.as_micros() {
            return Err(ApPolicyRefused::SleepPastInactivity);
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

    const VALUES: ApPolicyValues = ApPolicyValues {
        association: Duration::from_secs(1),
        handshake_first: Duration::from_millis(1),
        handshake_later: Duration::from_millis(2),
        handshake_repeats: Index::constant::<3>(),
        inactivity: Duration::from_secs(2),
        sleep: Duration::from_secs(2),
        frame: Duration::from_millis(3),
        answer: Duration::from_millis(4),
        group_window: GroupWindow::new(core::num::NonZeroU8::MIN),
        sae: SaePolicy {
            open: 0,
            kept: Duration::from_secs(3),
            token_period: match SaeTokenPeriod::new(Duration::from_secs(60)) {
                Some(period) => period,
                None => panic!("it is some time"),
            },
        },
        sa_query: SaQueryNumbers {
            retry: Duration::from_millis(1),
            timeout: Duration::from_millis(2),
        },
        agreements: ClientAgreements::Nothing,
    };

    #[test]
    fn a_policy_has_no_zero_time() {
        let values = VALUES;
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
                sleep: Duration::ZERO,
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
            assert_eq!(ApPolicy::new(zero), Err(ApPolicyRefused::ZeroTime));
        }
    }

    /// A client that sleeps for as long as it may would be given up for its silence.
    #[test]
    fn a_client_may_sleep_no_longer_than_it_may_stay_unheard() {
        let values = ApPolicyValues {
            sleep: Duration::from_micros(2_000_001),
            ..VALUES
        };
        assert_eq!(
            ApPolicy::new(values),
            Err(ApPolicyRefused::SleepPastInactivity)
        );
    }
}
