use super::{Refusal, Scan, scans};

/// A pass as the record writes it, the points of another search between.
const ONE_PASS: &str = r#"[{"pass": 0, "cycles": 1, "temperature": 22, "dropped": 0, "points": [
    {"kind": "rx_codes", "i": 256, "q": 256},
    {"kind": "tx_row", "row": 0, "bb_gain": 0},
    {"kind": "tx_point", "component": 0, "direction": "trial_up", "code": 268, "sar": 1681},
    {"kind": "tx_point", "component": 0, "direction": "trial_down", "code": 248, "sar": 1672},
    {"kind": "tx_point", "component": 1, "direction": "trial_up", "code": 264, "sar": 1669},
    {"kind": "rx_end", "converged": true, "i": 1, "q": 2},
    {"kind": "tx_row", "row": 1, "bb_gain": 128},
    {"kind": "tx_point", "component": 0, "direction": "trial_up", "code": 268, "sar": 1670},
    {"kind": "tx_point", "component": 1, "direction": "trial_up", "code": 264, "sar": 1660}
]}]"#;

#[test]
fn a_pass_is_read_as_its_rows_scans_in_order() {
    let read = scans(ONE_PASS.as_bytes()).unwrap();
    assert_eq!(
        read,
        [
            Scan {
                pass: 0,
                row: 0,
                points: [vec![(268, 1681), (248, 1672)], vec![(264, 1669)]],
            },
            Scan {
                pass: 0,
                row: 1,
                points: [vec![(268, 1670)], vec![(264, 1660)]],
            },
        ]
    );
    assert_eq!(read[0].start(), Some([258, 254]));
}

#[test]
fn a_pass_that_lost_points_is_refused() {
    let lost = ONE_PASS.replace("\"dropped\": 0", "\"dropped\": 3");
    assert_eq!(
        scans(lost.as_bytes()),
        Err(Refusal::Dropped {
            pass: 0,
            dropped: 3
        })
    );
}

#[test]
fn a_point_outside_a_row_or_of_a_third_component_is_refused() {
    let rowless = r#"[{"pass": 1, "dropped": 0, "points": [
        {"kind": "tx_point", "component": 0, "direction": "up", "code": 1, "sar": 2}]}]"#;
    assert_eq!(scans(rowless.as_bytes()), Err(Refusal::Rowless { pass: 1 }));
    let third = ONE_PASS.replace(
        "\"component\": 1, \"direction\": \"trial_up\", \"code\": 264, \"sar\": 1669",
        "\"component\": 2, \"direction\": \"up\", \"code\": 264, \"sar\": 1669",
    );
    assert_eq!(
        scans(third.as_bytes()),
        Err(Refusal::Component {
            pass: 0,
            component: 2
        })
    );
}

#[test]
fn a_row_without_one_component_s_points_is_refused() {
    let half = r#"[{"pass": 2, "dropped": 0, "points": [
        {"kind": "tx_row", "row": 0, "bb_gain": 0},
        {"kind": "tx_point", "component": 0, "direction": "up", "code": 1, "sar": 2}]}]"#;
    assert_eq!(
        scans(half.as_bytes()),
        Err(Refusal::Empty { pass: 2, row: 0 })
    );
}
