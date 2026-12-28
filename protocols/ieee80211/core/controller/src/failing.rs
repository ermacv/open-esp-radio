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

/// What holds the next run back, and with it where the right `D` to have all under the port taken down is.
enum Held<D> {
    Nothing(D),
    /// The pause, until then.
    Pauses(Instant, D),
    /// The same, and all under the port is to be taken down.
    GoesDown(Instant, D),
    /// That was asked, and its end brings the right back.
    AwaitsDown(Instant),
    /// The controller is over and gave the right back; and what lies here while a step has the right.
    Given,
}

/// What comes before the next run, beside its pause.
enum First {
    Nothing,
    /// All under the port is taken down.
    TakesDown,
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
pub(crate) struct Failing<D> {
    policy: &'static RadioPolicy,
    row: Row,
    held: Held<D>,
}

impl<D> Failing<D> {
    pub(crate) const fn new(policy: &'static RadioPolicy, right: D) -> Self {
        Self {
            policy,
            row: Row::Nothing,
            held: Held::Nothing(right),
        }
    }

    /// The next run is held back until `again`, behind what comes `first`. A taking down that is asked already
    /// is that of this failure too.
    fn holds_back(&mut self, again: Instant, first: First) {
        self.held = match core::mem::replace(&mut self.held, Held::Given) {
            Held::Nothing(right) | Held::Pauses(_, right) | Held::GoesDown(_, right) => match first
            {
                First::TakesDown => Held::GoesDown(again, right),
                First::Nothing => Held::Pauses(again, right),
            },
            Held::AwaitsDown(_) => Held::AwaitsDown(again),
            Held::Given => Held::Given,
        };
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
            self.holds_back(now, First::TakesDown);
            return Verdict::Off;
        }
        self.row = Row::Of(failures);
        let again = now.saturating_add(pause);
        let first = if failures >= down_from {
            First::TakesDown
        } else {
            First::Nothing
        };
        self.holds_back(again, first);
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

    /// The right by which all under the port is to be taken down now: it is given once.
    pub(crate) fn goes_down(&mut self) -> Option<D> {
        match core::mem::replace(&mut self.held, Held::Given) {
            Held::GoesDown(again, right) => {
                self.held = Held::AwaitsDown(again);
                Some(right)
            }
            other => {
                self.held = other;
                None
            }
        }
    }

    /// The `right` is back, which it is with the end alone: all of it is down.
    pub(crate) fn is_down(&mut self, right: D) {
        self.held = match self.held {
            Held::AwaitsDown(again) => Held::Pauses(again, right),
            Held::Nothing(_) | Held::Pauses(..) | Held::GoesDown(..) | Held::Given => {
                Held::Nothing(right)
            }
        };
    }

    pub(crate) const fn awaits_down(&self) -> bool {
        matches!(self.held, Held::AwaitsDown(_))
    }

    /// The right, of a controller that is over.
    pub(crate) fn gives(&mut self) -> Option<D> {
        match core::mem::replace(&mut self.held, Held::Given) {
            Held::Nothing(right) | Held::Pauses(_, right) | Held::GoesDown(_, right) => Some(right),
            other @ (Held::AwaitsDown(_) | Held::Given) => {
                self.held = other;
                None
            }
        }
    }

    /// Act on a pause that is over at `now`.
    pub(crate) fn due(&mut self, now: Instant) {
        if matches!(self.held, Held::Pauses(again, _) if again <= now) {
            self.held = match core::mem::replace(&mut self.held, Held::Given) {
                Held::Pauses(_, right) => Held::Nothing(right),
                other => other,
            };
        }
    }

    /// When a pause ends.
    pub(crate) const fn deadline(&self) -> Option<Instant> {
        match &self.held {
            Held::Pauses(again, _) => Some(*again),
            // The end of the taking down is an input.
            Held::Nothing(_) | Held::GoesDown(..) | Held::AwaitsDown(_) | Held::Given => None,
        }
    }

    /// Until when the next run is held back; `None` when nothing holds it.
    pub(crate) const fn holds(&self) -> Option<Instant> {
        match &self.held {
            Held::Nothing(_) | Held::Given => None,
            Held::Pauses(again, _) | Held::GoesDown(again, _) | Held::AwaitsDown(again) => {
                Some(*again)
            }
        }
    }
}

#[cfg(test)]
mod tests;
