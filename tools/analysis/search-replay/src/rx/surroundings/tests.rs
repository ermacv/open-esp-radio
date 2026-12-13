use super::*;
use crate::rx::{Attempt, Round};

const QUIET: Attempt = Attempt {
    i: 0,
    q: 0,
    power: 10,
};
const LOUD: Attempt = Attempt {
    i: 0,
    q: 0,
    power: 60,
};

/// A radio search of `pass` at `index`, one round a pattern: `true` a
/// round whose estimate is exhausted (eight loud attempts), `false` a
/// quiet one.
fn search(pass: u32, index: u8, rounds: &[bool], converged: bool) -> Search {
    Search {
        pass,
        bank: Bank::Wifi,
        index,
        stage: Stage::Radio,
        rounds: rounds
            .iter()
            .map(|&lost| Round {
                codes: [256, 256],
                attempts: if lost { vec![LOUD; 8] } else { vec![QUIET] },
            })
            .collect(),
        end: [256, 256],
        converged,
    }
}

/// Two passes: a quiet one, and one whose second gain loses two rounds in
/// a row and whose third converges after them.
fn record() -> Vec<Search> {
    vec![
        search(0, 0, &[false, false], true),
        search(0, 1, &[false], true),
        search(0, 2, &[false], true),
        search(1, 0, &[false, false], true),
        search(1, 1, &[true, true], false),
        search(1, 2, &[false], true),
    ]
}

fn table(text: &str, heading: &str) -> Vec<String> {
    text.split_once(heading)
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .lines()
        .skip_while(|line| !line.starts_with("|---"))
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_pass_s_lost_attempts_are_counted_with_their_runs() {
    let searches = record();
    let text = report(&[Record {
        label: "r",
        searches: &searches,
        transmit: &[],
    }]);
    assert_eq!(
        table(&text, "1. Where"),
        [
            "| r | 0 | 4 | 4 | 4 | 0 | 0 | 0 (0 %) | none | 0.0 | 0 |",
            "| r | 1 | 5 | 19 | 3 | 0 | 2 | 16 (84 %) | 2 | 1.6 | 0 |",
        ]
    );
    assert_eq!(
        table(&text, "By gain"),
        ["| r | radio Wi-Fi 1 | 2 | 3 | 2 | 17 | 16 (94 %) |"]
    );
}

#[test]
fn a_reading_at_the_start_misses_what_a_reading_at_the_lossy_gain_sees() {
    let searches = record();
    let text = report(&[Record {
        label: "r",
        searches: &searches,
        transmit: &[],
    }]);
    let rows = table(&text, "2. A reading");
    // At the start the first estimate is quiet in both passes: the busy
    // pass is called clear.
    assert!(rows.contains(&"| r | the pass's start | 1 | 1 | 0 | 1 | 0 | 2 | 0 |".to_owned()));
    // At the gain that lost attempts, one estimate tells them apart.
    assert!(rows.contains(&"| r | radio Wi-Fi 1 | 1 | 1 | 1 | 0 | 0 | 9 | 19 |".to_owned()));
}

#[test]
fn an_early_end_saves_the_attempts_after_it_and_gives_up_the_searches_left() {
    let searches = record();
    let text = report(&[Record {
        label: "r",
        searches: &searches,
        transmit: &[],
    }]);
    let rows = table(&text, "3. An early end");
    // Stopped at the first exhausted estimate: the second (8 attempts) and
    // the third gain's (1) are saved; the stopped search and the third,
    // which converged, are not finished.
    assert_eq!(rows[0], "| r | 1 | 1 | 9 | 39 % | 2 | 1 |");
    assert_eq!(rows[1], "| r | 2 | 1 | 1 | 4 % | 2 | 1 |");
    assert_eq!(rows[2], "| r | 4 | 0 | 0 | 0 % | 0 | 0 |");
}

#[test]
fn the_transmit_part_is_counted_in_the_passes_that_lost_no_points() {
    let json = br#"[
        {"pass":0,"dropped":0,"points":[{"kind":"rx_search"},{"kind":"tx_point"},{"kind":"tx_point"},{"kind":"tx_dense"}]},
        {"pass":1,"dropped":3,"points":[{"kind":"tx_point"}]}
    ]"#;
    let transmit = transmit(json).unwrap();
    assert_eq!(transmit[0].kinds.get("tx_point"), Some(&2));
    assert_eq!(transmit[1].dropped, 3);
    let searches = record();
    let text = report(&[Record {
        label: "r",
        searches: &searches,
        transmit: &transmit,
    }]);
    assert_eq!(
        table(&text, "4. The parts apart"),
        ["| r | 1 | tx_dense 1, tx_point 2 | 4 | 4 |"]
    );
    assert!(super::transmit(b"not json").is_err());
}
