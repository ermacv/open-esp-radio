use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, EdcaParameterSet, SupportedEdca};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

fn edca() -> SupportedEdca<ModelCaps> {
    SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT).expect("the standard's defaults fit")
}

/// The number of a repeat of `draw` that starts `micros` behind the read of the end that nobody answered.
fn repeat(draw: u32, micros: u64) -> u32 {
    let set = edca();
    let window = set.widened(BEST_EFFORT, set.least(BEST_EFFORT));
    let contention = set.contention(BEST_EFFORT, window, BackoffDraw(draw));
    number(contention, Some(Duration::from_micros(micros))).get()
}

/// Two repeats that start in one slot part by their draws, whatever has passed before them.
#[test]
fn repeats_of_two_draws_part_by_them() {
    for micros in [0, 40, 170, 350, 1_500] {
        let least = repeat(0, micros);
        for draw in 0..32 {
            assert_eq!(repeat(draw, micros) - least, draw);
        }
    }
}

/// The least number is never behind the start: the medium's idle time until then is shorter, its AIFS among it.
#[test]
fn the_least_number_runs_out_no_sooner_than_the_start() {
    for micros in 0..2_000 {
        // The end of the MAC's wait was read 64 us behind it at the most.
        let idle = micros + 64;
        let counted = 10 + 27 + 9 * u64::from(repeat(0, micros));
        assert!(counted >= idle, "{micros}");
        assert!(counted < idle + 2 * 9, "{micros}");
    }
}

/// A first try, or one behind an answer, is written as it was drawn, and so is a repeat of an opening that read
/// no end, and one so late that the field does not hold what has passed.
#[test]
fn a_draw_goes_as_it_is_where_nothing_is_to_be_counted() {
    let set = edca();
    let least = set.least(BEST_EFFORT);
    let first = set.contention(BEST_EFFORT, least, BackoffDraw(7));
    let behind = Some(Duration::from_micros(350));
    assert_eq!(number(first, behind).get(), 7);
    let failed = set.contention(BEST_EFFORT, set.widened(BEST_EFFORT, least), BackoffDraw(7));
    assert_eq!(number(failed, None).get(), 7);
    assert_eq!(repeat(7, 9_300), 7);
    assert_eq!(repeat(7, u64::MAX), 7);
}
