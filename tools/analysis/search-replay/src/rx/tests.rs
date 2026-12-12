//! The reader and the estimate's split, on records made by hand.

use super::*;

/// One pass: a radio search of two rounds, a baseband search of one, the
/// points of another search between.
const ONE_PASS: &str = r#"[{"pass": 3, "cycles": 1, "temperature": 22, "dropped": 0, "points": [
    {"kind": "rx_search", "bank": "wifi", "index": 4, "radio": true},
    {"kind": "rx_codes", "i": 256, "q": 256},
    {"kind": "rx_attempt", "i": 40, "q": -20, "power": 50},
    {"kind": "rx_attempt", "i": 30, "q": -10, "power": 20},
    {"kind": "tx_row", "row": 0, "bb_gain": 0},
    {"kind": "rx_codes", "i": 246, "q": 261},
    {"kind": "rx_attempt", "i": 2, "q": 1, "power": 9},
    {"kind": "rx_end", "converged": true, "i": 246, "q": 261},
    {"kind": "rx_search", "bank": "shared", "index": 0, "radio": false},
    {"kind": "rx_codes", "i": 100, "q": 200},
    {"kind": "rx_attempt", "i": 10, "q": 10, "power": 11},
    {"kind": "rx_attempt", "i": 12, "q": 9, "power": 12},
    {"kind": "rx_end", "converged": true, "i": 100, "q": 200}
]}]"#;

const fn attempt(i: i32, q: i32, power: i32) -> Attempt {
    Attempt { i, q, power }
}

#[test]
fn a_pass_is_read_as_its_searches_rounds_and_attempts_in_order() {
    let read = searches(ONE_PASS.as_bytes()).unwrap();
    assert_eq!(
        read,
        [
            Search {
                pass: 3,
                bank: Bank::Wifi,
                index: 4,
                stage: Stage::Radio,
                rounds: vec![
                    Round {
                        codes: [256, 256],
                        attempts: vec![attempt(40, -20, 50), attempt(30, -10, 20)],
                    },
                    Round {
                        codes: [246, 261],
                        attempts: vec![attempt(2, 1, 9)],
                    },
                ],
                end: [246, 261],
                converged: true,
            },
            Search {
                pass: 3,
                bank: Bank::Shared,
                index: 0,
                stage: Stage::Baseband,
                rounds: vec![Round {
                    codes: [100, 200],
                    attempts: vec![attempt(10, 10, 11), attempt(12, 9, 12)],
                }],
                end: [100, 200],
                converged: true,
            },
        ]
    );
}

#[test]
fn a_record_that_lost_points_or_holds_a_point_outside_a_search_is_refused() {
    let dropped = ONE_PASS.replace(r#""dropped": 0"#, r#""dropped": 2"#);
    assert_eq!(
        searches(dropped.as_bytes()),
        Err(Refusal::Dropped {
            pass: 3,
            dropped: 2
        })
    );
    let bank = ONE_PASS.replace(r#""bank": "wifi""#, r#""bank": "other""#);
    assert_eq!(
        searches(bank.as_bytes()),
        Err(Refusal::Bank {
            pass: 3,
            bank: "other".to_owned()
        })
    );
    let outside =
        r#"[{"pass": 1, "dropped": 0, "points": [{"kind": "rx_codes", "i": 1, "q": 2}]}]"#;
    assert_eq!(
        searches(outside.as_bytes()),
        Err(Refusal::Outside { pass: 1 })
    );
    let attempt_first = r#"[{"pass": 1, "dropped": 0, "points": [
        {"kind": "rx_search", "bank": "wifi", "index": 0, "radio": true},
        {"kind": "rx_attempt", "i": 1, "q": 2, "power": 3}]}]"#;
    assert_eq!(
        searches(attempt_first.as_bytes()),
        Err(Refusal::Outside { pass: 1 })
    );
    let unended = ONE_PASS.replace(
        r#"{"kind": "rx_end", "converged": true, "i": 246, "q": 261},"#,
        "",
    );
    assert_eq!(
        searches(unended.as_bytes()),
        Err(Refusal::Unended { pass: 3 })
    );
    let roundless = r#"[{"pass": 1, "dropped": 0, "points": [
        {"kind": "rx_search", "bank": "wifi", "index": 0, "radio": true},
        {"kind": "rx_end", "converged": true, "i": 1, "q": 2}]}]"#;
    assert_eq!(
        searches(roundless.as_bytes()),
        Err(Refusal::Unended { pass: 1 })
    );
    assert!(matches!(searches(b"{}"), Err(Refusal::Json(_))));
}

#[test]
fn an_estimate_ends_quiet_settled_after_three_or_exhausted_after_eight() {
    let quiet = estimate(&[attempt(5, 5, 50), attempt(1, 2, 30)]).unwrap();
    assert_eq!(
        (quiet.attempts, quiet.answer, quiet.ended),
        (2, attempt(1, 2, 30), Ended::Quiet)
    );
    let settled = estimate(&[attempt(1, 1, 60), attempt(2, 2, 47), attempt(3, 3, 50)]).unwrap();
    assert_eq!(
        (settled.answer, settled.ended),
        (attempt(2, 2, 47), Ended::Settled)
    );
    let loud: Vec<Attempt> = (0..8).map(|at| attempt(at, at, 60 - at)).collect();
    let exhausted = estimate(&loud).unwrap();
    // The least power's attempt, its power the sentinel.
    assert_eq!(
        (exhausted.attempts, exhausted.answer, exhausted.ended),
        (8, attempt(7, 7, SENTINEL), Ended::Exhausted)
    );
    // The rule ends before the last attempt, or not by it: no estimate.
    assert_eq!(estimate(&[attempt(0, 0, 10), attempt(0, 0, 10)]), None);
    assert_eq!(estimate(&[attempt(0, 0, 50), attempt(0, 0, 49)]), None);
    assert_eq!(estimate(&[]), None);
}

#[test]
fn a_baseband_round_splits_into_its_low_and_high_estimates_when_one_split_explains_it() {
    let low = [attempt(0, 0, 60), attempt(0, 0, 30)];
    let high = [attempt(9, 9, 20)];
    let round: Vec<Attempt> = low.iter().chain(&high).copied().collect();
    let made = estimates(Stage::Baseband, &round).unwrap();
    assert_eq!(
        made.iter().map(|made| made.attempts).collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(
        observed(Stage::Baseband, &made),
        Some(Observed {
            offset: [9, 9],
            power: 30
        })
    );
    // A high estimate whose 47 after three attempts did not end it: an
    // attempt the record does not say was refused.
    let refused: Vec<Attempt> = [13, 47, 53, 53, 53, 53, 53, 53, 53]
        .map(|power| attempt(0, 0, power))
        .to_vec();
    assert_eq!(estimates(Stage::Baseband, &refused), None);
    assert_eq!(
        estimates(Stage::Radio, &[attempt(3, 4, 10)])
            .and_then(|made| observed(Stage::Radio, &made)),
        Some(Observed {
            offset: [3, 4],
            power: 10
        })
    );
}

#[test]
fn a_pass_that_lost_points_is_refused_or_read_up_to_its_last_ended_search() {
    // A pass whose journal filled: its second search cut off by its end.
    let full = r#"[{"pass": 5, "dropped": 9, "points": [
        {"kind": "rx_search", "bank": "wifi", "index": 0, "radio": true},
        {"kind": "rx_codes", "i": 1, "q": 2},
        {"kind": "rx_attempt", "i": 0, "q": 0, "power": 9},
        {"kind": "rx_end", "converged": true, "i": 1, "q": 2},
        {"kind": "rx_search", "bank": "wifi", "index": 1, "radio": true},
        {"kind": "rx_codes", "i": 3, "q": 4}]}]"#;
    assert_eq!(
        searches(full.as_bytes()),
        Err(Refusal::Dropped {
            pass: 5,
            dropped: 9
        })
    );
    let (kept, cut) = read(full.as_bytes(), Drops::KeepEnded).unwrap();
    assert_eq!((kept.len(), cut), (1, 1));
    assert_eq!(kept[0].end, [1, 2]);
    // A pass that lost nothing still refuses a search it does not end.
    let whole = full.replace(r#""dropped": 9"#, r#""dropped": 0"#);
    assert_eq!(
        read(whole.as_bytes(), Drops::KeepEnded),
        Err(Refusal::Unended { pass: 5 })
    );
}
