//! The unconverged searches' tables on records made by hand.

use super::*;
use crate::rx::Round;

fn search(pass: u32, index: u8, start: [u16; 2], end: [u16; 2], converged: bool) -> Search {
    Search {
        pass,
        bank: Bank::Wifi,
        index,
        stage: Stage::Baseband,
        rounds: vec![
            Round {
                codes: start,
                attempts: Vec::new(),
            };
            if converged { 2 } else { 12 }
        ],
        end,
        converged,
    }
}

#[test]
fn each_search_that_did_not_converge_is_set_against_its_gain_s_converged_ends() {
    let loud = [
        search(0, 7, [259, 304], [258, 303], true),
        search(1, 7, [259, 304], [259, 304], false),
        search(2, 7, [258, 303], [258, 303], true),
        search(1, 6, [1, 2], [1, 2], true),
    ];
    let quiet = [
        search(0, 7, [259, 304], [258, 303], true),
        search(1, 7, [258, 303], [257, 303], true),
    ];
    let out = report(&[
        Record {
            label: "loud",
            searches: &loud,
            cut: 1,
        },
        Record {
            label: "quiet",
            searches: &quiet,
            cut: 0,
        },
    ]);
    assert!(out.contains("| loud | baseband | 3 | 4 | 1 | 1 |"), "{out}");
    assert!(
        out.contains("| quiet | baseband | 2 | 2 | 0 | 0 |"),
        "{out}"
    );
    assert!(out.contains("| loud | radio | 3 | 0 | 0 | 1 |"), "{out}");
    // The unconverged search: its own pass left out of its record's ends.
    assert!(
        out.contains(
            "| loud | 1 | baseband Wi-Fi 7 | 12 | (259, 304) | (259, 304) | (258, 303) x2 | quiet: (257, 303) x1, (258, 303) x1 |"
        ),
        "{out}"
    );
    assert_eq!(out.matches("| loud | 1 |").count(), 1, "{out}");
}
