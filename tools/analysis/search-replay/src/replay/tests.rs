use super::{Answer, Curve, Lookup, Mismatch, check, divide_rounded, noise};
use crate::record::Scan;
use crate::synthetic::Bowl;
use crate::{Code, Component, Measure, Reading, Word, step};

/// The scan the step scan makes over `bowl` from `start`, as a record
/// would hold it.
fn recorded(bowl: &mut Bowl, start: Word) -> (Scan, Word) {
    struct Recording<'b> {
        bowl: &'b mut Bowl,
        points: [Vec<(u16, u16)>; 2],
    }
    impl Measure for Recording<'_> {
        fn measure(&mut self, component: Component, word: Word) -> u16 {
            let sar = self.bowl.measure(component, word);
            let [first, second] = &mut self.points;
            match component {
                Component::First => first.push((component.of(word), sar)),
                Component::Second => second.push((component.of(word), sar)),
            }
            sar
        }
    }
    let mut recording = Recording {
        bowl,
        points: [Vec::new(), Vec::new()],
    };
    let result = step::scan(&mut recording, start);
    let scan = Scan {
        pass: 0,
        row: 0,
        points: recording.points,
    };
    (scan, result)
}

#[test]
fn the_step_scan_replayed_in_its_record_s_order_gives_the_recorded_result() {
    for (least, noise) in [([256, 256], 0), ([250, 262], 4), ([262, 249], 9)] {
        let (scan, result) = recorded(
            &mut Bowl::noisy(least, 4, Reading::new(noise), 7),
            [256, 256],
        );
        assert_eq!(scan.start(), Some([256, 256]));
        assert_eq!(check(&scan), Ok(result), "{least:?} {noise}");
    }
}

#[test]
fn a_code_the_record_does_not_hold_next_is_a_mismatch() {
    let (mut scan, _) = recorded(&mut Bowl::exact([256, 256], 4), [256, 256]);
    let [first, _] = &mut scan.points;
    if let Some(point) = first.get_mut(3) {
        point.0 = point.0.wrapping_add(1);
    }
    let mismatch = check(&scan).unwrap_err();
    assert_eq!((mismatch.component, mismatch.at), (Component::First, 3));
}

#[test]
fn a_record_with_a_point_more_or_less_than_the_scan_asks_is_a_mismatch() {
    let (scan, _) = recorded(&mut Bowl::exact([256, 256], 4), [256, 256]);
    let mut more = scan.clone();
    let [_, second] = &mut more.points;
    second.push((1, 1));
    let count = scan.of(Component::Second).len();
    assert_eq!(
        check(&more),
        Err(Mismatch {
            component: Component::Second,
            at: count,
            asked: None,
            recorded: Some(1),
        })
    );
    let mut less = scan;
    let [_, second] = &mut less.points;
    let last = second.pop().map(|(code, _)| code);
    assert_eq!(
        check(&less),
        Err(Mismatch {
            component: Component::Second,
            at: count - 1,
            asked: last,
            recorded: None,
        })
    );
}

#[test]
fn a_curve_answers_its_readings_and_models_the_codes_between() {
    // 1000 + 3 (x - 258)^2, read outside 249..=267 as the scan reads.
    let points: Vec<(u16, u16)> = (240..=248)
        .chain(268..=276)
        .map(|code: u16| (code, 1000 + 3 * code.abs_diff(258).pow(2)))
        .collect();
    let curve = Curve::of(&points);
    assert_eq!(
        curve.at(Code::new(268)),
        (Reading::new(1300), Answer::Recorded)
    );
    assert_eq!(
        curve.at(Code::new(258)),
        (Reading::new(1000), Answer::Modelled)
    );
    assert_eq!(
        curve.at(Code::new(255)),
        (Reading::new(1027), Answer::Modelled)
    );
    assert_eq!(curve.least(), Some(258));
}

#[test]
fn repeated_readings_average_and_give_the_noise() {
    let curve = Curve::of(&[(10, 100), (10, 104), (11, 200), (12, 300)]);
    assert_eq!(
        curve.at(Code::new(10)),
        (Reading::new(102), Answer::Recorded)
    );
    let scan = Scan {
        pass: 0,
        row: 0,
        points: [
            vec![(10, 100), (10, 106)],
            vec![(20, 50), (20, 42), (21, 1)],
        ],
    };
    // Differences 6 and 8: sqrt((36 + 64) / 2 / 2) = 5.
    assert_eq!(noise(&[scan]), Some(Reading::new(5)));
    assert_eq!(noise(&[]), None);
}

#[test]
fn a_lookup_counts_the_model_s_answers() {
    let points: Vec<(u16, u16)> = [(240, 1100), (248, 1010), (268, 1010), (276, 1100)].to_vec();
    let curves = [Curve::of(&points), Curve::of(&points)];
    let mut lookup = Lookup::new(&curves, Reading::new(0), 1);
    assert_eq!(lookup.measure(Component::First, [248, 0]), 1010);
    lookup.measure(Component::Second, [0, 258]);
    assert_eq!(lookup.modelled, 1);
}

#[test]
fn rounding_is_to_the_nearest_with_halves_up() {
    assert_eq!(divide_rounded(7, 2), Some(4));
    assert_eq!(divide_rounded(-7, 2), Some(-3));
    assert_eq!(divide_rounded(5, -2), Some(-2));
    assert_eq!(divide_rounded(-1, 3), Some(0));
}
