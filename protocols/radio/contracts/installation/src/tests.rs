extern crate std;

use super::*;
use oer_portable_time_values::{ClockRelation, Duration};

#[test]
fn the_monotonic_clock_counts_microseconds_of_the_image_clock() {
    assert_eq!(
        ClockInfo::<Port>::MONOTONIC_MICROS.monotonic,
        Some(ClockRelation::IDENTICAL)
    );
    assert_eq!(
        ClockInfo::<Port>::MONOTONIC_MICROS.resolution,
        Duration::from_micros(1)
    );
}

/// A test port's domain.
enum Port {}

#[test]
fn a_clocks_resolution_and_its_relation_are_both_compared() {
    let clock = |micros, monotonic| ClockInfo::<Port> {
        resolution: Duration::from_micros(micros),
        monotonic,
    };
    let one = clock(1, Some(ClockRelation::IDENTICAL));
    assert_eq!(one, ClockInfo::MONOTONIC_MICROS);
    assert_ne!(one, clock(2, Some(ClockRelation::IDENTICAL)));
    assert_ne!(one, clock(1, None));
    assert_ne!(one, clock(2, None));
    assert_eq!(
        std::format!("{:?}", clock(1, None)),
        "ClockInfo { resolution: DomainDuration(1), monotonic: None }"
    );
}

/// A component that keeps the path it is issued at.
struct Named;

/// What [`Named`] issues at `Path`.
struct Part<Path>(core::marker::PhantomData<fn() -> Path>);

impl PoolSet for Named {
    type Pools<'id, Path: PoolPath> = Part<Path>;

    fn build<'id, Path: PoolPath>(_builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        Part(core::marker::PhantomData)
    }
}

/// The path a part was issued at.
fn path_of<Path>(_part: &Part<Path>) -> &'static str {
    core::any::type_name::<Path>()
}

#[test]
fn each_component_of_a_layout_is_issued_at_its_own_path() {
    let (first, (nested, second), ()) = Mint::<(Named, (Named, Named), ())>::new().into_pools();
    let paths = [path_of(&first), path_of(&nested), path_of(&second)];
    assert_ne!(paths[0], paths[1]);
    assert_ne!(paths[1], paths[2]);
    assert_ne!(paths[0], paths[2]);
}

#[test]
fn a_layouts_issuance_occupies_no_storage() {
    type Layout = (Named, (Named,));
    assert_eq!(core::mem::size_of::<Mint<'_, Layout>>(), 0);
    assert_eq!(core::mem::size_of::<PoolBuilder<'_>>(), 0);
    assert_eq!(core::mem::size_of::<Pools<'_, Layout>>(), 0);
    let () = Mint::<()>::new().into_pools();
}
