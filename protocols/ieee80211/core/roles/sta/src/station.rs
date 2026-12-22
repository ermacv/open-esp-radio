//! The application's station vocabulary: lifecycle stages, fault reasons
//! and the reconnect policy. The station itself is [`crate::machine`].

use oer_portable_values_time::{Duration, Monotonic, NonZeroDomainDuration};

/// A time the policy may not have as none.
type NonZeroDuration = NonZeroDomainDuration<Monotonic>;

/// The stage of the station's lifecycle a fault or a report names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaLifecycleStage {
    CandidateSelection,
    Authentication,
    Association,
    Security,
    Connected,
    Hardware,
}

/// Station phase whose transition faulted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaFaultPhase {
    /// The link had not connected in this attempt: it was joining, or
    /// entering its connection over a port it does not own.
    Attempt,
    /// Bringing up the connected epoch on hardware the station owns: its policy, driver, interrupts,
    /// static resources, transmit owner and security installation.
    Start,
    /// The running connected epoch.
    Connected,
    /// Returning the connected epoch's owners to the disconnected station.
    Teardown,
}

/// What a faulted transition could not prove.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaFaultCause {
    /// A hardware owner or a bounded hardware transaction.
    Hardware,
    /// Ownership of keys, packet numbers or replay state.
    Security,
    /// The connected policy derived from the association.
    Configuration,
    /// Static memory, queues or interrupt routes the phase needs.
    Resources,
    /// The radio's RF power state.
    RfState,
    /// The lower-MAC port the station is a client of was lost: it refused a
    /// lifecycle command, or a start or retune failed and stopped its radio.
    /// The station held no hardware; only the port's owner restores the
    /// port.
    PortLost,
}

/// Portable reason of a station fault: the backend's own fault type names
/// it, so every backend reports the same vocabulary to the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaFaultReason {
    pub phase: StaFaultPhase,
    pub cause: StaFaultCause,
}

impl StaFaultReason {
    pub const fn new(phase: StaFaultPhase, cause: StaFaultCause) -> Self {
        Self { phase, cause }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaReconnectPolicyError {
    ZeroAttemptLimit,
    /// The maximum of the retry backoff is shorter than its first value.
    RetryBackoffRange,
}

/// Bounded retry/backoff policy for one station service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaReconnectPolicy {
    attempt_limit: u16,
    initial_retry_backoff: NonZeroDuration,
    maximum_retry_backoff: NonZeroDuration,
    disconnect_backoff: NonZeroDuration,
}

impl StaReconnectPolicy {
    pub const fn new(
        attempt_limit: u16,
        initial_retry_backoff: NonZeroDuration,
        maximum_retry_backoff: NonZeroDuration,
        disconnect_backoff: NonZeroDuration,
    ) -> Result<Self, StaReconnectPolicyError> {
        if attempt_limit == 0 {
            return Err(StaReconnectPolicyError::ZeroAttemptLimit);
        }
        if maximum_retry_backoff.get().as_micros() < initial_retry_backoff.get().as_micros() {
            return Err(StaReconnectPolicyError::RetryBackoffRange);
        }
        Ok(Self {
            attempt_limit,
            initial_retry_backoff,
            maximum_retry_backoff,
            disconnect_backoff,
        })
    }

    pub const fn attempt_limit(self) -> u16 {
        self.attempt_limit
    }

    pub const fn disconnect_backoff(self) -> Duration {
        self.disconnect_backoff.get()
    }

    /// Exponential retry delay after `failed_attempt` attempts, capped by the
    /// policy's maximum.
    pub const fn retry_backoff(self, failed_attempt: u16) -> Duration {
        let maximum = self.maximum_retry_backoff.get();
        let mut delay = self.initial_retry_backoff.get();
        let mut remaining = failed_attempt.saturating_sub(1);
        while remaining != 0 && delay.as_micros() < maximum.as_micros() {
            delay = match delay.checked_mul(2) {
                Some(doubled) if doubled.as_micros() < maximum.as_micros() => doubled,
                Some(_) | None => maximum,
            };
            remaining = remaining.saturating_sub(1);
        }
        delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn millis(millis: u32) -> NonZeroDuration {
        NonZeroDuration::new(Duration::from_millis(millis)).unwrap()
    }

    #[test]
    fn a_retry_doubles_from_its_first_backoff_to_the_maximum() {
        let policy = StaReconnectPolicy::new(5, millis(250), millis(1_500), millis(40)).unwrap();
        for (failed, expected) in [
            (0, 250),
            (1, 250),
            (2, 500),
            (3, 1_000),
            (4, 1_500),
            (u16::MAX, 1_500),
        ] {
            assert_eq!(
                policy.retry_backoff(failed),
                Duration::from_millis(expected),
                "{failed}"
            );
        }
        assert_eq!(policy.disconnect_backoff(), Duration::from_millis(40));
        assert_eq!(policy.attempt_limit(), 5);
        // A backoff that cannot be doubled is the maximum.
        let longest = NonZeroDuration::new(Duration::from_micros(u64::MAX)).unwrap();
        let half = NonZeroDuration::new(Duration::from_micros(u64::MAX / 2 + 1)).unwrap();
        let policy = StaReconnectPolicy::new(1, half, longest, longest).unwrap();
        assert_eq!(policy.retry_backoff(2), longest.get());
    }

    #[test]
    fn a_policy_has_an_attempt_and_an_ordered_backoff() {
        assert_eq!(
            StaReconnectPolicy::new(0, millis(1), millis(1), millis(1)),
            Err(StaReconnectPolicyError::ZeroAttemptLimit)
        );
        assert_eq!(
            StaReconnectPolicy::new(1, millis(2), millis(1), millis(1)),
            Err(StaReconnectPolicyError::RetryBackoffRange)
        );
        assert!(StaReconnectPolicy::new(1, millis(1), millis(1), millis(1)).is_ok());
    }
}
