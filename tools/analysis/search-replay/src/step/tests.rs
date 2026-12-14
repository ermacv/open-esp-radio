use super::{result, scan};
use crate::synthetic::Bowl;
use crate::{Code, Counted};

/// The radio's own cases of a component's result
/// (`dc_power_detector.rs`'s tests): the same samples, the same code.
#[test]
fn a_component_s_result_is_the_radio_s_on_its_own_cases() {
    // Up from 266: 200, 100, 150, 110; down from 246: 100, 120, 300.
    let mut samples = [200, 100, 150, 110, 100, 120, 300];
    assert_eq!(
        result(&mut samples, 3, Code::new(256), 10, 10),
        Code::new(256)
    );
    // Up from 266: 100, 100, 121, 121; down from 246: 100, 100, 100.
    let mut samples = [100, 100, 121, 121, 100, 100, 100];
    assert_eq!(
        result(&mut samples, 3, Code::new(256), 10, 10),
        Code::new(256)
    );
}

/// Near its start the scan lands on the least word; farther, its band
/// is not centred on it (the next test).
#[test]
fn on_a_bowl_near_its_start_the_scan_lands_on_its_least_word() {
    for least in [[256, 256], [254, 258], [258, 253]] {
        let mut bowl = Bowl::exact(least, 4);
        let found = scan(&mut bowl, [256, 256]);
        for (found, least) in found.into_iter().zip(least) {
            assert!(found.abs_diff(least) <= 1, "{found} for {least}");
        }
    }
}

/// Off its start the scan's band leans to the side it scanned from:
/// the reference's result is the band's middle, not the least word.
#[test]
fn off_its_start_the_scan_answers_its_band_s_middle_not_the_least_word() {
    let mut bowl = Bowl::exact([256, 270], 4);
    let [first, second] = scan(&mut bowl, [256, 256]);
    assert_eq!(first, 256);
    assert_ne!(second, 270);
    assert!(second.abs_diff(270) <= 8, "{second}");
}

#[test]
fn the_scan_measures_each_point_once_with_two_prechecks_at_most() {
    let mut bowl = Bowl::exact([256, 256], 4);
    let mut counted = Counted::new(&mut bowl);
    scan(&mut counted, [256, 256]);
    // Balanced prechecks: one pair; each direction ends at its seventh
    // point, 30 above the least only after the band: per component 2 + up
    // and down points.
    assert!((2 * (2 + 14)..=2 * (4 + 100)).contains(&counted.measurements));
}
