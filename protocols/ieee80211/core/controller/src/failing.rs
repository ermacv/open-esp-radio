//! The radio's own failures: how many in a row it may have, and what comes behind each.
//!
//! A role's attempts are the role's ([`crate::retry`]): with [`Attempts::Endless`](crate::retry::Attempts::Endless) a network that is
//! gone is sought for ever. A radio that does not start, or whose runs end by themselves, is no such network, and its
//! failures are counted here for all roles at once.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee80211_core_installation::keeper::NotStarted;

/// A failure of the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioFailure {
    /// It did not start.
    Start(NotStarted),
    /// Its run ended by itself.
    RunOver,
}

/// The values of a [`RadioPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RadioPolicyValues {
    /// The radio is off behind so many failures in a row.
    pub most: NonZeroU8,
    /// It is not asked to run sooner than this behind a failure.
    pub pause: Duration,
    /// From this failure in a row on, all that is under the port is taken down before the next run. Behind the
    /// last one it always is.
    pub down_from: NonZeroU8,
    /// A run that lasted so long ends the row.
    pub quiet: NonZeroDuration,
}

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioPolicyError {
    /// The radio is off before the failure from which it is to be taken down.
    DownBehindTheLast,
}

/// The application's policy of a radio that fails, checked.
///
/// ```compile_fail,E0080
/// use core::num::NonZeroU8;
/// use oer_portable_time_values::{Duration, NonZeroDuration};
/// use oer_protocols_ieee80211_core_controller::failing::{RadioPolicy, RadioPolicyValues};
/// const POLICY: RadioPolicy = match RadioPolicy::new(RadioPolicyValues {
///     most: NonZeroU8::new(3).unwrap(),
///     pause: Duration::from_millis(100),
///     down_from: NonZeroU8::new(4).unwrap(),
///     quiet: NonZeroDuration::constant::<60_000_000>(),
/// }) {
///     Ok(policy) => policy,
///     Err(_) => panic!("it is taken down before the last failure or behind it"),
/// };
/// let _ = POLICY;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RadioPolicy(RadioPolicyValues);

impl RadioPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// [`RadioPolicyError`].
    pub const fn new(values: RadioPolicyValues) -> Result<Self, RadioPolicyError> {
        if values.down_from.get() > values.most.get() {
            return Err(RadioPolicyError::DownBehindTheLast);
        }
        Ok(Self(values))
    }
}

/// All that is under the port is down: the next run begins with the whole start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IsDown;

/// The failures since the radio last did what it was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row {
    Nothing,
    /// So many, and no run stands behind the last one.
    Of(NonZeroU8),
    /// So many, and the run behind the last one ends the row, if it lasts until then.
    Runs(NonZeroU8, Instant),
}

/// What holds the next run back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Held {
    Nothing,
    /// The pause, until then.
    Pauses(Instant),
    /// The same, and all under the port is to be taken down.
    GoesDown(Instant),
    /// That was asked, and its end follows.
    AwaitsDown(Instant),
}

/// What a failure of the radio comes to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "behind the last one every role is given up"]
pub(crate) enum Verdict {
    /// It may be asked to run from then on.
    Again(Instant),
    /// It was the last one.
    Off,
}

/// What the controller knows of the radio's failures.
///
/// **A radio that is off is no state**: everything under it is taken down, the row is over and nobody wants it.
/// The next command that does makes the whole start.
pub(crate) struct Failing {
    policy: &'static RadioPolicy,
    row: Row,
    held: Held,
}

impl Failing {
    pub(crate) const fn new(policy: &'static RadioPolicy) -> Self {
        Self {
            policy,
            row: Row::Nothing,
            held: Held::Nothing,
        }
    }

    /// The radio failed at `now`.
    pub(crate) fn failed(&mut self, now: Instant) -> Verdict {
        let RadioPolicyValues {
            most,
            pause,
            down_from,
            quiet: _,
        } = self.policy.0;
        let failures = match self.row {
            Row::Of(before) => before.saturating_add(1),
            Row::Runs(before, over) if now < over => before.saturating_add(1),
            Row::Nothing | Row::Runs(..) => NonZeroU8::MIN,
        };
        if failures >= most {
            self.row = Row::Nothing;
            self.held = Held::GoesDown(now);
            return Verdict::Off;
        }
        self.row = Row::Of(failures);
        let again = now.saturating_add(pause);
        self.held = if failures >= down_from {
            Held::GoesDown(again)
        } else {
            Held::Pauses(again)
        };
        Verdict::Again(again)
    }

    /// A run stands since `now`.
    pub(crate) fn started(&mut self, now: Instant) {
        if let Row::Of(failures) = self.row {
            let quiet = self.policy.0.quiet.get();
            self.row = Row::Runs(failures, now.saturating_add(quiet));
        }
    }

    /// A run ended as it was asked to: the radio did what it was for.
    pub(crate) const fn halted(&mut self) {
        self.row = Row::Nothing;
    }

    /// Whether all under the port is to be taken down now: it says so once.
    pub(crate) const fn goes_down(&mut self) -> bool {
        if let Held::GoesDown(again) = self.held {
            self.held = Held::AwaitsDown(again);
            true
        } else {
            false
        }
    }

    /// It is down.
    pub(crate) const fn is_down(&mut self, IsDown: IsDown) {
        if let Held::AwaitsDown(again) = self.held {
            self.held = Held::Pauses(again);
        }
    }

    pub(crate) const fn awaits_down(&self) -> bool {
        matches!(self.held, Held::AwaitsDown(_))
    }

    /// Act on a pause that is over at `now`.
    pub(crate) fn due(&mut self, now: Instant) {
        if let Held::Pauses(again) = self.held
            && again <= now
        {
            self.held = Held::Nothing;
        }
    }

    /// When a pause ends.
    pub(crate) const fn deadline(&self) -> Option<Instant> {
        match self.held {
            Held::Pauses(again) => Some(again),
            // The end of the taking down is an input.
            Held::Nothing | Held::GoesDown(_) | Held::AwaitsDown(_) => None,
        }
    }

    /// Until when the next run is held back; `None` when nothing holds it.
    pub(crate) const fn holds(&self) -> Option<Instant> {
        match self.held {
            Held::Nothing => None,
            Held::Pauses(again) | Held::GoesDown(again) | Held::AwaitsDown(again) => Some(again),
        }
    }
}

#[cfg(test)]
mod tests;
