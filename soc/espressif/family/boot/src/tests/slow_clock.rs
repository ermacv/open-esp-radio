use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;
use oer_protocols_host_link_line::text;

use crate::{
    BootFailure, SlowClockFailure,
    slow_clock::{Counted, SlowClockRate},
};

fn crystal() -> Hertz {
    Hertz::new(40_000_000).expect("the crystal's rate")
}

/// `slow` and `crystal` as the S31 counter's fields give them.
fn counted(crystal: Hertz, slow: u32, counted: u32) -> Result<SlowClockRate, SlowClockFailure> {
    let (Ok(slow), Ok(counted)) = (U32::<15>::new(slow), U32::<25>::new(counted)) else {
        panic!("the counts fit the S31 counter's fields");
    };
    SlowClockRate::counted(
        crystal,
        Counted {
            slow,
            crystal: counted,
        },
    )
}

#[test]
fn a_count_gives_the_crystal_s_rate_times_the_slow_cycles_over_the_count() {
    // 1024 cycles of a 136 kHz clock: 301 176.47 crystal cycles.
    let rate = counted(crystal(), 1024, 301_176).expect("a count");
    assert_eq!(rate.slow_cycles(), 1024);
    assert_eq!(rate.crystal_cycles(), 301_176);
    assert_eq!(rate.rate().get(), 136_000);
    // Rounded down: one crystal cycle more is a hertz less.
    let slower = counted(crystal(), 1024, 301_177).expect("a count");
    assert_eq!(slower.rate().get(), 135_999);
}

#[test]
fn an_empty_count_and_a_rate_outside_the_type_are_refused() {
    for (slow, count) in [(1024, 0), (0, 301_176)] {
        assert_eq!(
            counted(crystal(), slow, count),
            Err(SlowClockFailure::NoCount)
        );
    }
    // Below one hertz: one slow cycle over two crystal cycles of 1 Hz.
    let one = Hertz::new(1).expect("one hertz");
    assert_eq!(counted(one, 1, 2), Err(SlowClockFailure::RateOutOfRange));
    // Above u32::MAX: the largest factors over one crystal cycle.
    let fastest = Hertz::new(u32::MAX).expect("a rate");
    assert_eq!(
        counted(fastest, 2, 1),
        Err(SlowClockFailure::RateOutOfRange)
    );
    // The edges themselves are rates.
    assert_eq!(counted(one, 1, 1).map(|rate| rate.rate().get()), Ok(1));
    assert_eq!(
        counted(fastest, 1, 1).map(|rate| rate.rate().get()),
        Ok(u32::MAX)
    );
}

#[test]
fn a_slow_clock_failure_is_a_boot_failure_with_its_reason() {
    for (failure, reason) in [
        (SlowClockFailure::Timeout, text!("slow-clock-timeout")),
        (SlowClockFailure::NoCount, text!("slow-clock-no-count")),
        (
            SlowClockFailure::RateOutOfRange,
            text!("slow-clock-rate-out-of-range"),
        ),
    ] {
        let boot = BootFailure::from(failure);
        assert_eq!(boot, BootFailure::SlowClock(failure));
        assert_eq!(boot.reason(), reason);
        assert_eq!(boot.wait(), None);
    }
}
