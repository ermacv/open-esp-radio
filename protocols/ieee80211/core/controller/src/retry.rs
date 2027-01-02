//! How often what failed is tried again, and after what pause.

use core::num::NonZeroU16;

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};

use crate::On;

/// How many failures in a row a role may have before it is given up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attempts {
    /// It is never given up: a device that nobody attends finds its network again however long that
    /// was gone.
    Endless,
    /// So many, the first one counted.
    AtMost(NonZeroU16),
}

/// The values of a [`RetryPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryPolicyValues {
    pub attempts: Attempts,
    /// The pause behind the first failure. Each further one doubles it.
    pub first: NonZeroDuration,
    /// The longest pause.
    pub longest: Duration,
}

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryPolicyError {
    /// The longest pause is shorter than the first.
    LongestBelowFirst,
}

/// The application's policy of a role that failed, checked. Each role has its own value.
///
/// ```compile_fail,E0080
/// use oer_portable_time_values::{Duration, NonZeroDuration};
/// use oer_protocols_ieee80211_core_controller::retry::{Attempts, RetryPolicy, RetryPolicyValues};
/// const POLICY: RetryPolicy = match RetryPolicy::new(RetryPolicyValues {
///     attempts: Attempts::Endless,
///     first: NonZeroDuration::constant::<2_000_000>(),
///     longest: Duration::from_secs(1),
/// }) {
///     Ok(policy) => policy,
///     Err(_) => panic!("the longest pause is the first at least"),
/// };
/// let _ = POLICY;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryPolicy(RetryPolicyValues);

impl RetryPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// [`RetryPolicyError`].
    pub const fn new(values: RetryPolicyValues) -> Result<Self, RetryPolicyError> {
        if values.longest.is_shorter_than(values.first.get()) {
            return Err(RetryPolicyError::LongestBelowFirst);
        }
        Ok(Self(values))
    }

    /// The pause behind the last of `failures` in a row; `None` when no attempt is left.
    pub(crate) const fn pause(&self, failures: Failures) -> Option<Duration> {
        if let Attempts::AtMost(most) = self.0.attempts
            && failures.0 >= most.get()
        {
            return None;
        }
        let longest = self.0.longest;
        let mut pause = self.0.first.get();
        let mut doublings = failures.0.saturating_sub(1);
        // It reaches the longest in as many steps as the ratio has bits, or stands there.
        while doublings != 0 && pause.is_shorter_than(longest) {
            pause = pause.saturating_mul(2).lesser(longest);
            doublings = doublings.saturating_sub(1);
        }
        Some(pause)
    }
}

/// How many attempts of a role failed since one last came to what it was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Failures(u16);

impl Failures {
    pub(crate) const NONE: Self = Self(0);

    /// One more. Past the counter's end it stands there: only an endless policy comes so far.
    pub(crate) const fn one_more(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// What the application wants of a role.
#[derive(Debug)]
pub(crate) enum Wish<N> {
    /// Nothing.
    Down,
    /// It is to run with `network`, `failures` behind it, and is tried `at` this. Each attempt is lent the network, so there
    /// is none without one.
    Up {
        network: N,
        failures: Failures,
        at: Tries,
    },
}

/// When a role is tried.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tries {
    /// As soon as may be, or it is being tried, or it runs.
    Now,
    /// Not before.
    From(Instant),
}

impl<N> Wish<N> {
    /// To run with `network`, from the first attempt on.
    pub(crate) const fn up(network: N) -> Self {
        Self::Up {
            network,
            failures: Failures::NONE,
            at: Tries::Now,
        }
    }

    pub(crate) const fn is_down(&self) -> bool {
        matches!(self, Self::Down)
    }

    /// Whether the pause of a role that failed is over at `now`; then it is tried.
    pub(crate) fn is_due(&mut self, now: Instant) {
        if let Self::Up { at, .. } = self
            && let Tries::From(from) = *at
            && from <= now
        {
            *at = Tries::Now;
        }
    }

    /// When a pause ends.
    pub(crate) const fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Up {
                at: Tries::From(from),
                ..
            } => Some(*from),
            Self::Down | Self::Up { at: Tries::Now, .. } => None,
        }
    }

    /// It runs: its failures are forgotten.
    pub(crate) const fn runs(&mut self) {
        if let Self::Up { failures, .. } = self {
            *failures = Failures::NONE;
        }
    }

    /// An attempt failed, or what ran is over, at `now`. One failure spends one attempt: what comes of
    /// it while the pause runs already counts for nothing. Of one that ran the pause is `behind_a_run`,
    /// where the role has such a value, and none is over while the radio's lasts.
    pub(crate) fn failed(
        &mut self,
        now: Instant,
        on: On,
        policy: &RetryPolicy,
        behind_a_run: Option<Duration>,
    ) -> Failed {
        let Self::Up {
            failures,
            at: at @ Tries::Now,
            ..
        } = self
        else {
            return Failed::Counted;
        };
        *failures = failures.one_more();
        match policy.pause(*failures) {
            Some(pause) => {
                let own = now.saturating_add(match behind_a_run {
                    Some(own) => own,
                    None => pause,
                });
                let again = match on {
                    On::Pauses(until) => own.max(until),
                    On::Runs | On::Off => own,
                };
                *at = Tries::From(again);
                Failed::Again(again)
            }
            None => {
                *self = Self::Down;
                Failed::GivenUp
            }
        }
    }
}

/// What a failure comes to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failed {
    /// It was counted before, or nobody wants the role.
    Counted,
    /// It is tried again from then on.
    Again(Instant),
    /// No attempt is left.
    GivenUp,
}

#[cfg(test)]
mod tests;
