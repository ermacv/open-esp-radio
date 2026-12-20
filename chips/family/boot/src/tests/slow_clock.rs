use crate::{
    BootFailure, SlowClockFailure,
    slow_clock::{Hertz, SlowClockRate},
};

fn crystal() -> Hertz {
    Hertz::new(40_000_000).expect("the crystal's rate")
}

#[test]
fn a_count_gives_the_crystal_s_rate_times_the_slow_cycles_over_the_count() {
    // 1024 cycles of a 136 kHz clock: 301 176.47 crystal cycles.
    let rate = SlowClockRate::counted(crystal(), 1024, 301_176).expect("a count");
    assert_eq!(rate.slow_cycles(), 1024);
    assert_eq!(rate.crystal_cycles(), 301_176);
    assert_eq!(rate.rate().get(), 136_000);
    // Rounded down: one crystal cycle more is a hertz less.
    let slower = SlowClockRate::counted(crystal(), 1024, 301_177).expect("a count");
    assert_eq!(slower.rate().get(), 135_999);
}

#[test]
fn an_empty_count_and_a_rate_outside_the_type_are_refused() {
    for (slow, counted) in [(1024, 0), (0, 301_176)] {
        assert_eq!(
            SlowClockRate::counted(crystal(), slow, counted),
            Err(SlowClockFailure::NoCount)
        );
    }
    // Below one hertz: one slow cycle over two crystal cycles of 1 Hz.
    let one = Hertz::new(1).expect("one hertz");
    assert_eq!(
        SlowClockRate::counted(one, 1, 2),
        Err(SlowClockFailure::RateOutOfRange)
    );
    // Above u32::MAX: the largest factors over one crystal cycle.
    let fastest = Hertz::new(u32::MAX).expect("a rate");
    assert_eq!(
        SlowClockRate::counted(fastest, 2, 1),
        Err(SlowClockFailure::RateOutOfRange)
    );
    // The edges themselves are rates.
    assert_eq!(
        SlowClockRate::counted(one, 1, 1).map(|rate| rate.rate().get()),
        Ok(1)
    );
    assert_eq!(
        SlowClockRate::counted(fastest, 1, 1).map(|rate| rate.rate().get()),
        Ok(u32::MAX)
    );
    assert_eq!(Hertz::new(0), None);
}

#[test]
fn a_slow_clock_failure_is_a_boot_failure_with_its_reason() {
    for (failure, reason) in [
        (SlowClockFailure::Timeout, "slow-clock-timeout"),
        (SlowClockFailure::NoCount, "slow-clock-no-count"),
        (
            SlowClockFailure::RateOutOfRange,
            "slow-clock-rate-out-of-range",
        ),
    ] {
        let boot = BootFailure::from(failure);
        assert_eq!(boot, BootFailure::SlowClock(failure));
        assert_eq!(boot.reason(), reason);
        assert_eq!(boot.wait(), None);
    }
}

mod measurement {
    use super::super::Ticking;
    use crate::{
        Access, BootFailure, SlowClockFailure, WaitFailure,
        drivers::slow_clock::{Count, Mode, Profile, Registers, measure},
        slow_clock::Hertz,
        wait::{BootBudget, BootDeadline, BootWait},
    };
    use core::cell::{Cell, RefCell};
    use oer_portable_time::Duration;
    use oer_portable_time_virtual::VirtualClock;
    use std::{vec, vec::Vec};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Op {
        EndPeriodic,
        Select,
        Start,
        Stop,
    }

    /// A counter that answers its samples in turn, the last one for ever.
    struct Counter {
        periodic: bool,
        samples: RefCell<Vec<Count>>,
        sampled: Cell<usize>,
        ops: Vec<Op>,
    }

    impl Counter {
        fn new(periodic: bool, samples: &[Count]) -> Self {
            Self {
                periodic,
                samples: RefCell::new(samples.to_vec()),
                sampled: Cell::new(0),
                ops: vec![],
            }
        }
    }

    impl Registers for Counter {
        const SLOW_CYCLES: u32 = 1024;
        fn mode(&self, _: Access<'_>) -> Mode {
            if self.periodic {
                Mode::Periodic
            } else {
                Mode::OneShot
            }
        }
        fn end_periodic(&mut self, _: Access<'_>) {
            self.ops.push(Op::EndPeriodic);
        }
        fn select(&mut self, _: Access<'_>) {
            self.ops.push(Op::Select);
        }
        fn start(&mut self, _: Access<'_>) {
            self.ops.push(Op::Start);
        }
        fn count(&self, _: Access<'_>) -> Count {
            self.sampled.set(self.sampled.get() + 1);
            let mut samples = self.samples.borrow_mut();
            if samples.len() > 1 {
                samples.remove(0)
            } else {
                samples[0]
            }
        }
        fn stop(&mut self, _: Access<'_>) {
            self.ops.push(Op::Stop);
        }
    }

    fn profile() -> Profile {
        Profile {
            crystal: Hertz::new(40_000_000).expect("the crystal's rate"),
            end_periodic: BootWait::new("end-periodic", Duration::from_micros(50))
                .expect("a bound"),
            count: BootWait::new("count", Duration::from_micros(100)).expect("a bound"),
        }
    }

    fn run(counter: &mut Counter) -> Result<u32, BootFailure> {
        let time = VirtualClock::new();
        let ticking = Ticking::new(&time);
        let budget =
            BootBudget::below(Duration::from_millis(10), Duration::from_secs(9)).expect("below");
        let deadline = BootDeadline::start(&ticking, budget);
        measure(counter, &profile(), &deadline).map(|rate| rate.rate().get())
    }

    #[test]
    fn a_count_runs_until_ready_between_its_start_and_its_stop() {
        let mut counter = Counter::new(
            false,
            &[Count::Running, Count::Running, Count::Ready(301_176)],
        );
        assert_eq!(run(&mut counter), Ok(136_000));
        assert_eq!(counter.ops, [Op::Select, Op::Start, Op::Stop]);
        assert_eq!(counter.sampled.get(), 3);
    }

    #[test]
    fn a_running_periodic_calculation_ends_before_the_clock_is_selected() {
        // The periodic calculation's end reads as a timeout; the count is
        // then ready.
        let mut counter = Counter::new(
            true,
            &[Count::Running, Count::TimedOut, Count::Ready(301_176)],
        );
        assert_eq!(run(&mut counter), Ok(136_000));
        assert_eq!(
            counter.ops,
            [Op::EndPeriodic, Op::Select, Op::Start, Op::Stop]
        );
    }

    #[test]
    fn a_periodic_calculation_that_does_not_end_refuses_before_any_count() {
        let mut counter = Counter::new(true, &[Count::Running]);
        assert_eq!(
            run(&mut counter),
            Err(BootFailure::Wait(WaitFailure::TimedOut("end-periodic")))
        );
        assert_eq!(counter.ops, [Op::EndPeriodic]);
    }

    #[test]
    fn every_end_of_a_count_stops_the_counter_first() {
        for (samples, failure) in [
            (
                Count::TimedOut,
                BootFailure::SlowClock(SlowClockFailure::Timeout),
            ),
            (
                Count::Running,
                BootFailure::Wait(WaitFailure::TimedOut("count")),
            ),
            (
                Count::Ready(0),
                BootFailure::SlowClock(SlowClockFailure::NoCount),
            ),
        ] {
            let mut counter = Counter::new(false, &[samples]);
            assert_eq!(run(&mut counter), Err(failure), "{samples:?}");
            assert_eq!(
                counter.ops,
                [Op::Select, Op::Start, Op::Stop],
                "{samples:?}"
            );
        }
    }
}
