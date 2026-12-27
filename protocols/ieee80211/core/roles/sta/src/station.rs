//! The application's reconnect policy of a station. The station itself is [`crate::machine`].

use oer_portable_time_values::{Duration, Monotonic, NonZeroDomainDuration};

/// A time the policy may not have as none.
type NonZeroDuration = NonZeroDomainDuration<Monotonic>;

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
        if maximum_retry_backoff
            .get()
            .is_shorter_than(initial_retry_backoff.get())
        {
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
        while remaining != 0 && delay.is_shorter_than(maximum) {
            delay = delay.saturating_mul(2).lesser(maximum);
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
