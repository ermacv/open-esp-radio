//! Direct hardware observation: a named settle bounded in time, and the
//! the time bounds of measured direct observations.

use oer_portable_settle::{Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_time::Duration;

use super::{Polled, WaitTally};

/// The longest a direct observation of a measured site may wait: the worst
/// measured direct wait was 87 reads, 2976 cycles (18.6 µs at 160 MHz)
/// in the W2 calibration/wake measurements on s31-a.
pub(crate) const OBSERVATION_MICROS: u64 = 20;
const OBSERVATION_SETTLE_LIMIT: SettleLimit =
    match SettleLimit::new(Duration::from_micros(OBSERVATION_MICROS)) {
        Some(limit) => limit,
        None => panic!("the observation settle limit is within the settle bound"),
    };

/// The observation settle on `counter`: a device's wait, each use counted
/// from its own start. A command of the analog bus waits in two (before its
/// start and for its completion), a field write in four, a force test in
/// one.
pub(crate) const fn observation_settle<K: SettleCounter + ?Sized>(counter: &K) -> Settle<'_, K> {
    Settle::new(OBSERVATION_SETTLE_LIMIT, counter)
}

/// One wait of a device on `counter`, an observation settle, reported to
/// the counter's tally as one poll of `kind`: its reads, whether it ended
/// idle and the time it took. A tally that does not count reads nothing
/// more than the settle does; one that counts times the wait on the settle
/// counter, one sample at each end.
pub(crate) struct Observed<'k, K: ?Sized> {
    counter: &'k K,
    kind: Polled,
}

impl<K: ?Sized> Clone for Observed<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: ?Sized> Copy for Observed<'_, K> {}

/// The observation settle on `counter`, reported as a poll of `kind`.
pub(crate) const fn observed<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    kind: Polled,
) -> Observed<'_, K> {
    Observed { counter, kind }
}

impl<K: SettleCounter + WaitTally + ?Sized> oer_chips_esp32s31_hal::wait::Wait for Observed<'_, K> {
    type Exhausted = Unsettled;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        if !K::COUNTS {
            return oer_chips_esp32s31_hal::wait::Wait::until_idle(
                observation_settle(self.counter),
                idle,
            );
        }
        let started = poll_started(self.counter);
        let mut reads = 0_u32;
        let result = oer_chips_esp32s31_hal::wait::Wait::until_idle(
            observation_settle(self.counter),
            || {
                reads = reads.saturating_add(1);
                idle()
            },
        );
        poll_ended(self.counter, self.kind, started, reads, result.is_ok());
        result
    }
}

/// A poll's start on `counter`, the sample its time is counted from: read
/// only by a tally that counts.
pub(crate) fn poll_started<K: SettleCounter + WaitTally + ?Sized>(counter: &K) -> u32 {
    if K::COUNTS { counter.sample() } else { 0 }
}

/// A poll of `kind` ended after `reads`, ready or not, reported once to the
/// counter's tally with its time from `started` ([`poll_started`]).
pub(crate) fn poll_ended<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    kind: Polled,
    started: u32,
    reads: u32,
    ready: bool,
) {
    if K::COUNTS {
        let taken = counter.sample().wrapping_sub(started);
        counter.polled(kind, reads, ready, micros_of(counter, taken));
    }
}

/// `cycles` of `counter` in whole microseconds, rounded down.
pub(crate) fn micros_of<K: SettleCounter + ?Sized>(counter: &K, cycles: u32) -> u64 {
    u64::from(
        cycles
            .checked_div(counter.cycles(super::SETTLE_ONE_MICRO))
            .unwrap_or(cycles),
    )
}

/// Observe until `attempt` yields a value or [`OBSERVATION_SETTLE_LIMIT`] has
/// passed on `counter`; the first observation always runs, and so does one
/// after the limit was seen.
#[inline]
pub(crate) fn settled<T, K: SettleCounter + ?Sized>(
    counter: &K,
    attempt: impl FnMut() -> Option<T>,
) -> Result<T, Unsettled> {
    oer_portable_settle::settle(observation_settle(counter), attempt)
}

/// Complete one measured direct edge within the named 20 µs settle on the
/// caller's counter. W2 on s31-a measured a worst direct edge of 2,976 cycles
/// at 160 MHz (18.6 µs); status sampling has no minimum delay.
#[inline]
pub(crate) fn bounded<E, K: SettleCounter + ?Sized>(
    counter: &K,
    mut observe: impl FnMut() -> Result<bool, E>,
) -> Result<bool, E> {
    match settled(counter, || match observe() {
        Ok(true) => Some(Ok(true)),
        Ok(false) => None,
        Err(error) => Some(Err(error)),
    }) {
        Ok(result) => result,
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use oer_portable_time_virtual::VirtualCounter;

    /// Advance the counter by `step` cycles (microseconds) at every read.
    fn read_step(clock: &VirtualCounter, step: u32) {
        clock.advance(step);
    }

    #[test]
    fn a_settled_observation_stops_at_the_first_ready_read() {
        let clock = VirtualCounter::new(0, 0);
        let mut reads = 0;
        let result = settled(&clock, || {
            reads += 1;
            read_step(&clock, 5);
            (reads == 3).then_some(reads)
        });
        assert_eq!(result, Ok(3));
    }

    #[test]
    fn a_settled_observation_gives_up_when_the_limit_has_passed() {
        let clock = VirtualCounter::new(0, 0);
        let mut reads = 0;
        let result: Result<(), _> = settled(&clock, || {
            reads += 1;
            read_step(&clock, 6);
            None
        });
        assert_eq!(result, Err(Unsettled));
        // 6 µs per read: the fourth read passes the 20 µs limit, and the
        // fifth, which follows the passed limit, is the last.
        assert_eq!(reads, 5);
    }

    #[test]
    fn direct_completion_uses_elapsed_time_and_keeps_the_first_ready_or_error() {
        let clock = VirtualCounter::new(0, 0);
        let mut reads = 0;
        assert_eq!(
            bounded::<(), _>(&clock, || {
                reads += 1;
                read_step(&clock, 6);
                Ok(false)
            }),
            Ok(false)
        );
        assert_eq!(reads, 5);
        assert_eq!(bounded::<(), _>(&clock, || Ok(true)), Ok(true));
        assert_eq!(bounded(&clock, || Err("hardware")), Err("hardware"));
    }
}
