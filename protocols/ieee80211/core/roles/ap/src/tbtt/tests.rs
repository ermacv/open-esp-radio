use oer_portable_values_time::Instant;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits, TsfInstant};

use super::{TsfLink, next_tbtt};

/// The recovered vendor loop on the `u64` axis.
fn iterative(due: u64, interval: u64, now: u64) -> u64 {
    let mut next = due;
    loop {
        next += interval;
        if next >= now && next - now <= interval {
            return next;
        }
    }
}

/// The schedule of `units` time units after `due`.
fn tbtt(due: u64, units: u16, now: u64) -> Option<u64> {
    next_tbtt(
        TsfInstant::from_micros(due),
        BeaconInterval::new(TimeUnits::new(units)).unwrap(),
        TsfInstant::from_micros(now),
    )
    .map(TsfInstant::as_micros)
}

#[test]
fn matches_the_recovered_loop_for_bounded_catch_up_cases() {
    for units in [1, 3, 100, u16::MAX] {
        let interval = u64::from(units) * 1_024;
        for elapsed in [0, 1, interval - 1, interval, interval + 1, interval * 7] {
            let due = 0x1000_0000;
            let now = due + elapsed;
            assert_eq!(tbtt(due, units, now), Some(iterative(due, interval, now)));
        }
    }
}

#[test]
fn the_schedule_crosses_the_u32_microsecond_boundary_without_wrapping() {
    // 102.4 ms beacons around 2^32 µs (about 71.6 minutes after boot), where
    // the vendor's u32 tick wraps to zero.
    let interval = 102_400;
    let due = (1 << 32) - 50_000;
    assert_eq!(tbtt(due, 100, due + 1), Some(due + interval));
    assert_eq!(
        tbtt(due, 100, due + 3 * interval - 1),
        Some(due + 3 * interval)
    );
}

#[test]
fn a_cursor_ahead_of_now_advances_one_interval() {
    assert_eq!(tbtt(1_000, 1, 0), Some(2_024));
}

#[test]
fn a_huge_catch_up_is_constant_time_and_ends_at_the_end_of_time() {
    // The last multiple of 1 024 that is representable.
    let last = u64::MAX - 1_023;
    assert_eq!(tbtt(0, 1, last), Some(last));
    assert_eq!(tbtt(0, 1, last - 1), Some(last));
    assert_eq!(tbtt(0, 1, last + 1), None);
    assert_eq!(tbtt(u64::MAX - 1, 1, u64::MAX), None);
}

#[test]
fn a_tsf_counts_from_its_start_on_the_owner_s_clock() {
    let link = TsfLink::started(Instant::from_micros(5_000));
    for (owner, tsf) in [(5_000, 0), (5_001, 1), (107_400, 102_400)] {
        let (owner, tsf) = (Instant::from_micros(owner), TsfInstant::from_micros(tsf));
        assert_eq!(link.tsf(owner), tsf);
        assert_eq!(link.owner(tsf), owner);
    }
    // A moment before the start reads zero.
    assert_eq!(link.tsf(Instant::from_micros(4_999)), TsfInstant::EPOCH);
}
