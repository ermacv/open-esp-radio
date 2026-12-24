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
