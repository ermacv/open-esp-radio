use crate::analog::i2c::analog_i2c;

use super::*;

#[test]
fn temperature_partition_matches_all_reviewed_boundaries() {
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(-20),
        PhyWifiI2cTrackingBand::Cold
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(-19),
        PhyWifiI2cTrackingBand::Nominal
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(54),
        PhyWifiI2cTrackingBand::Nominal
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(55),
        PhyWifiI2cTrackingBand::Elevated
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(94),
        PhyWifiI2cTrackingBand::Elevated
    );
    assert_eq!(
        PhyWifiI2cTrackingBand::for_temperature(95),
        PhyWifiI2cTrackingBand::Hot
    );
}

#[test]
fn unchanged_band_completes_without_touching_i2c() {
    let transition = PhyWifiI2cTrackingTransition::new(PhyWifiI2cTrackingParameters {
        current_temperature: 25,
        previous_band: PhyWifiI2cTrackingBand::Nominal,
    });
    assert_eq!(
        transition.action(),
        PhyWifiI2cTrackingAction::Complete(PhyWifiI2cTrackingOutcome {
            band: PhyWifiI2cTrackingBand::Nominal,
            changed: false,
        })
    );
}

#[test]
fn hot_transition_names_both_field_writes_before_commit() {
    let mut transition = PhyWifiI2cTrackingTransition::new(PhyWifiI2cTrackingParameters {
        current_temperature: 95,
        previous_band: PhyWifiI2cTrackingBand::Nominal,
    });
    let first = analog_i2c::txrf::wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0;
    let second = analog_i2c::txrf::wifi_tx_temperature_tracking_1::WIFI_TX_TEMPERATURE_TRACKING_1;
    for (field, value) in [(first, 6), (second, 15)] {
        let PhyWifiI2cTrackingAction::WriteField(write) = transition.action() else {
            panic!("a field write")
        };
        assert_eq!(
            (write.address().address(), write.value()),
            (field.address(), value)
        );
        transition
            .advance(PhyWifiI2cTrackingCompletion::FieldWritten)
            .unwrap();
    }
    assert_eq!(
        transition.action(),
        PhyWifiI2cTrackingAction::Complete(PhyWifiI2cTrackingOutcome {
            band: PhyWifiI2cTrackingBand::Hot,
            changed: true,
        })
    );
    assert_eq!(
        transition.advance(PhyWifiI2cTrackingCompletion::FieldWritten),
        Err(PhyWifiI2cTrackingTransitionError::AlreadyComplete)
    );
}
