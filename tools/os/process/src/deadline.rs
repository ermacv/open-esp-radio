//! Until when a wait lasts and until when an end may take: a [`Deadline`]
//! and a [`Bound`]. Each is made from a start its caller reads (the
//! caller's `Instant::now()` at the call) and a span, and is asked at an
//! instant it is given; no caller adds or subtracts instants itself. A
//! deadline that has already passed ([`Deadline::passed`]) and one that
//! never passes ([`Deadline::never`]) need no start. Both
//! are generic over the [`Moment`] they count in, [`Instant`] unless named,
//! so that their tests count in instants of their own and read no clock.

use std::time::{Duration, Instant};

/// A point of a monotonic clock: what a deadline and a bound count in.
pub trait Moment: Copy + Ord {
    /// `self` and `span` later, if the clock can name it.
    fn checked_add(self, span: Duration) -> Option<Self>;
    /// How long after `earlier` `self` is, if it is not before it.
    fn checked_duration_since(self, earlier: Self) -> Option<Duration>;
}

impl Moment for Instant {
    fn checked_add(self, span: Duration) -> Option<Self> {
        Instant::checked_add(&self, span)
    }
    fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
        Instant::checked_duration_since(&self, earlier)
    }
}

/// The end of a wait: at an instant, already passed, or never. A wait the
/// clock cannot
/// end is never: where `start + wait` is beyond what the clock can name,
/// [`Deadline::after`] answers never, as the standard library's
/// `recv_timeout` waits without a limit for a timeout it cannot add.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Deadline<M = Instant>(Limit<M>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Limit<M> {
    At(M),
    /// Passed at every instant.
    Passed,
    Never,
}

/// What is left of a [`Deadline`] at an instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Remaining {
    /// It passes after this long.
    For(Duration),
    /// It has passed.
    Spent,
    /// It never passes.
    NoLimit,
}

impl<M: Moment> Deadline<M> {
    /// `wait` after `start`; never where the clock cannot name the sum.
    pub fn after(start: M, wait: Duration) -> Self {
        Self(start.checked_add(wait).map_or(Limit::Never, Limit::At))
    }

    /// A wait without a limit.
    pub const fn never() -> Self {
        Self(Limit::Never)
    }

    /// A deadline that has already passed, whatever the clock reads: a wait
    /// given it answers at once as at a passed deadline (a child's owner
    /// ends its group now and answers that end's outcome). It is the
    /// deadline of a caller whose own time is spent.
    pub const fn passed() -> Self {
        Self(Limit::Passed)
    }

    /// Whether the deadline has passed at `now`: at its instant or later.
    pub fn has_passed(&self, now: M) -> bool {
        match self.0 {
            Limit::At(at) => now >= at,
            Limit::Passed => true,
            Limit::Never => false,
        }
    }

    /// How long remains from `now`.
    pub fn remaining(&self, now: M) -> Remaining {
        match self.0 {
            Limit::At(at) => match at.checked_duration_since(now) {
                Some(left) if !left.is_zero() => Remaining::For(left),
                Some(_) | None => Remaining::Spent,
            },
            Limit::Passed => Remaining::Spent,
            Limit::Never => Remaining::NoLimit,
        }
    }

    /// The sooner of `self` and `other`; never only when both are, passed
    /// when either is.
    pub fn sooner(self, other: Self) -> Self {
        match (self.0, other.0) {
            (Limit::Passed, _) | (_, Limit::Passed) => Self(Limit::Passed),
            (Limit::At(one), Limit::At(two)) => Self(Limit::At(one.min(two))),
            (Limit::At(at), Limit::Never) | (Limit::Never, Limit::At(at)) => Self(Limit::At(at)),
            (Limit::Never, Limit::Never) => Self(Limit::Never),
        }
    }
}

impl<M: Moment> From<Bound<M>> for Deadline<M> {
    /// A bound as a wait's deadline: at the bound's instant.
    fn from(bound: Bound<M>) -> Self {
        Self(Limit::At(bound.0))
    }
}

/// The time a cleanup, a grace or a reap may take. It has no "never":
/// where `start + grace` is beyond what the clock can name,
/// [`Bound::after`] answers a bound already spent at `start`, so the
/// caller ends at once (the kill without a grace), which is the safe
/// total answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bound<M = Instant>(M);

/// What is left of a [`Bound`] at an instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Left {
    /// It is spent after this long.
    For(Duration),
    /// It is spent.
    Spent,
}

impl<M: Moment> Bound<M> {
    /// `grace` after `start`; spent at `start` where the clock cannot
    /// name the sum.
    pub fn after(start: M, grace: Duration) -> Self {
        Self(start.checked_add(grace).unwrap_or(start))
    }

    /// Whether the bound is spent at `now`: at its instant or later.
    pub fn has_passed(&self, now: M) -> bool {
        now >= self.0
    }

    /// How long remains from `now`.
    pub fn remaining(&self, now: M) -> Left {
        match self.0.checked_duration_since(now) {
            Some(left) if !left.is_zero() => Left::For(left),
            Some(_) | None => Left::Spent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock of the tests' own: nanoseconds from its origin, up to the
    /// largest it can name.
    #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct Tick(u64);

    impl Moment for Tick {
        fn checked_add(self, span: Duration) -> Option<Self> {
            let span = u64::try_from(span.as_nanos()).ok()?;
            self.0.checked_add(span).map(Tick)
        }
        fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
            self.0.checked_sub(earlier.0).map(Duration::from_nanos)
        }
    }

    impl std::ops::Add<Duration> for Tick {
        type Output = Tick;
        fn add(self, span: Duration) -> Tick {
            Moment::checked_add(self, span).unwrap()
        }
    }

    fn start() -> Tick {
        Tick(1_000)
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_deadline_the_clock_can_name_passes_at_its_instant() {
        let start = start();
        let deadline = Deadline::after(start, SECOND);
        assert!(!deadline.has_passed(start));
        assert_eq!(deadline.remaining(start), Remaining::For(SECOND));
        let before = start + SECOND / 2;
        assert!(!deadline.has_passed(before));
        assert_eq!(deadline.remaining(before), Remaining::For(SECOND / 2));
        let at = start + SECOND;
        assert!(deadline.has_passed(at));
        assert_eq!(deadline.remaining(at), Remaining::Spent);
        let after = start + 2 * SECOND;
        assert!(deadline.has_passed(after));
        assert_eq!(deadline.remaining(after), Remaining::Spent);
    }

    #[test]
    fn a_wait_the_clock_cannot_name_is_never() {
        let start = start();
        let deadline = Deadline::after(start, Duration::MAX);
        assert_eq!(deadline, Deadline::<Tick>::never());
        assert!(!deadline.has_passed(start + 1000 * SECOND));
        assert_eq!(deadline.remaining(start), Remaining::NoLimit);
    }

    #[test]
    fn a_deadline_of_no_wait_has_passed_at_its_start() {
        let start = start();
        let deadline = Deadline::after(start, Duration::ZERO);
        assert!(deadline.has_passed(start));
        assert_eq!(deadline.remaining(start), Remaining::Spent);
    }

    #[test]
    fn a_passed_deadline_has_passed_at_every_instant() {
        let passed = Deadline::<Tick>::passed();
        for now in [Tick(0), start(), Tick(u64::MAX)] {
            assert!(passed.has_passed(now));
            assert_eq!(passed.remaining(now), Remaining::Spent);
        }
    }

    #[test]
    fn a_passed_deadline_is_the_sooner_of_any_two() {
        let start = start();
        let passed = Deadline::<Tick>::passed();
        let one = Deadline::after(start, SECOND);
        let spent = Deadline::after(start, Duration::ZERO);
        let never = Deadline::<Tick>::never();
        for other in [one, spent, never, passed] {
            assert_eq!(passed.sooner(other), passed);
            assert_eq!(other.sooner(passed), passed);
        }
    }

    #[test]
    fn the_sooner_of_two_deadlines_is_never_only_when_both_are() {
        let start = start();
        let one = Deadline::after(start, SECOND);
        let two = Deadline::after(start, 2 * SECOND);
        let never = Deadline::<Tick>::never();
        assert_eq!(one.sooner(two), one);
        assert_eq!(two.sooner(one), one);
        assert_eq!(one.sooner(never), one);
        assert_eq!(never.sooner(one), one);
        assert_eq!(never.sooner(never), never);
    }

    #[test]
    fn a_bound_is_a_deadline_at_its_instant() {
        let start = start();
        let bound = Bound::after(start, SECOND);
        let deadline = Deadline::from(bound);
        assert_eq!(deadline, Deadline::after(start, SECOND));
        assert_eq!(
            Deadline::after(start, 2 * SECOND).sooner(deadline),
            deadline
        );
        assert_eq!(Deadline::<Tick>::never().sooner(deadline), deadline);
    }

    #[test]
    fn a_bound_the_clock_can_name_is_spent_at_its_instant() {
        let start = start();
        let bound = Bound::after(start, SECOND);
        assert!(!bound.has_passed(start));
        assert_eq!(bound.remaining(start), Left::For(SECOND));
        let before = start + SECOND / 2;
        assert!(!bound.has_passed(before));
        assert_eq!(bound.remaining(before), Left::For(SECOND / 2));
        let at = start + SECOND;
        assert!(bound.has_passed(at));
        assert_eq!(bound.remaining(at), Left::Spent);
        let after = start + 2 * SECOND;
        assert!(bound.has_passed(after));
        assert_eq!(bound.remaining(after), Left::Spent);
    }

    #[test]
    fn a_grace_the_clock_cannot_name_is_spent_at_once() {
        let start = start();
        let bound = Bound::after(start, Duration::MAX);
        assert!(bound.has_passed(start));
        assert_eq!(bound.remaining(start), Left::Spent);
        assert_eq!(
            Deadline::from(bound),
            Deadline::after(start, Duration::ZERO)
        );
    }
}
