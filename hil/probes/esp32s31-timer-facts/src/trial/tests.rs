use super::*;

const RATE: Rate = Rate::new(160_000, Ticks::new(3_200_000));

#[test]
fn a_target_s_cycle_is_counted_from_the_reference_at_the_boot_s_rate() {
    assert_eq!(RATE.cycles_of(1_600), Ticks::new(32_000));
    assert_eq!(expected(RATE, Reading::new(100), 800), Reading::new(16_100));
    // The counter wraps: the expected cycle wraps with it.
    assert_eq!(
        expected(RATE, Reading::new(u32::MAX - 9), 1),
        Reading::new(10)
    );
    // A rate of no ticks has no cycles: the greatest, never a division by zero.
    assert_eq!(narrow(Rate::new(0, Ticks::new(1)).cycles_of(1)), Ticks::MAX);
}

#[test]
fn before_holds_across_the_counter_s_wrap() {
    assert!(before(Reading::new(u32::MAX), Reading::new(3)));
    assert!(!before(Reading::new(3), Reading::new(u32::MAX)));
    assert!(!before(Reading::new(7), Reading::new(7)));
}

#[test]
fn a_window_keeps_its_count_and_its_first_two_alarms() {
    let one = Seen::NONE.with(Reading::new(10));
    assert_eq!(
        (one.count, one.first, one.second, one.bin()),
        (1, Some(Reading::new(10)), None, 1)
    );
    let three = one.with(Reading::new(20)).with(Reading::new(30));
    assert_eq!(
        (three.count, three.first, three.second, three.bin()),
        (3, Some(Reading::new(10)), Some(Reading::new(20)), 2)
    );
    assert_eq!(Seen::NONE.bin(), 0);
}

#[test]
fn quarter_ticks_are_a_quarter_of_a_tick_s_cycles() {
    assert_eq!(RATE.cycles_of_quarters(1), Ticks::new(5));
    assert_eq!(RATE.cycles_of_quarters(40), Ticks::new(200));
}

#[test]
fn an_alarm_is_early_or_at_its_cycle_within_the_tolerance() {
    // One alarm at the load, long before, then one at the target.
    let seen = Seen::NONE
        .with(Reading::new(100))
        .with(Reading::new(10_005));
    assert_eq!(
        classify(seen, Reading::new(10_000), Ticks::new(20)),
        (true, Some(SignedTicks::new(5)))
    );
    // One late beyond the tolerance: neither.
    assert_eq!(
        classify(
            Seen::NONE.with(Reading::new(10_050)),
            Reading::new(10_000),
            Ticks::new(20)
        ),
        (false, None)
    );
    // At the edge of the tolerance, before the expected cycle.
    assert_eq!(
        classify(
            Seen::NONE.with(Reading::new(9_980)),
            Reading::new(10_000),
            Ticks::new(20)
        ),
        (false, Some(SignedTicks::new(-20)))
    );
    assert_eq!(
        classify(Seen::NONE, Reading::new(10_000), Ticks::new(20)),
        (false, None)
    );
}
