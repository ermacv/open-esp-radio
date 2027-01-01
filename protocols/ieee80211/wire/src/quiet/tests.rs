use super::*;

const INTERVAL: BeaconInterval = match BeaconInterval::new(TimeUnits::new(100)) {
    Some(interval) => interval,
    None => panic!("it is no zero"),
};
const TU: u64 = 1_024;

/// A count of 1 is the next beacon's time, whatever of its own interval the beacon that says so went late.
#[test]
fn an_interval_begins_behind_the_named_beacons_time() {
    let quiet = Quiet::of(&[1, 0, 30, 0, 20, 0]).unwrap();
    for late in [0, 1, 99 * TU] {
        let beacon = TsfInstant::from_micros(700 * TU + late);
        let begins = quiet.begins(beacon, INTERVAL).unwrap();
        assert_eq!(begins.as_micros(), 820 * TU);
    }
    assert_eq!(quiet.lasts().as_micros(), 30 * TU);
    assert_eq!(quiet.every(INTERVAL), None);
    let quiet = Quiet::of(&[255, 3, 0x2c, 1, 0, 0, 9]).unwrap();
    let begins = quiet.begins(TsfInstant::EPOCH, INTERVAL).unwrap();
    assert_eq!(begins.as_micros(), 25_500 * TU);
    assert_eq!(quiet.lasts().as_micros(), 300 * TU);
    assert_eq!(quiet.every(INTERVAL).unwrap().as_micros(), 300 * TU);
}

/// Values that the standard reserves, and what is not whole, name no interval.
#[test]
fn a_count_of_zero_no_length_and_a_part_say_nothing() {
    assert_eq!(Quiet::of(&[0, 1, 30, 0, 20, 0]), None);
    assert_eq!(Quiet::of(&[1, 1, 0, 0, 20, 0]), None);
    assert_eq!(Quiet::of(&[1, 1, 30, 0, 20]), None);
    let quiet = Quiet::of(&[1, 1, 30, 0, 100, 0]).unwrap();
    assert_eq!(quiet.begins(TsfInstant::EPOCH, INTERVAL), None);
    let last = Quiet::of(&[1, 1, 30, 0, 99, 0]).unwrap();
    assert!(last.begins(TsfInstant::EPOCH, INTERVAL).is_some());
    assert_eq!(
        last.begins(TsfInstant::from_micros(u64::MAX), INTERVAL),
        None
    );
}
