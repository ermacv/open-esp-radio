use super::*;

const PARAMETERS: PhyTxPowerTrackingParameters = PhyTxPowerTrackingParameters {
    current_temperature: Temperature::from_celsius(25),
    reference_temperature: Temperature::from_celsius(0),
    previous_tracking_temperature: Temperature::from_celsius(0),
    previous_tracking_gain_base: GainBase::new(-3),
    wifi_gain_base: GainBase::new(1),
};

#[test]
fn a_kept_gain_base_stays_and_a_recomputation_starts_from_the_bounded_temperature() {
    use crate::tracking::decision::Branch;
    let hot = PhyTxPowerTrackingParameters {
        current_temperature: Temperature::from_celsius(85),
        reference_temperature: Temperature::from_celsius(72),
        previous_tracking_temperature: Temperature::from_celsius(71),
        ..PARAMETERS
    };
    let kept = decide_tx_power_tracking(hot, Branch::Keep);
    assert_eq!(
        kept.bounded_temperature,
        BoundedTemperature(Temperature::from_celsius(80))
    );
    assert_eq!(kept.recomputed, Branch::Keep);
    assert_eq!(kept.gain_base, PARAMETERS.previous_tracking_gain_base);

    // Recomputed from 80, not 85: (80 - 72) / 8 = 1.
    let recomputed = decide_tx_power_tracking(hot, Branch::Run);
    assert_eq!(recomputed.recomputed, Branch::Run);
    assert_eq!(recomputed.gain_base, GainBase::new(1));
}

#[test]
fn an_equal_gain_base_requires_no_update() {
    // 25 above the reference recomputes the gain base 25 / 8 = 3: the
    // published one already.
    let same = PhyTxPowerTrackingParameters {
        wifi_gain_base: GainBase::new(3),
        ..PARAMETERS
    };
    let decision = decide_tx_power_tracking(same, crate::tracking::decision::Branch::Run);
    assert_eq!(decision.gain_base, GainBase::new(3));
    assert_eq!(decision.publish, crate::tracking::decision::Branch::Keep);

    // From the published 1, the same recomputation is an update.
    let decision = decide_tx_power_tracking(PARAMETERS, crate::tracking::decision::Branch::Run);
    assert_eq!(decision.gain_base, GainBase::new(3));
    assert_eq!(decision.publish, crate::tracking::decision::Branch::Run);
}

#[test]
fn the_gain_base_follows_every_distance_of_sixteen_bits() {
    for delta in i16::MIN..=i16::MAX {
        let reference = Temperature::from_celsius(0_i16.wrapping_sub(delta));
        assert_eq!(
            BoundedTemperature::of(Temperature::from_celsius(0))
                .gain_base(reference)
                .get(),
            // The vendor's byte store of the quotient.
            i8::from_le_bytes([if delta > 0 {
                (delta / 8).to_le_bytes()[0]
            } else {
                (i32::from(delta) / 3).to_le_bytes()[0]
            }]),
        );
    }
}
