//! Direct hardware observation: a named settle bounded in time, and a poll bounded in
//! samples ([`BoundedPoll`]).

use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::{Reading, Ticks};

use super::{PollSpan, Polled, Seen, WaitTally};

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
pub(crate) const OBSERVATION: SettleLimit = SettleLimit::constant::<20>();

/// The observation settle on `counter`: a device's wait, each use counted
/// from its own start. A command of the analog bus waits in two (before its
/// start and for its completion), a field write in four, a force test in
/// one.
pub(crate) const fn observation_settle<K: SettleCounter + ?Sized>(counter: &K) -> Settle<'_, K> {
    Settle::new(OBSERVATION, counter)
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
        counter.polled(kind, reads, ready, told(counter, taken));
    }
}

/// `span` of `counter` as its time, in whole microseconds, rounded down: how many of
/// its one-microsecond limits lie in it.
pub(crate) fn told<K: SettleCounter + ?Sized>(counter: &K, span: Ticks<K::Counter>) -> PollSpan {
    // By the counter's own microsecond: a settle's counter gives its limits' ticks and
    // names no rate. A microsecond has a tick on every counter, for it is rounded up.
    PollSpan::from_micros(
        span.whole(counter.cycles(super::SETTLE_ONE_MICRO))
            .map_or(0, u64::from),
    )
}

/// Where a bounded poll's hold stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Holds {
    /// Before every sample, the first too.
    Before,
    /// After every sample that did not answer, the last too.
    After,
    /// Between each two samples: none before the first, none after the last.
    Between,
}

/// A poll bounded in samples: how many it takes at most, the hold and where the hold
/// stands. The loop and the longest time it holds are both read of this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BoundedPoll {
    samples: core::num::NonZeroU32,
    hold: SettleLimit,
    holds: Holds,
}

/// How a bounded poll ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Sampled<T> {
    /// What a sample answered; none where the samples ran out.
    pub(crate) answer: Option<T>,
    /// The samples taken, the one that answered among them.
    pub(crate) reads: u32,
}

impl<T> Sampled<T> {
    /// Whether a sample answered.
    pub(crate) const fn seen(&self) -> Seen {
        match self.answer {
            Some(_) => Seen::Ready,
            None => Seen::NotReady,
        }
    }
}

impl BoundedPoll {
    /// `SAMPLES` samples at most, with `hold` where `holds` says. No samples refuse to
    /// build.
    pub(crate) const fn constant<const SAMPLES: u32>(hold: SettleLimit, holds: Holds) -> Self {
        Self {
            samples: const {
                match core::num::NonZeroU32::new(SAMPLES) {
                    Some(samples) => samples,
                    None => panic!("a poll takes a sample"),
                }
            },
            hold,
            holds,
        }
    }

    /// The most samples it takes.
    #[cfg(test)]
    pub(crate) const fn samples(self) -> u32 {
        self.samples.get()
    }

    /// How long a poll that no sample answers holds; the samples come beside it.
    pub(crate) const fn longest(self) -> Duration {
        let holds = match self.holds {
            Holds::Before | Holds::After => self.samples.get(),
            Holds::Between => self.samples.get().saturating_sub(1),
        };
        self.hold.limit().saturating_mul(holds as u64)
    }

    /// Sample until one answers or they run out, each hold spun on `counter`.
    ///
    /// # Errors
    ///
    /// A sample's own failure, at once: nothing is held after it.
    pub(crate) fn run<K: SettleCounter + ?Sized, T, E>(
        self,
        counter: &K,
        sample: impl FnMut() -> Result<Option<T>, E>,
    ) -> Result<Sampled<T>, E> {
        self.run_held(|hold| super::short_settle(counter, hold), sample)
    }

    /// [`run`](Self::run), each hold made by `held`.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub(crate) fn run_held<T, E>(
        self,
        held: impl Fn(SettleLimit),
        mut sample: impl FnMut() -> Result<Option<T>, E>,
    ) -> Result<Sampled<T>, E> {
        let mut reads = 0_u32;
        loop {
            if self.holds == Holds::Before {
                held(self.hold);
            }
            reads = reads.saturating_add(1);
            let answer = sample()?;
            if answer.is_some() {
                return Ok(Sampled { answer, reads });
            }
            let last = reads >= self.samples.get();
            match self.holds {
                Holds::After => held(self.hold),
                Holds::Between if !last => held(self.hold),
                Holds::Before | Holds::Between => {}
            }
            if last {
                return Ok(Sampled { answer, reads });
            }
        }
    }

    /// [`run`](Self::run), told to the counter's tally as one poll of `kind`; one a
    /// sample's failure ends is not told.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub(crate) fn tallied<K: SettleCounter + WaitTally + ?Sized, T, E>(
        self,
        counter: &K,
        kind: Polled,
        sample: impl FnMut() -> Result<Option<T>, E>,
    ) -> Result<Sampled<T>, E> {
        let started = poll_started(counter);
        let sampled = self.run(counter, sample)?;
        poll_ended(counter, kind, started, sampled.reads, sampled.seen());
        Ok(sampled)
    }
}

/// Observe until `attempt` yields a value or [`OBSERVATION`] has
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
        fn waited(&self, _: super::super::Waited, _: Duration, _: Duration) {}
        fn polled(&self, _: Polled, _: u32, _: super::super::Seen, _: PollSpan) {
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
