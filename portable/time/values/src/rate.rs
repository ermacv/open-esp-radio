//! The rate of a free-running counter: what makes a time of a span of its
//! ticks, and a span of a time.

use core::{fmt, marker::PhantomData};

use oer_portable_values_counter::{Hertz, Ticks};

use crate::Duration;

const MICROS_PER_SECOND: u64 = 1_000_000;

/// `value` over `by`, rounded up.
const fn over_up(value: u64, by: u64) -> u64 {
    // Each caller's divisor is a rate or a million, so both are there; one more
    // than a quotient that left a rest is no more than the value.
    match (value.checked_div(by), value.checked_rem(by)) {
        (Some(whole), Some(0)) => whole,
        (Some(whole), _) => whole.saturating_add(1),
        (None, _) => 0,
    }
}

/// The rate of the counter `C`: what makes a time of its spans, and a span of
/// a time. The rounding stands in each operation's name: a limit goes up, so
/// that it is never shorter than asked, and a measurement down.
#[repr(transparent)]
pub struct CounterRate<C> {
    hertz: Hertz,
    counter: PhantomData<fn() -> C>,
}

impl<C> CounterRate<C> {
    /// `C` counts at `hertz`: its adopter's word.
    pub const fn new(hertz: Hertz) -> Self {
        Self {
            hertz,
            counter: PhantomData,
        }
    }

    /// The frequency.
    pub const fn hertz(self) -> Hertz {
        self.hertz
    }

    /// The steps of one microsecond, rounded up.
    #[must_use]
    pub const fn micro_up(self) -> Ticks<C> {
        // At most 4 295 of them: a 32-bit rate over a million.
        match self.ticks_up(Duration::from_micros(1)).narrow() {
            Some(ticks) => ticks,
            None => Ticks::<C>::MAX,
        }
    }

    /// The steps of `span`, rounded up and at most the width's.
    #[must_use]
    pub const fn ticks_up(self, span: Duration) -> Ticks<C, u64> {
        let hertz = self.hertz.get() as u64;
        let micros = span.as_micros();
        let (Some(seconds), Some(rest)) = (
            micros.checked_div(MICROS_PER_SECOND),
            micros.checked_rem(MICROS_PER_SECOND),
        ) else {
            return Ticks::<C, u64>::MAX;
        };
        // Whole seconds and the rest apart: the rest is below a million, so
        // its product with a 32-bit rate fits.
        let rest = over_up(rest.saturating_mul(hertz), MICROS_PER_SECOND);
        Ticks::<C, u64>::new(seconds.saturating_mul(hertz).saturating_add(rest))
    }

    /// The time of `span`, in microseconds rounded down.
    #[must_use]
    pub const fn time_down(self, span: Ticks<C, u64>) -> Duration {
        let (seconds, rest) = self.split(span);
        let Some(micros) = rest.checked_div(self.hertz.get() as u64) else {
            return Duration::ZERO;
        };
        Duration::from_micros(seconds.saturating_add(micros))
    }

    /// The time of `span`, in microseconds rounded up.
    #[must_use]
    pub const fn time_up(self, span: Ticks<C, u64>) -> Duration {
        let (seconds, rest) = self.split(span);
        Duration::from_micros(seconds.saturating_add(over_up(rest, self.hertz.get() as u64)))
    }

    /// The microseconds of the whole seconds of `span`, and a million times
    /// the steps that are left: these are below the 32-bit rate, so it fits.
    const fn split(self, span: Ticks<C, u64>) -> (u64, u64) {
        let hertz = self.hertz.get() as u64;
        let (Some(whole), Some(rest)) = (
            span.count().checked_div(hertz),
            span.count().checked_rem(hertz),
        ) else {
            return (0, 0);
        };
        (
            whole.saturating_mul(MICROS_PER_SECOND),
            rest.saturating_mul(MICROS_PER_SECOND),
        )
    }
}

impl<C> Clone for CounterRate<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for CounterRate<C> {}

impl<C> PartialEq for CounterRate<C> {
    fn eq(&self, other: &Self) -> bool {
        self.hertz == other.hertz
    }
}

impl<C> Eq for CounterRate<C> {}

impl<C> fmt::Debug for CounterRate<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("CounterRate")
            .field(&self.hertz)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Counter {}

    fn rate(hertz: u32) -> CounterRate<Counter> {
        CounterRate::new(Hertz::new(hertz).unwrap())
    }

    #[test]
    fn a_limit_goes_up_and_a_measurement_down() {
        // 100 MHz over 3: no whole number of steps a microsecond.
        let rate = rate(33_333_333);
        assert_eq!(rate.micro_up(), Ticks::new(34));
        assert_eq!(rate.ticks_up(Duration::from_micros(1)), Ticks::new(34));
        assert_eq!(rate.time_down(Ticks::new(34)), Duration::from_micros(1));
        assert_eq!(rate.time_up(Ticks::new(34)), Duration::from_micros(2));
        assert_eq!(rate.time_down(Ticks::new(33)), Duration::ZERO);
        // A limit's steps last the limit, by its own rate.
        for micros in [1, 2, 19, 999_999, 1_000_000, 1_000_001, 86_400_000_000] {
            let limit = Duration::from_micros(micros);
            assert!(rate.time_down(rate.ticks_up(limit)) >= limit);
        }
    }

    #[test]
    fn a_whole_rate_is_exact_both_ways_and_the_ends_are_held() {
        let rate = rate(320_000_000);
        let day = Duration::from_secs(86_400);
        assert_eq!(rate.ticks_up(day), Ticks::new(86_400 * 320_000_000));
        assert_eq!(rate.time_down(rate.ticks_up(day)), day);
        assert_eq!(rate.time_up(rate.ticks_up(day)), day);
        assert_eq!(rate.ticks_up(Duration::from_micros(u64::MAX)), Ticks::MAX);
        assert_eq!(
            super::tests::rate(1).time_down(Ticks::MAX),
            Duration::from_micros(u64::MAX)
        );
    }
}
