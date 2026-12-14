use super::{Curve, Start, render, row, searches};
use crate::{Reading, Search};

const QUIET: Curve = Curve {
    least: [250, 270],
    rise: 4,
    noise: Reading::new(0),
};

#[test]
fn without_noise_every_search_but_the_step_scan_lands_on_the_least_word() {
    for search in searches(Start::Cold).into_iter().skip(1) {
        let found = row(QUIET, search, Start::Cold, 3);
        assert!(found.from_least[1] <= 1, "{search:?}: {found:?}");
    }
}

#[test]
fn the_step_scan_without_noise_is_its_own_reference() {
    let found = row(QUIET, Search::Step, Start::Cold, 3);
    assert_eq!(found.from_reference, [0, 0]);
}

#[test]
fn a_warm_start_measures_less_than_a_cold_one() {
    let warm_start = Start::Warm { drift: 2 };
    for (cold, warm) in searches(Start::Cold)
        .into_iter()
        .zip(searches(warm_start))
        .skip(1)
    {
        let cold = row(QUIET, cold, Start::Cold, 3).measurements[1];
        let warm = row(QUIET, warm, warm_start, 3).measurements[1];
        assert!(warm <= cold, "{warm} > {cold}");
    }
}

#[test]
fn the_runs_are_the_same_from_the_same_seeds() {
    let noisy = Curve {
        noise: Reading::new(6),
        ..QUIET
    };
    let a = row(noisy, Search::Golden { reach: 60 }, Start::Cold, 20);
    let b = row(noisy, Search::Golden { reach: 60 }, Start::Cold, 20);
    assert_eq!(
        (a.measurements, a.from_least),
        (b.measurements, b.from_least)
    );
    assert!(render(&[a]).contains("250,270\t4\t6\tgolden 60\tcold\t"));
}
