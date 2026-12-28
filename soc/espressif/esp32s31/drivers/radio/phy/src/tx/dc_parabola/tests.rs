use core::convert::Infallible;
use std::vec::Vec;

use super::{FIT_LIMIT, SPACING, SarCode, Searched, TransmitDcCode, Vertex, search};

/// A parabola of `floor` and `width` (a reading of one more `width`
/// codes from its least), its least at `least`.
fn parabola(least: u16, floor: u16, width: u16) -> impl Fn(u16) -> u16 {
    move |code| {
        let distance = u32::from(code.abs_diff(least));
        let rise = distance * distance / u32::from(width);
        floor.saturating_add(u16::try_from(rise).unwrap_or(u16::MAX))
    }
}

/// The search over `curve`, every code it measured in order.
fn run(start: u16, curve: impl Fn(u16) -> u16) -> (Searched, Vec<u16>) {
    let mut asked = Vec::new();
    let searched = search(TransmitDcCode::of(start), |code| {
        asked.push(code.get());
        Ok::<_, Infallible>(SarCode::new(curve(code.get())))
    })
    .unwrap();
    (searched, asked)
}

#[test]
fn a_least_within_the_points_is_found_by_one_fit_of_three() {
    let start = 256;
    for least in start - SPACING.get()..=start + SPACING.get() {
        let (searched, asked) = run(start, |code| {
            // An exact parabola: 1 000 and the distance squared.
            let distance = u32::from(code.abs_diff(least));
            u16::try_from(1_000 + distance * distance).unwrap()
        });
        assert_eq!(
            searched,
            Searched {
                vertex: Vertex::Found {
                    code: TransmitDcCode::of(least)
                },
                fits: 1,
                measurements: 3,
            },
            "least {least}"
        );
        assert_eq!(asked, [start - SPACING.get(), start, start + SPACING.get()]);
    }
}

#[test]
fn a_vertex_half_way_between_codes_goes_away_from_the_centre() {
    // y₋ = 13, y₀ = 0, y₊ = 11: D = 24, the vertex 12·2 / 48 = 0.5 above.
    let readings = |low: u16, high: u16| {
        move |code: u16| match code {
            244 => low,
            256 => 0,
            268 => high,
            other => panic!("asked {other}"),
        }
    };
    assert_eq!(
        run(256, readings(13, 11)).0.vertex,
        Vertex::Found {
            code: TransmitDcCode::of(257)
        }
    );
    assert_eq!(
        run(256, readings(11, 13)).0.vertex,
        Vertex::Found {
            code: TransmitDcCode::of(255)
        }
    );
    // Just below a half: y₋ = 12, y₊ = 11, D = 23, 12 / 46 < 0.5.
    assert_eq!(
        run(256, readings(12, 11)).0.vertex,
        Vertex::Found {
            code: TransmitDcCode::of(256)
        }
    );
}

#[test]
fn a_start_as_far_as_the_vendor_s_scan_reaches_finds_its_least_within_the_fit_limit() {
    let start = 256;
    for least in [
        start - 59,
        start - 40,
        start - 25,
        start + 25,
        start + 40,
        start + 59,
    ] {
        let (searched, asked) = run(start, parabola(least, 1_646, 5));
        let Vertex::Found { code } = searched.vertex else {
            panic!("least {least}: {searched:?}");
        };
        assert!(
            code.get().abs_diff(least) <= 1,
            "least {least}: {searched:?}"
        );
        assert!(searched.measurements <= 18, "least {least}: {searched:?}");
        assert!(searched.fits <= FIT_LIMIT, "least {least}: {searched:?}");
        // Each move of one spacing measures the one code it adds.
        assert_eq!(
            usize::from(searched.measurements),
            2 + usize::from(searched.fits),
            "least {least}"
        );
        assert_eq!(asked.len(), usize::from(searched.measurements));
        let mut unique = asked.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            asked.len(),
            "a code measured twice: {asked:?}"
        );
    }
}

#[test]
fn three_equal_readings_miss_at_the_centre_after_one_fit() {
    let (searched, asked) = run(256, |_| 0);
    assert_eq!(
        searched,
        Searched {
            vertex: Vertex::Missed {
                code: TransmitDcCode::of(256)
            },
            fits: 1,
            measurements: 3,
        }
    );
    assert_eq!(asked.len(), 3);
}

#[test]
fn a_concave_triple_moves_towards_its_lower_side() {
    // A maximum at 250: from 256 the lower side lies above, so the next
    // fit centres at 268 and measures 280; the curve falls on, and the
    // search ends at its limit with the least it measured.
    let (searched, asked) = run(256, |code| {
        u16::try_from(20_000 - i32::from(code.abs_diff(250)).pow(2)).unwrap()
    });
    assert_eq!(asked[..4], [244, 256, 268, 280]);
    let highest = 256 + SPACING.get() * u16::from(FIT_LIMIT);
    assert_eq!(
        searched.vertex,
        Vertex::Missed {
            code: TransmitDcCode::of(highest)
        },
        "{searched:?}"
    );
}

#[test]
fn a_slope_without_end_spends_the_fit_limit_and_keeps_the_least_measured() {
    let (searched, asked) = run(256, |code| 3_000 - code);
    let highest = 256 + SPACING.get() * u16::from(FIT_LIMIT);
    assert_eq!(
        searched,
        Searched {
            vertex: Vertex::Missed {
                code: TransmitDcCode::of(highest)
            },
            // The limit, as a number: six fits, and a code each behind the first three.
            fits: 6,
            measurements: 8,
        }
    );
    assert_eq!(asked.last(), Some(&highest));
}

#[test]
fn the_points_stay_in_the_field_at_both_edges() {
    for (start, least, centre) in [
        (0, 0, SPACING.get()),
        (3, 0, SPACING.get()),
        (511, 511, 511 - SPACING.get()),
    ] {
        let (searched, asked) = run(start, parabola(least, 100, 1));
        assert!(asked.iter().all(|code| *code <= 511), "{asked:?}");
        assert_eq!(asked[1], centre);
        // The least lies at the edge, beyond the lowest centre's reach of
        // a vertex inside: the move is refused and the least measured kept.
        assert_eq!(searched.vertex.code().get(), least, "{searched:?}");
    }
    // A start one code inside the lowest centre moves by less than a
    // spacing to the edge: it measures what it does not hold, and still
    // measures no more than three a fit.
    let (searched, asked) = run(20, |code| code);
    assert_eq!(
        searched.vertex,
        Vertex::Missed {
            code: TransmitDcCode::of(0)
        },
        "{searched:?}"
    );
    assert_eq!(asked, [8, 20, 32, 0, 12, 24]);
}

#[test]
fn a_measurement_s_error_ends_the_search() {
    let mut asked = 0;
    let searched = search(TransmitDcCode::of(256), |code| {
        asked += 1;
        if code.get() == 256 {
            Err("conversion")
        } else {
            Ok(SarCode::new(0))
        }
    });
    assert_eq!(searched, Err("conversion"));
    assert_eq!(asked, 2);
}

/// The dense curves of the 653 record, one line a component's repeat: its
/// pass, row, component, repeat, the search's start, the least of the
/// parabola fitted to both repeats (in tenths of a code), and the readings
/// at the start − 12 to the start + 12.
///
/// SOURCE: HW_S31_TX_DC_DENSE_SCAN_20261212, the `tx_dense` points of its
/// `points.json`, each repeat one curve.
const CURVES: &str = include_str!("curves-653.txt");

#[test]
fn on_every_recorded_curve_the_search_finds_a_code_within_two_of_the_least() {
    let mut curves = 0;
    for line in CURVES.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<i64> = line
            .split(' ')
            .map(|field| field.parse().unwrap())
            .collect();
        let (start, least_tenths, readings) = (fields[4], fields[5], &fields[6..]);
        assert_eq!(readings.len(), 25, "{line}");
        let start = u16::try_from(start).unwrap();
        let searched = search(TransmitDcCode::of(start), |code| {
            let code = code.get();
            let at = i64::from(code) - i64::from(start) + 12;
            usize::try_from(at)
                .ok()
                .and_then(|at| readings.get(at))
                .map(|reading| SarCode::new(u16::try_from(*reading).unwrap()))
                .ok_or(code)
        });
        let searched = searched.unwrap_or_else(|code| panic!("{line}: asked {code}, not recorded"));
        let Vertex::Found { code } = searched.vertex else {
            panic!("{line}: {searched:?}");
        };
        let code = code.get();
        assert_eq!((searched.fits, searched.measurements), (1, 3), "{line}");
        let error = (i64::from(code) * 10 - least_tenths).abs();
        assert!(error <= 20, "{line}: {code} against {least_tenths} tenths");
        curves += 1;
    }
    assert_eq!(curves, 120);
}
