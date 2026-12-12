//! The tables on a record made by hand.

use super::*;

/// Two passes, each a radio search of two rounds, the second pass's
/// first round loud.
const TWO_PASSES: &str = r#"[
 {"pass": 0, "dropped": 0, "points": [
    {"kind": "rx_search", "bank": "wifi", "index": 4, "radio": true},
    {"kind": "rx_codes", "i": 140, "q": 100},
    {"kind": "rx_attempt", "i": 160, "q": 0, "power": 10},
    {"kind": "rx_codes", "i": 100, "q": 100},
    {"kind": "rx_attempt", "i": 2, "q": 0, "power": 10},
    {"kind": "rx_end", "converged": true, "i": 100, "q": 100}]},
 {"pass": 1, "dropped": 0, "points": [
    {"kind": "rx_search", "bank": "wifi", "index": 4, "radio": true},
    {"kind": "rx_codes", "i": 140, "q": 100},
    {"kind": "rx_attempt", "i": 170, "q": 0, "power": 60},
    {"kind": "rx_attempt", "i": 150, "q": 0, "power": 50},
    {"kind": "rx_attempt", "i": 160, "q": 0, "power": 40},
    {"kind": "rx_codes", "i": 100, "q": 100},
    {"kind": "rx_attempt", "i": 1, "q": 0, "power": 10},
    {"kind": "rx_end", "converged": true, "i": 100, "q": 100}]}
]"#;

#[test]
fn tenths_and_ratios_print_as_decimals() {
    assert_eq!(tenths(125), "12.5");
    assert_eq!(tenths(-7), "-0.7");
    assert_eq!(ratio(1, 3, 1000), 333);
    assert_eq!(ratio(1, 0, 10), 0);
}

#[test]
fn the_report_counts_rounds_attempts_and_estimates_and_replays_the_vendor() {
    let searches = crate::rx::searches(TWO_PASSES.as_bytes()).unwrap();
    let out = report("hand", &searches);
    // Two searches of two rounds, none ended at its first; four estimates,
    // six attempts, one settled after three.
    assert!(
        out.contains("| radio | 2 | 2.0, 2 | 0.0 % | 1.5, 3 | 3 / 1 / 0 | 3.0 | 0 |"),
        "{out}"
    );
    // Gain 4's population: an offset of 160 moved 40 codes.
    assert!(out.contains("| 4 | 4 | 1 |"), "{out}");
    assert!(
        out.contains("| radio | vendor's step | 2 | 2.0 | 3.0 | 0.0 % | 0.0 % | 100.0 % | 0.0, 0 | 100.0 % | 1.5 |"),
        "{out}"
    );
    assert!(out.contains("in 2 of 2 searches"), "{out}");
    assert!(
        out.contains("(check: the first round ends it) | 0 of 2"),
        "{out}"
    );
}
