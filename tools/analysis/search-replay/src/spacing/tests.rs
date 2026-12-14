use super::{Far, Fit, Measured, Start, errors, far_start, fit_at};
use crate::parabola::Points;
use crate::replay::{Curve, Lookup};
use crate::{Component, Reading};

/// A curve read at every code from 200 to 320: 1000 + (code - 258)^2.
fn measured() -> Measured {
    let points: Vec<(u16, u16)> = (200..=320)
        .map(|code: u16| (code, code.abs_diff(258).pow(2).saturating_add(1000)))
        .collect();
    let curve = Curve::of(&points);
    Measured {
        component: Component::First,
        start: 256,
        least: curve.least_tenths().unwrap(),
        curves: [curve.clone(), curve],
    }
}

#[test]
fn one_fit_on_an_exact_parabola_finds_its_vertex() {
    let curve = measured();
    assert_eq!(curve.least, 2580);
    let mut lookup = Lookup::new(&curve.curves, Reading::new(0), 1);
    let (fit, lowest) = fit_at(&mut lookup, &curve, 256, 8, Points::Three);
    assert_eq!(fit, Fit::Vertex(2580));
    assert_eq!(lowest, 256);
    let (errors, not_convex, outside, modelled) = errors(
        std::slice::from_ref(&curve),
        8,
        Points::Five,
        Reading::new(0),
        3,
    );
    assert_eq!(
        (errors, not_convex, outside, modelled),
        (vec![0, 0, 0], 0, 0, 0)
    );
}

#[test]
fn a_far_start_moves_to_its_least_reading_until_the_vertex_lies_inside() {
    let curve = measured();
    let mut lookup = Lookup::new(&curve.curves, Reading::new(0), 1);
    // From 290 at spacing 8: 282..298, falling to the left: outside.
    assert_eq!(
        fit_at(&mut lookup, &curve, 290, 8, Points::Three).0,
        Fit::Outside
    );
    // 32 codes away at spacing 8: 290, 282, 274, 266 (inside): four fits.
    let Far {
        needed,
        failed,
        errors,
        ..
    } = far_start(
        std::slice::from_ref(&curve),
        Start::Away(32),
        8,
        Points::Three,
        Reading::new(0),
        1,
        8,
    );
    assert_eq!(
        (needed.into_iter().collect::<Vec<_>>(), failed),
        (vec![(4, 1)], 0)
    );
    // The vertex of an exact parabola is its least.
    assert_eq!(errors, [0]);
    // A bound of two fits is too few: the run is counted without a vertex.
    let far = far_start(
        std::slice::from_ref(&curve),
        Start::Away(32),
        8,
        Points::Three,
        Reading::new(0),
        1,
        2,
    );
    assert_eq!(far.failed, 1);
}

/// The scan the step scan makes over `bowl` from `start`, as a record
/// would hold it.
fn recorded(bowl: &mut crate::synthetic::Bowl, start: crate::Word) -> crate::record::Scan {
    struct Recording<'b> {
        bowl: &'b mut crate::synthetic::Bowl,
        points: [Vec<(u16, u16)>; 2],
    }
    impl crate::Measure for Recording<'_> {
        fn measure(&mut self, component: Component, word: crate::Word) -> u16 {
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
    crate::step::scan(&mut recording, start);
    crate::record::Scan {
        pass: 0,
        row: 0,
        points: recording.points,
    }
}

#[test]
fn a_registration_s_curves_are_its_scans_from_their_recorded_start_to_the_vendor_s_result() {
    use crate::synthetic::Bowl;
    let scan = recorded(
        &mut Bowl::noisy([250, 262], 4, Reading::new(0), 7),
        [256, 256],
    );
    let result = crate::replay::check(&scan).unwrap();
    let mut broken = scan.clone();
    broken.points[0].pop();
    let (curves, left) = super::registration(&[scan, broken]);
    assert_eq!(left, 1);
    assert_eq!(curves.len(), 2);
    for (measured, component) in curves.iter().zip(Component::BOTH) {
        assert_eq!(measured.component, component);
        assert_eq!(measured.start, 256);
        assert_eq!(measured.least, i64::from(component.of(result)) * 10);
    }
    // From the recorded start, six codes from the result at most: one fit
    // at spacing 12 finds the vertex, near the result.
    let far = far_start(
        &curves,
        Start::Recorded,
        12,
        Points::Three,
        Reading::new(0),
        1,
        8,
    );
    assert_eq!((far.needed.get(&1).copied(), far.failed), (Some(2), 0));
    assert!(far.errors.iter().all(|&error| error <= 10), "{far:?}");
    let report = super::registration_report(&curves, left, Reading::new(0), 1);
    assert!(
        report.contains("1 scans the step scan does not replay"),
        "{report}"
    );
    assert!(report.contains("codes (curves): 6 (2)"), "{report}");
    assert!(report.contains("\n12: 1 (2); 0; "), "{report}");
}
