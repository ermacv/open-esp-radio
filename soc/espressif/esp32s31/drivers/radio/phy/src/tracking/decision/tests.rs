use super::*;

const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Keep,
    common: Common::Run(Busy::GoOn),
    transmit: Branch::Keep,
};

#[test]
fn a_decision_carries_the_measurement_it_was_made_on() {
    let measured = Measured::new(Temperature::from_celsius(-12));
    let decided = measured.decide(ALL);
    assert_eq!(decided.temperature(), Temperature::from_celsius(-12));
    assert_eq!(decided.decision(), ALL);
}

#[test]
fn the_measurement_and_the_decided_pass_are_at_most_two_words() {
    assert!(core::mem::size_of::<Measured>() <= 8);
    assert!(core::mem::size_of::<Decided>() <= 8);
}
