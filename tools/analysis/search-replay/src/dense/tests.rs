use std::collections::BTreeMap;

use super::{Model, Row, deviation, leakage, means, rows};
use crate::record::Refusal;
use crate::replay::Curve;

const RECORD: &str = r#"[{"pass": 0, "dropped": 0, "candidates": null, "points": [
    {"kind": "tx_row", "row": 0, "bb_gain": 0},
    {"kind": "tx_dense", "component": 0, "repeat": 1, "code": 250, "sar": 100},
    {"kind": "tx_dense", "component": 0, "repeat": 2, "code": 250, "sar": 103},
    {"kind": "tx_dense", "component": 1, "repeat": 1, "code": 254, "sar": 90},
    {"kind": "tx_point", "component": 0, "direction": "up", "code": 268, "sar": 1},
    {"kind": "tx_leak", "candidate": 0, "first": 258, "second": 254, "sar": 1646},
    {"kind": "tx_leak", "candidate": 1, "first": 259, "second": 254, "sar": 1645}
]}]"#;

#[test]
fn a_record_s_dense_points_and_leaks_are_read_by_row() {
    let read = rows(RECORD.as_bytes()).unwrap();
    assert_eq!(
        read,
        [Row {
            pass: 0,
            row: 0,
            dense: [vec![(250, 100), (250, 103)], vec![(254, 90)]],
            leaks: vec![(0, 1646), (1, 1645)],
        }]
    );
    let lost = RECORD.replace("\"dropped\": 0", "\"dropped\": 1");
    assert_eq!(
        rows(lost.as_bytes()),
        Err(Refusal::Dropped {
            pass: 0,
            dropped: 1
        })
    );
}

#[test]
fn a_code_s_mean_is_in_tenths() {
    assert_eq!(
        means(&[(250, 100), (250, 103)]),
        BTreeMap::from([(250, 1015)])
    );
}

/// Tenths of `y = 1000 + 3 (x - 258)^2` (a parabola) at 246..=270.
fn parabola_curve() -> BTreeMap<u16, i64> {
    (246..=270)
        .map(|code: u16| {
            let square = i64::from(code.abs_diff(258)).pow(2);
            (
                code,
                square
                    .saturating_mul(3)
                    .saturating_add(1000)
                    .saturating_mul(10),
            )
        })
        .collect()
}

#[test]
fn each_model_fits_its_own_form_exactly_and_the_others_less_well() {
    let parabola = parabola_curve();
    assert_eq!(Model::Parabola.fit(&parabola), Some(0));
    assert!(Model::V.fit(&parabola).unwrap() > 50);
    // A V at 258.5: 1000 + 40 |x - 258.5|.
    let v: BTreeMap<u16, i64> = (246..=270)
        .map(|code: u16| {
            (
                code,
                10_000 + 400 * (i64::from(code) * 10 - 2585).abs() / 10,
            )
        })
        .collect();
    assert_eq!(Model::V.fit(&v), Some(0));
    assert!(Model::Parabola.fit(&v).unwrap() > 50);
}

#[test]
fn a_parabola_fitted_through_the_outer_points_is_compared_with_the_measured_curve() {
    let outer: Vec<(u16, u16)> = (240..=248)
        .chain(268..=276)
        .map(|code: u16| (code, 1000 + 3 * code.abs_diff(258).pow(2)))
        .collect();
    let fit = Curve::of(&outer);
    assert_eq!(deviation(&fit, &parabola_curve()), Some(0));
    let mut bent = parabola_curve();
    bent.insert(258, 10_050);
    assert_eq!(deviation(&fit, &bent), Some(50));
}

#[test]
fn each_candidate_s_mean_leakage_is_in_hundredths() {
    let row = Row {
        leaks: vec![(0, 1646), (0, 1645), (1, 1650)],
        ..Row::default()
    };
    let means = leakage(&[row]);
    assert_eq!(means.get(&0), Some(&(164_550, 2)));
    assert_eq!(means.get(&1), Some(&(165_000, 1)));
}
