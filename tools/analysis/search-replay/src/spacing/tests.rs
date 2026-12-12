use super::{Fit, Measured, errors, far_start, fit_at};
use crate::Component;
use crate::parabola::Points;
use crate::replay::{Curve, Lookup};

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
    let mut lookup = Lookup::new(&curve.curves, 0, 1);
    let (fit, lowest) = fit_at(&mut lookup, &curve, 256, 8, Points::Three);
    assert_eq!(fit, Fit::Vertex(2580));
    assert_eq!(lowest, 256);
    let (errors, not_convex, outside, modelled) =
        errors(std::slice::from_ref(&curve), 8, Points::Five, 0, 3);
    assert_eq!(
        (errors, not_convex, outside, modelled),
        (vec![0, 0, 0], 0, 0, 0)
    );
}

#[test]
fn a_far_start_moves_to_its_least_reading_until_the_vertex_lies_inside() {
    let curve = measured();
    let mut lookup = Lookup::new(&curve.curves, 0, 1);
    // From 290 at spacing 8: 282..298, falling to the left: outside.
    assert_eq!(
        fit_at(&mut lookup, &curve, 290, 8, Points::Three).0,
        Fit::Outside
    );
    // 32 codes away at spacing 8: 290, 282, 274, 266 (inside): four fits.
    let (needed, failed, _) =
        far_start(std::slice::from_ref(&curve), 32, 8, Points::Three, 0, 1, 8);
    assert_eq!(
        (needed.into_iter().collect::<Vec<_>>(), failed),
        (vec![(4, 1)], 0)
    );
    // A bound of two fits is too few: the run is counted without a vertex.
    let (_, failed, _) = far_start(std::slice::from_ref(&curve), 32, 8, Points::Three, 0, 1, 2);
    assert_eq!(failed, 1);
}
