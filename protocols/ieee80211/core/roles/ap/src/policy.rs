//! The application's numbers: every time and count the access point waits
//! by. The core names none of them; the crate's README lists the vendor's.

use oer_portable_time_values::NonZeroDuration;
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
    pub association: NonZeroDuration,
    /// How long the first transmission of a handshake message awaits its
    /// answer.
    pub handshake_first: NonZeroDuration,
    /// How long every later one does, and an acknowledged first Message 1.
    pub handshake_later: NonZeroDuration,
    /// How many times a handshake message is repeated before the client is
    /// given up: with its first transmission, no more than the answers a
    /// handshake awaits, by its type.
    pub handshake_repeats: Index<RSN_AP_REPLAY_WINDOW>,
    /// How long an authorized client may stay unheard.
    pub inactivity: NonZeroDuration,
    /// How long a client may sleep before it listens to a beacon, no longer than
    /// [`Self::inactivity`]: what comes for it is kept for as long. An association that asks for a
    /// longer Listen Interval is refused.
    pub sleep: NonZeroDuration,
    /// How long a frame of the access point's with no deadline of its own may wait for the air.
    pub frame: NonZeroDuration,
    /// How long a Probe Response may: who looks for a network listens on a channel no longer.
    pub answer: NonZeroDuration,
    /// The most frames to everybody that go behind one DTIM beacon: the group's share of the air.
    pub group_window: GroupWindow,
    /// The numbers of the SAE exchanges of a WPA3 network.
    pub sae: SaePolicy,
    /// The numbers of the SA Query a WPA3 network asks its client by, when
    /// an association request comes in the client's name.
    pub sa_query: SaQueryNumbers,
    /// How long an address is not told again that it has no link. The places for these are
    /// [`STRANGERS`](crate::machine::STRANGERS), so no more of them are told in this time, whoever asks.
    pub stranger: NonZeroDuration,
    /// Whether it negotiates agreements for what it sends to its clients.
    pub agreements: ClientAgreements,
    /// When a network that protects its links changes its group's keys.
    pub group_renewal: GroupRenewal,
}

/// When the keys of a network's group change: who was a member knows them.
///
/// A change costs two frames for each client that is open, so the time behind a leave is also what
/// bounds them where a client comes and goes without end: there is no more than one change in each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupRenewal {
    /// How long behind a client that left: who leaves until then is of the same change.
    pub behind_a_leave: NonZeroDuration,
    /// How long the same keys go at the most.
    pub every: NonZeroDuration,
}

/// The application's numbers, checked: a client is not given up while it sleeps for as long as it may.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApPolicy(ApPolicyValues);

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApPolicyRefused {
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
        if values.inactivity.get().is_shorter_than(values.sleep.get()) {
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
        association: NonZeroDuration::constant::<1_000_000>(),
        handshake_first: NonZeroDuration::constant::<1_000>(),
        handshake_later: NonZeroDuration::constant::<2_000>(),
        handshake_repeats: Index::constant::<3>(),
        inactivity: NonZeroDuration::constant::<2_000_000>(),
        sleep: NonZeroDuration::constant::<2_000_000>(),
        frame: NonZeroDuration::constant::<3_000>(),
        answer: NonZeroDuration::constant::<4_000>(),
        group_window: GroupWindow::new(core::num::NonZeroU8::MIN),
        sae: SaePolicy {
            open: 0,
            kept: NonZeroDuration::constant::<3_000_000>(),
            token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
        },
        sa_query: SaQueryNumbers {
            retry: NonZeroDuration::constant::<1_000>(),
            timeout: NonZeroDuration::constant::<2_000>(),
        },
        stranger: NonZeroDuration::constant::<1_000_000>(),
        agreements: ClientAgreements::Nothing,
        group_renewal: GroupRenewal {
            behind_a_leave: NonZeroDuration::constant::<500_000>(),
            every: NonZeroDuration::constant::<86_400_000_000>(),
        },
    };

    /// A client that sleeps for as long as it may would be given up for its silence.
    #[test]
    fn a_client_may_sleep_no_longer_than_it_may_stay_unheard() {
        assert!(ApPolicy::new(VALUES).is_ok(), "for as long it may");
        let values = ApPolicyValues {
            sleep: NonZeroDuration::constant::<2_000_001>(),
            ..VALUES
        };
        assert_eq!(
            ApPolicy::new(values),
            Err(ApPolicyRefused::SleepPastInactivity)
        );
    }
}
