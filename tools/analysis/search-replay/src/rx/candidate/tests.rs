//! The candidates on searches made by hand.

use super::*;
use crate::rx::rule::Rule;
use crate::rx::{Bank, Round};

const fn at(i: i32, q: i32, power: i32) -> Attempt {
    Attempt { i, q, power }
}

fn search(stage: Stage, rounds: Vec<([u16; 2], Vec<Attempt>)>) -> Search {
    let end = rounds.last().map_or([0, 0], |(codes, _)| *codes);
    Search {
        pass: 0,
        bank: Bank::Wifi,
        index: 4,
        stage,
        rounds: rounds
            .into_iter()
            .map(|(codes, attempts)| Round { codes, attempts })
            .collect(),
        end,
        converged: true,
    }
}

/// A radio search with population 4: threshold 9, shift 2. I reads 4
/// a code above 100.
fn radio() -> (Search, Rule) {
    let search = search(
        Stage::Radio,
        vec![
            ([140, 100], vec![at(160, 0, 10)]),
            ([100, 100], vec![at(0, 0, 50), at(0, 0, 40), at(2, 0, 20)]),
        ],
    );
    let rule = Rule::of(&search, 4);
    (search, rule)
}

fn run_on(candidate: Candidate, search: &Search, rule: Rule) -> Outcome {
    let mut model = Model::new(search, [Some(400), Some(100)]).unwrap();
    run(candidate, search, rule, &mut model).unwrap()
}

#[test]
fn the_vendor_s_step_replays_the_record() {
    let (search, rule) = radio();
    let vendor = run_on(Candidate::Vendor, &search, rule);
    assert_eq!(
        (
            vendor.rounds,
            vendor.attempts,
            vendor.modelled,
            vendor.attempts_modelled
        ),
        (2, 4, 0, 0)
    );
    assert_eq!(
        (vendor.end, vendor.offset, vendor.converged, vendor.first),
        ([100, 100], [2, 0], true, false)
    );
    let check = run_on(Candidate::Check, &search, rule);
    assert_eq!(check, vendor);
}

#[test]
fn the_line_goes_to_the_zero_of_its_last_two_observations() {
    // I reads 2 a code, its zero at 100; the vendor's step moves a quarter
    // of the offset (shift 2), so it falls short four rounds running.
    let search = search(
        Stage::Radio,
        vec![
            ([140, 100], vec![at(80, 0, 10)]),
            ([120, 100], vec![at(40, 0, 10)]),
            ([110, 100], vec![at(20, 0, 10)]),
            ([105, 100], vec![at(10, 0, 10)]),
            ([103, 100], vec![at(6, 0, 10)]),
        ],
    );
    let rule = Rule::of(&search, 4);
    let mut vendor_model = Model::new(&search, [Some(200), Some(100)]).unwrap();
    let vendor = run(Candidate::Vendor, &search, rule, &mut vendor_model).unwrap();
    assert_eq!((vendor.rounds, vendor.end), (5, [103, 100]));
    let mut line_model = Model::new(&search, [Some(200), Some(100)]).unwrap();
    let line = run(Candidate::Line, &search, rule, &mut line_model).unwrap();
    // The zero of 80 at 140 and 40 at 120 is 100, which the record did not
    // hold: the model answers it, from 103 at 2 a code: 0.
    assert_eq!(
        (line.rounds, line.end, line.offset, line.converged),
        (3, [100, 100], [0, 0], true)
    );
    assert_eq!(line.modelled, 1);
}

#[test]
fn an_average_takes_a_fixed_number_of_attempts_and_counts_those_the_record_lacks() {
    let (search, rule) = radio();
    let average = run_on(Candidate::Average { attempts: 2 }, &search, rule);
    // The first round holds one attempt of two: one modelled. The second
    // holds three: the first two averaged, their power 45 still ends the
    // radio's round under its threshold, offset 0.
    assert_eq!(
        (
            average.rounds,
            average.attempts,
            average.attempts_modelled,
            average.modelled
        ),
        (2, 4, 1, 0)
    );
    assert_eq!((average.end, average.offset), ([100, 100], [0, 0]));
    assert_eq!(
        mean(&[at(1, -3, 10), at(2, 4, 21)]),
        Attempt {
            i: 1,
            q: 0,
            power: 15
        }
    );
}

#[test]
fn the_names_of_the_candidates() {
    assert_eq!(Candidate::Average { attempts: 3 }.name(), "average of 3");
    assert_eq!(Candidate::Line.name(), "line solved");
}
