//! Direct hardware observation: a named settle bounded in time, and the
//! the time bounds of measured direct observations.

use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_values_counter::{Reading, Ticks};

use super::{Polled, WaitTally};

/// The longest a direct observation of a measured site may wait: the worst
/// measured direct wait was 87 reads, 2976 cycles (18.6 µs at 160 MHz)
/// in the W2 calibration/wake measurements on s31-a.
///
/// A bounded poll of this kind (an observation settle) reads back to back:
/// its period is one pass, a read of the device's word and a sample of the
/// counter, with no pause between them (the W2 measurement above: 87 reads
/// in 18.6 µs, about 0.2 µs a pass). It holds its level off for at most
/// its 20 µs and a pass past them. Each site says how many such polls it
/// makes and the longest stretch they make together.
pub(crate) const OBSERVATION_MICROS: u64 = 20;
const OBSERVATION_SETTLE_LIMIT: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<OBSERVATION_MICROS>();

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

impl<K: SettleCounter + WaitTally + ?Sized> oer_portable_time_contracts_settle::Wait
    for Observed<'_, K>
{
    type Exhausted = Unsettled;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        if !K::COUNTS {
            return oer_portable_time_contracts_settle::Wait::until_idle(
                observation_settle(self.counter),
                idle,
            );
        }
        let started = poll_started(self.counter);
        let mut reads = 0_u32;
        let result = oer_portable_time_contracts_settle::Wait::until_idle(
            observation_settle(self.counter),
            || {
                reads = reads.saturating_add(1);
                idle()
            },
        );
        poll_ended(
            self.counter,
            self.kind,
            started,
            reads,
            super::Seen::of(&result),
        );
        result
    }
}

/// A poll's start on `counter`, which its time is counted from: read only for
/// a tally that counts.
pub(crate) fn poll_started<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
) -> Option<Reading<K::Counter>> {
    K::COUNTS.then(|| counter.sample())
}

/// A poll of `kind` ended after `reads`, ready or not, reported once to the
/// counter's tally with its time from `started` ([`poll_started`]).
pub(crate) fn poll_ended<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    kind: Polled,
    started: Option<Reading<K::Counter>>,
    reads: u32,
    ready: super::Seen,
) {
    if let Some(started) = started {
        let taken = counter.sample().since(started);
        counter.polled(kind, reads, ready, micros_of(counter, taken));
    }
}

/// `span` of `counter` in whole microseconds, rounded down: how many of its
/// one-microsecond limits lie in it.
pub(crate) fn micros_of<K: SettleCounter + ?Sized>(counter: &K, span: Ticks<K::Counter>) -> u64 {
    // A limit of a microsecond has a tick on every counter: it is rounded up.
    span.whole(counter.cycles(super::SETTLE_ONE_MICRO))
        .map_or(0, u64::from)
}

/// Observe until `attempt` yields a value or [`OBSERVATION_SETTLE_LIMIT`] has
/// passed on `counter`; the first observation always runs, and so does one
/// after the limit was seen.
#[inline]
pub(crate) fn settled<T, K: SettleCounter + ?Sized>(
    counter: &K,
    attempt: impl FnMut() -> Option<T>,
) -> Result<T, Unsettled> {
    oer_portable_time_contracts_settle::settle(observation_settle(counter), attempt)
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

    use oer_portable_time_model::VirtualCounter;

    /// Advance the counter by `step` cycles (microseconds) at every read.
    fn read_step(clock: &VirtualCounter, step: u32) {
        clock.advance(Ticks::new(step));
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

    /// A tally that counts and keeps what it is told, in order.
    struct Told(core::cell::RefCell<std::vec::Vec<&'static str>>);

    impl SettleCounter for Told {
        type Counter = Self;
        fn cycles(
            &self,
            limit: oer_portable_time_contracts_settle::SettleLimit,
        ) -> oer_portable_values_counter::Ticks<Self::Counter> {
            oer_portable_values_counter::Ticks::new(limit.micros())
        }
        fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
            self.0.borrow_mut().push("sample");
            oer_portable_values_counter::Reading::new(0)
        }
    }

    impl WaitTally for Told {
        const COUNTS: bool = true;
        fn waited(&self, _: super::super::Waited, _: u64, _: u64) {}
        fn polled(&self, _: Polled, _: u32, _: super::super::Seen, _: u64) {
            self.0.borrow_mut().push("polled");
        }
    }

    #[test]
    fn a_counting_tally_is_told_a_poll_once_at_its_end() {
        let told = Told(core::cell::RefCell::new(std::vec::Vec::new()));
        let started = poll_started(&told);
        poll_ended(
            &told,
            Polled::FrequencyReady,
            started,
            1,
            super::super::Seen::Ready,
        );
        assert_eq!(*told.0.borrow(), ["sample", "sample", "polled"]);
    }
}
