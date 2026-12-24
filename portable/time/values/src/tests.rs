extern crate std;

use super::{Duration, Instant};

#[test]
fn instant_arithmetic_is_checked_at_both_ends() {
    let instant = Instant::from_micros(100);
    assert_eq!(
        instant.checked_add(Duration::from_micros(50)),
        Some(Instant::from_micros(150))
    );
    assert_eq!(
        Instant::from_micros(u64::MAX).checked_add(Duration::from_micros(1)),
        None
    );
    assert_eq!(instant.checked_sub(Duration::from_micros(101)), None);
    assert_eq!(
        instant.checked_duration_since(Instant::from_micros(40)),
        Some(Duration::from_micros(60))
    );
    assert_eq!(
        instant.checked_duration_since(Instant::from_micros(101)),
        None
    );
    assert_eq!(
        instant.saturating_duration_since(Instant::from_micros(101)),
        Duration::ZERO
    );
}

#[test]
fn durations_convert_every_unit_to_microseconds() {
    assert_eq!(Duration::from_millis(3).as_micros(), 3_000);
    assert_eq!(Duration::from_secs(2).as_micros(), 2_000_000);
    assert_eq!(
        Duration::from_millis(u32::MAX).as_micros(),
        u64::from(u32::MAX) * 1_000
    );
    assert_eq!(
        Duration::from_secs(u32::MAX).as_micros(),
        u64::from(u32::MAX) * 1_000_000
    );
    assert_eq!(
        Duration::from_micros(u64::MAX).checked_add(Duration::from_micros(1)),
        None
    );
    assert_eq!(
        Duration::from_micros(5).saturating_sub(Duration::from_micros(9)),
        Duration::ZERO
    );
}

#[test]
fn a_saturating_deadline_past_the_range_never_comes() {
    let late = Instant::from_micros(u64::MAX - 1);
    assert_eq!(
        late.saturating_add(Duration::from_secs(1)),
        Instant::from_micros(u64::MAX)
    );
    assert_eq!(
        Instant::from_micros(5).saturating_add(Duration::from_micros(10)),
        Instant::from_micros(15)
    );
}

enum Radio {}

fn radio(micros: u64) -> crate::DomainDuration<Radio> {
    crate::DomainDuration::from_micros(micros)
}

#[test]
fn spans_compare_and_the_lesser_and_the_greater_are_one_of_the_two() {
    let (short, long) = (radio(3), radio(5));
    assert!(short.is_shorter_than(long) && !long.is_shorter_than(short));
    assert!(!short.is_shorter_than(short));
    assert_eq!((short.lesser(long), long.lesser(short)), (short, short));
    assert_eq!((short.greater(long), long.greater(short)), (long, long));
    assert!(radio(0).is_zero() && !radio(1).is_zero());
    let (earlier, later) = (Instant::from_micros(3), Instant::from_micros(5));
    assert!(earlier.is_before(later) && !later.is_before(earlier));
    assert!(!earlier.is_before(earlier));
    assert_eq!(
        (earlier.earlier(later), later.earlier(earlier)),
        (earlier, earlier)
    );
}

#[test]
fn a_span_counts_periods_down_and_up() {
    let period = crate::NonZeroDomainDuration::<Radio>::constant::<1_024>();
    for (micros, whole, covering) in [
        (0, 0, 0),
        (1, 0, 1),
        (1_023, 0, 1),
        (1_024, 1, 1),
        (1_025, 1, 2),
        (u64::MAX, u64::MAX / 1_024, u64::MAX / 1_024 + 1),
    ] {
        assert_eq!(radio(micros).whole(period), whole, "{micros}");
        assert_eq!(radio(micros).covering(period), covering, "{micros}");
        assert_eq!(
            crate::DomainInstant::<Radio>::from_micros(micros).periods(period),
            whole
        );
    }
    let one = crate::NonZeroDomainDuration::<Radio>::constant::<1>();
    assert_eq!(radio(u64::MAX).covering(one), u64::MAX);
}

#[test]
fn a_span_is_cut_rounded_down() {
    let by = |parts| core::num::NonZeroU64::new(parts).unwrap();
    assert_eq!(radio(7).divided(by(2)), radio(3));
    assert_eq!(radio(7).divided(by(8)), radio(0));
    assert_eq!(radio(1_999_999).whole_secs(), 1);
    assert_eq!(radio(999_999).whole_secs(), 0);
}

#[test]
fn a_record_s_word_holds_the_greatest_for_a_longer_span() {
    let word = u64::from(u32::MAX);
    assert_eq!(radio(0).record_micros(), 0);
    assert_eq!(radio(word).record_micros(), u32::MAX);
    // One whose low half is small, and one whose low half is zero.
    assert_eq!(radio(word + 1).record_micros(), u32::MAX);
    assert_eq!(radio(word + 8).record_micros(), u32::MAX);
}

#[test]
fn a_deadline_s_sums_and_products_end_at_the_longest_span() {
    let most = Duration::from_micros(u64::MAX);
    assert_eq!(most.saturating_add(Duration::from_micros(1)), most);
    assert_eq!(most.saturating_mul(2), most);
    assert_eq!(
        Duration::from_micros(3).saturating_mul(2),
        Duration::from_micros(6)
    );
}

/// `oer-portable-time-values` depends on what its rate is of, a counter's ticks,
/// which depends on nothing, and has no feature that could add more.
#[test]
fn the_crate_depends_on_a_counter_s_ticks_alone_and_has_no_feature() {
    let depended = |manifest: &str| {
        let manifest: toml::Table = toml::from_str(manifest).unwrap();
        for table in ["build-dependencies", "target", "features"] {
            assert!(manifest.get(table).is_none(), "`[{table}]`");
        }
        manifest
            .get("dependencies")
            .and_then(toml::Value::as_table)
            .map_or_else(std::vec::Vec::new, |table| table.keys().cloned().collect())
    };
    assert_eq!(
        depended(include_str!("../Cargo.toml")),
        ["oer-portable-values-counter"]
    );
    let counter: &[std::string::String] =
        &depended(include_str!("../../../values/counter/Cargo.toml"));
    assert!(counter.is_empty(), "{counter:?}");
}
