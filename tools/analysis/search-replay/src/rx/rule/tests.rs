//! The vendor's step and its replay, on searches made by hand.

use super::*;
use crate::rx::{Attempt, Round};

const fn quiet(i: i32, q: i32) -> Attempt {
    Attempt { i, q, power: 10 }
}

fn baseband(bank: Bank, index: u8, rounds: Vec<Round>, end: [u16; 2]) -> Search {
    Search {
        pass: 0,
        bank,
        index,
        stage: Stage::Baseband,
        rounds,
        end,
        converged: true,
    }
}

fn round(codes: [u16; 2], attempts: Vec<Attempt>) -> Round {
    Round { codes, attempts }
}

#[test]
fn the_shared_baseband_moves_each_component_over_its_threshold_by_its_offset_shifted() {
    let rule = Rule {
        stage: Stage::Baseband,
        bank: Bank::Shared,
        index: 0,
        population: 0,
    };
    assert_eq!((rule.threshold(), rule.shift(), rule.rounds()), (25, 5, 12));
    // I over its threshold moves by 100 >> 5; Q under it stays.
    let observed = Observed {
        offset: [100, -20],
        power: 10,
    };
    assert_eq!(rule.step([256, 256], observed), Step::Next([253, 256]));
    // A power of 45 corrects nothing, yet does not converge.
    let loud = Observed {
        offset: [100, 0],
        power: 45,
    };
    assert_eq!(rule.step([256, 256], loud), Step::Next([256, 256]));
    let near = Observed {
        offset: [25, -25],
        power: 45,
    };
    assert_eq!(rule.step([1, 2], near), Step::Converged);
    assert_eq!(
        rule.step([1, 2], Observed { power: 46, ..near }),
        Step::Next([1, 2])
    );
    // The code stays within nine bits.
    let far = Observed {
        offset: [-32 * 600, 32 * 600],
        power: 10,
    };
    assert_eq!(rule.step([10, 10], far), Step::Next([511, 0]));
}

#[test]
fn the_wifi_baseband_above_its_second_gain_moves_five_codes_at_most_and_the_radio_by_its_population()
 {
    let wifi = |index| Rule {
        stage: Stage::Baseband,
        bank: Bank::Wifi,
        index,
        population: 0,
    };
    let observed = Observed {
        offset: [80, -80],
        power: 10,
    };
    assert_eq!(wifi(1).step([100, 100], observed), Step::Next([80, 120]));
    assert_eq!(wifi(2).step([100, 100], observed), Step::Next([95, 105]));
    let radio = Rule {
        stage: Stage::Radio,
        bank: Bank::Wifi,
        index: 4,
        population: 4,
    };
    assert_eq!(
        (radio.threshold(), radio.shift(), radio.rounds()),
        (9, 2, 8)
    );
    assert_eq!(radio.step([100, 100], observed), Step::Next([80, 120]));
    let low = Rule {
        population: 1,
        ..radio
    };
    assert_eq!((low.threshold(), low.shift()), (3, 0));
}

#[test]
fn a_search_replays_when_the_rule_asks_every_recorded_word_and_ends_at_its_end() {
    let search = baseband(
        Bank::Shared,
        0,
        vec![
            round([256, 256], vec![quiet(0, 0), quiet(100, 0)]),
            round([253, 256], vec![quiet(0, 0), quiet(10, 0)]),
        ],
        [253, 256],
    );
    let rule = Rule::of(&search, 0);
    assert_eq!(replay(rule, &search), Ok(()));
    let mut wrong_word = search.clone();
    if let Some(second) = wrong_word.rounds.get_mut(1) {
        second.codes = [252, 256];
    }
    assert_eq!(replay(rule, &wrong_word), Err(Departure::Word { round: 0 }));
    let mut early = search.clone();
    early.rounds.truncate(1);
    assert_eq!(replay(rule, &early), Err(Departure::End { round: 0 }));
    let mut end_word = search.clone();
    end_word.end = [1, 1];
    assert_eq!(replay(rule, &end_word), Err(Departure::EndWord));
    let mut unexplained = search;
    if let Some(first) = unexplained.rounds.get_mut(0) {
        first.attempts = vec![quiet(0, 0)];
    }
    assert_eq!(
        replay(rule, &unexplained),
        Err(Departure::Unexplained { round: 0 })
    );
}

#[test]
fn a_radio_gain_s_population_is_the_least_with_which_all_its_searches_replay() {
    let radio = |rounds: Vec<Round>, end| Search {
        pass: 0,
        bank: Bank::Wifi,
        index: 3,
        stage: Stage::Radio,
        rounds,
        end,
        converged: true,
    };
    // An offset of 20 moved the code by 10: shift 1, population 3; an
    // offset of 6 under 7, population 3's threshold, ended it.
    let moved = radio(
        vec![
            round([100, 100], vec![quiet(20, 0)]),
            round([90, 100], vec![quiet(6, 0)]),
        ],
        [90, 100],
    );
    let found = populations(std::slice::from_ref(&moved));
    assert_eq!(
        found.get(&3),
        Some(&Population::Least {
            population: 3,
            consistent: 1
        })
    );
    assert_eq!(rule_of(&moved, &found).map(|rule| rule.population), Some(3));
    // A second search no population replays with the first.
    let other = radio(
        vec![
            round([100, 100], vec![quiet(20, 0)]),
            round([80, 100], vec![quiet(0, 0)]),
        ],
        [80, 100],
    );
    let none = populations(&[moved.clone(), other]);
    assert_eq!(none.get(&3), Some(&Population::None));
    assert_eq!(rule_of(&moved, &none), None);
}
