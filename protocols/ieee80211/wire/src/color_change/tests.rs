extern crate std;

use oer_portable_time_values::Duration;

use super::*;
use crate::tsf::TimeUnits;

/// The element as an Action frame has it.
const ANNOUNCED: [u8; 5] = [255, 3, 42, 3, 0xc0 | 41];

fn action(category: u8, action: u8, elements: &[u8]) -> Option<ColorChange> {
    let mut body = std::vec![category, action];
    body.extend_from_slice(elements);
    ColorChange::of_action(&body)
}

/// Its reserved bits say nothing, and three beacons are left of 100 time units each.
#[test]
fn an_action_names_the_color_and_the_beacons_until_it() {
    let change = action(31, 0, &ANNOUNCED).unwrap();
    assert_eq!(change.color().get(), 41);
    let interval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
    assert_eq!(change.ends_in(interval), Duration::from_micros(307_200));
    assert_eq!(
        ColorChange::of(&[42, 0, 41]).unwrap().ends_in(interval),
        Duration::from_micros(0)
    );
}

#[test]
fn another_action_and_an_element_that_is_not_whole_announce_nothing() {
    assert_eq!(action(31, 1, &ANNOUNCED), None);
    assert_eq!(action(30, 0, &ANNOUNCED), None);
    assert_eq!(action(31, 0, &[]), None);
    assert_eq!(action(31, 0, &[255, 2, 42, 3]), None);
    assert_eq!(action(31, 0, &[255, 3, 36, 3, 41]), None);
    assert_eq!(ColorChange::of_action(&[31]), None);
    // Another element before it, and a longer one of a later standard.
    let mut elements = std::vec![0, 1, 7];
    elements.extend_from_slice(&[255, 4, 42, 1, 6, 9]);
    assert_eq!(
        action(31, 0, &elements).map(|change| change.color().get()),
        Some(6)
    );
}
