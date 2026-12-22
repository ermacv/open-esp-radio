use super::*;

const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Keep,
    common: Branch::Run,
    transmit: Branch::Keep,
};

#[test]
fn a_decision_carries_the_measurement_it_was_made_on() {
    let measured = Measured::new(Temperature::from_sensor_units(-12));
    let decided = measured.decide(ALL);
    assert_eq!(decided.temperature(), Temperature::from_sensor_units(-12));
    assert_eq!(decided.decision(), ALL);
}

#[test]
fn a_shift_is_the_distance_either_way() {
    let warm = Temperature::from_sensor_units(40);
    let cool = Temperature::from_sensor_units(-30);
    assert_eq!(
        warm.shift_from(cool),
        TemperatureShift::from_sensor_units(70)
    );
    assert_eq!(
        cool.shift_from(warm),
        TemperatureShift::from_sensor_units(70)
    );
    assert_eq!(
        warm.shift_from(warm),
        TemperatureShift::from_sensor_units(0)
    );
    let extreme = Temperature::from_sensor_units(i16::MIN);
    let other = Temperature::from_sensor_units(i16::MAX);
    assert_eq!(
        extreme.shift_from(other),
        TemperatureShift::from_sensor_units(u16::MAX)
    );
}

#[test]
fn the_measurement_and_the_decided_pass_are_at_most_two_words() {
    assert!(core::mem::size_of::<Measured>() <= 8);
    assert!(core::mem::size_of::<Decided>() <= 8);
}
