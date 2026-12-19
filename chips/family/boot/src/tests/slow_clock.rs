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
    assert_eq!(rate.rate().map(Hertz::get), Some(136_000));
    // Rounded down: one crystal cycle more is a hertz less.
    let slower = SlowClockRate::counted(crystal(), 1024, 301_177).expect("a count");
    assert_eq!(slower.rate().map(Hertz::get), Some(135_999));
}

#[test]
fn an_empty_count_is_refused_and_a_rate_below_a_hertz_is_none() {
    for (slow, counted) in [(1024, 0), (0, 301_176)] {
        assert_eq!(
            SlowClockRate::counted(crystal(), slow, counted),
            Err(SlowClockFailure::NoCount)
        );
    }
    let crawling =
        SlowClockRate::counted(Hertz::new(1).expect("one hertz"), 1, 2).expect("a count");
    assert_eq!(crawling.rate(), None);
    assert_eq!(Hertz::new(0), None);
}

#[test]
fn a_slow_clock_failure_is_a_boot_failure_with_its_reason() {
    for (failure, reason) in [
        (SlowClockFailure::Timeout, "slow-clock-timeout"),
        (SlowClockFailure::NoCount, "slow-clock-no-count"),
    ] {
        let boot = BootFailure::from(failure);
        assert_eq!(boot, BootFailure::SlowClock(failure));
        assert_eq!(boot.reason(), reason);
        assert_eq!(boot.wait(), None);
    }
}
