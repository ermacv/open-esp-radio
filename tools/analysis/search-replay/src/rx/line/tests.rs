//! The line's measures and the model's answers, on searches made by hand.

use super::*;
use crate::rx::{Attempt, Bank, Round};

const fn quiet(i: i32, q: i32) -> Attempt {
    Attempt { i, q, power: 10 }
}

fn radio(rounds: Vec<([u16; 2], Vec<Attempt>)>) -> Search {
    Search {
        pass: 0,
        bank: Bank::Wifi,
        index: 0,
        stage: Stage::Radio,
        rounds: rounds
            .into_iter()
            .map(|(codes, attempts)| Round { codes, attempts })
            .collect(),
        end: [0, 0],
        converged: true,
    }
}

#[test]
fn medians_quartiles_and_the_rms_are_taken_on_sorted_values() {
    assert_eq!(median(&mut [5, 1, 3]), Some(3));
    assert_eq!(median(&mut []), None);
    assert_eq!(quartiles(&mut [4, 1, 3, 2]), Some([2, 3, 4]));
    assert_eq!(rms(&[3, -4, 0]), Some(2));
    assert_eq!(rms(&[]), None);
}

#[test]
fn a_gain_s_slopes_come_from_rounds_whose_word_moved_and_repeats_from_rounds_at_one_word() {
    // I falls 2 a code; Q's code never moves. The third round repeats the
    // second's word.
    let search = radio(vec![
        ([100, 50], vec![quiet(20, 7)]),
        ([90, 50], vec![quiet(0, 5)]),
        ([90, 50], vec![quiet(3, 5)]),
    ]);
    let measured = measured(&[search]);
    let line = &measured[&(Stage::Radio, Bank::Wifi, 0)];
    assert_eq!(line.slopes, [vec![200], vec![]]);
    assert_eq!(line.repeats, [3, 0]);
    // On the line through the first round at 2 a code: the second round
    // sits on it, the third 3 off.
    assert_eq!(line.residuals, [0, 30]);
}

#[test]
fn the_attempts_of_an_estimate_spread_about_their_mean() {
    let attempts = [
        Attempt {
            i: 10,
            q: 0,
            power: 50,
        },
        Attempt {
            i: 20,
            q: 0,
            power: 40,
        },
        Attempt {
            i: 30,
            q: 6,
            power: 30,
        },
    ];
    let mut spread = Vec::new();
    attempt_spread(Stage::Radio, &attempts, &mut spread);
    assert_eq!(spread, [-100, 0, 100, -20, -20, 40]);
}

#[test]
fn the_model_gives_each_recorded_round_once_in_order_then_repeats_or_moves_along_the_line() {
    let search = radio(vec![
        ([100, 50], vec![quiet(20, 8)]),
        ([90, 50], vec![quiet(1, 8)]),
        ([90, 50], vec![quiet(2, 8)]),
    ]);
    let mut model = Model::new(&search, [Some(200), Some(100)]).unwrap();
    let at = |answer: Option<Answer>| {
        answer.map(|answer| (answer.point().round, answer.point().observed.offset))
    };
    assert!(matches!(model.answer([90, 50]), Some(Answer::Recorded(_))));
    assert_eq!(at(model.answer([90, 50])), Some((2, [2, 8])));
    // Asked again: the last recorded there, a repeat.
    assert!(matches!(model.answer([90, 50]), Some(Answer::Repeated(_))));
    // An unrecorded word: the nearest round (the first at 90, 50) moved
    // along the line, I by 2 and Q by 1 a code.
    let modelled = model.answer([93, 52]).unwrap();
    assert!(matches!(modelled, Answer::Modelled(_)));
    assert_eq!(modelled.point().round, 1);
    assert_eq!(modelled.point().observed.offset, [7, 10]);
    assert_eq!(model.recorded().len(), 3);
    assert!(Model::new(&radio(vec![([1, 1], vec![])]), [None, None]).is_none());
}

#[test]
fn a_gain_without_a_slope_takes_its_stage_and_bank_s_median() {
    let moving = radio(vec![
        ([100, 50], vec![quiet(20, 9)]),
        ([90, 40], vec![quiet(0, 1)]),
    ]);
    let mut still = radio(vec![([7, 7], vec![quiet(0, 0)])]);
    still.index = 2;
    let lines = measured(&[moving, still]);
    assert_eq!(
        slopes(&lines, (Stage::Radio, Bank::Wifi, 2)),
        [Some(200), Some(80)]
    );
    assert_eq!(
        slopes(&lines, (Stage::Baseband, Bank::Wifi, 2)),
        [None, None]
    );
    // A word that moves a component without a slope has no answer.
    let mut blind =
        Model::new(&radio(vec![([5, 5], vec![quiet(1, 1)])]), [Some(100), None]).unwrap();
    assert!(blind.answer([6, 5]).is_some());
    assert_eq!(blind.answer([5, 6]), None);
}
