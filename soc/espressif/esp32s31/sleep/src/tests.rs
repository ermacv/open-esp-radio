//! The time that a sleep gives back.

use oer_portable_values_counter::Hertz;

use super::*;

const SLOW: CounterRate<SlowClock> = CounterRate::new(Hertz::constant::<143_000>());

/// A second by the slow clock, of which the timer counted a part: the rest, rounded down by a step at the most.
#[test]
fn what_is_given_back_is_what_the_timer_missed_and_never_more() {
    let second = Counts::new(143_000);
    for counted in [0, 680, 40_000] {
        let given = missed(SLOW, second, Duration::from_micros(counted)).as_micros();
        assert!(given <= 1_000_000 - counted, "{given}");
        assert!(given + 8 >= 1_000_000 - counted, "{given}");
    }
}

#[test]
fn a_long_wish_is_a_piece_of_it() {
    for (asked, given) in [(0, 0), (4_999, 4_999), (5_000, 5_000), (180_000, 5_000)] {
        let piece = Piece::of(Duration::from_millis(asked));
        assert_eq!(piece.length(), Duration::from_millis(given));
    }
}

#[test]
fn a_sleep_ends_ahead_of_its_deadline_by_the_way_back() {
    let now = Instant::from_micros(1_000_000);
    let ending = |after: u64| {
        let deadline = Instant::from_micros(1_000_000 + after);
        Piece::ending_by(now, deadline).map(|piece| piece.length().as_micros())
    };
    assert_eq!(ending(10_000), Some(8_500));
    assert_eq!(ending(2_500), Some(1_000));
    assert_eq!(ending(2_499), None);
    assert_eq!(ending(0), None);
    assert_eq!(ending(60_000_000), Some(5_000_000));
}

/// A timer that counted all of it, or a step more than the slow clock tells, is given nothing.
#[test]
fn a_timer_that_did_not_stand_is_given_nothing() {
    for counted in [1_000_000, 1_000_007] {
        let given = missed(SLOW, Counts::new(143_000), Duration::from_micros(counted));
        assert_eq!(given, Duration::ZERO);
    }
    assert_eq!(missed(SLOW, Counts::new(0), Duration::ZERO), Duration::ZERO);
}
