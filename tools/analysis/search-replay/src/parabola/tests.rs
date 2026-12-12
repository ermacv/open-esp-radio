use super::{NoVertex, Points, search, vertex};
use crate::synthetic::Bowl;
use crate::{Counted, Word};

#[test]
fn three_points_on_an_exact_parabola_give_its_vertex() {
    // y = (x - 0.25)^2 in spacings: at -1, 0, 1: 1.5625, 0.0625, 0.5625,
    // scaled by 1600.
    let readings = [(-1, 2500), (0, 100), (1, 900)];
    assert_eq!(vertex(&readings, Points::Three), Ok(25));
}

#[test]
fn five_points_on_an_exact_parabola_give_its_vertex() {
    // y = (x + 0.5)^2 * 400 at -2..=2.
    let readings = [(-2, 900), (-1, 100), (0, 100), (1, 900), (2, 2500)];
    assert_eq!(vertex(&readings, Points::Five), Ok(-50));
}

#[test]
fn points_curving_down_or_a_vertex_beyond_them_have_no_vertex() {
    assert_eq!(
        vertex(&[(-1, 100), (0, 200), (1, 100)], Points::Three),
        Err(NoVertex::NotConvex)
    );
    // Falling all the way: the vertex lies beyond the right point.
    assert_eq!(
        vertex(&[(-1, 300), (0, 200), (1, 110)], Points::Three),
        Err(NoVertex::Outside)
    );
}

#[test]
fn on_a_bowl_both_fits_land_on_its_least_word_with_few_measurements() {
    for least in [[256, 256], [250, 270], [230, 280]] {
        for points in [Points::Three, Points::Five] {
            let mut bowl = Bowl::exact(least, 4);
            let mut counted = Counted::new(&mut bowl);
            let found: Word = search(&mut counted, [256, 256], points);
            for (found, least) in found.into_iter().zip(least) {
                assert!(
                    found.abs_diff(least) <= 1,
                    "{points:?}: {found} for {least}"
                );
            }
            assert!(
                counted.measurements <= 2 * 2 * 4 * 5,
                "{}",
                counted.measurements
            );
        }
    }
}
