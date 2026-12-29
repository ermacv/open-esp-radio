use std::vec;

use super::*;

/// The vendor's table, written out: number, offset, ends.
const TABLE: [(Range, u8, i8, i16, i16); 5] = [
    (Range::To125, 5, -2, 50, 125),
    (Range::To100, 7, -1, 20, 100),
    (Range::To80, 15, 0, -10, 80),
    (Range::To50, 11, 1, -30, 50),
    (Range::To20, 10, 2, -40, 20),
];

#[test]
fn each_range_is_the_vendor_s_row_and_holds_its_ends() {
    for (index, (range, dac, offset, low, high)) in (0_u8..).zip(TABLE) {
        assert_eq!(
            (range.index(), range.dac(), range.offset()),
            (index, dac, offset)
        );
        assert_eq!(Range::of_dac(dac), Some(range));
        for inside in [low, low + 1, high - 1, high] {
            assert!(
                range.holds(Temperature::from_celsius(inside)),
                "{range:?} {inside}"
            );
        }
        for outside in [low - 1, high + 1] {
            assert!(
                !range.holds(Temperature::from_celsius(outside)),
                "{range:?} {outside}"
            );
        }
    }
}

#[test]
fn a_number_of_no_range_is_none() {
    for dac in 0..=u8::MAX {
        let known = TABLE.iter().any(|(_, known, ..)| *known == dac);
        assert_eq!(Range::of_dac(dac).is_some(), known, "{dac}");
    }
}

/// Each atom changes its own bits, and the rest of the word stays.
#[test]
fn an_atom_keeps_what_is_not_its_own() {
    let mut memory = vec![!registers::ctrl::POWER_UP_MASK; registers::SIZE / 4];
    let mut sensor = Sensor::new(Control::host(&mut memory).expect("the sensor's words"));
    assert_eq!(sensor.code(), Code::new(0xff));
    sensor.power(PowerUp::Enabled);
    assert!(sensor.words.read_ctrl().power_up() == PowerUp::Enabled);
    sensor.power(PowerUp::Disabled);
    assert!(sensor.words.read_ctrl().power_up() == PowerUp::Disabled);
    assert_eq!(sensor.code(), Code::new(0xff));
}

#[test]
fn a_shift_is_the_distance_either_way() {
    let shift =
        |from, to| Temperature::from_celsius(from).shift_from(Temperature::from_celsius(to));
    for (from, to, degrees) in [
        (40, -30, 70),
        (-30, 40, 70),
        (40, 40, 0),
        // Past what a signed word of sixteen bits holds.
        (i16::MIN, i16::MAX, u16::MAX),
    ] {
        assert_eq!(shift(from, to), TemperatureShift::from_degrees(degrees));
    }
}
