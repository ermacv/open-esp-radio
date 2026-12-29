use super::*;

/// The step's initial gains: no TX power curve and the vendor's base.
fn initial_gains() -> [Gain; BLUETOOTH_TX_GAINS] {
    calculate_bluetooth_tx_gain(BluetoothTxGainRequest {
        curve: crate::tx::power::PhyTxPowerOutcome::UNMEASURED.power_curve,
        adjustment: GainAdjustment::new(0),
        base: GainBase::ZERO,
    })
}

#[test]
fn bluetooth_gain_image_matches_the_linked_vendor_cold_state() {
    let gains = initial_gains();
    assert_eq!(
        gains.map(|gain| gain.radio.get()),
        [1, 1, 1, 2, 3, 5, 11, 13, 14, 22, 22, 31, 63, 63, 63, 63]
    );
    assert_eq!(
        gains.map(|gain| gain.baseband.word().get()),
        [
            0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x100, 0x100, 0x100, 0x100, 0x100,
            0x100, 0x100, 0x100,
        ]
    );
    assert_eq!(
        gains.map(|gain| gain.digital),
        [5, 5, 5, 2, 4, 2, 3, 1, 0, 0, 12, 10, 1, 13, 24, 24]
    );
}

/// The target is the base less the attenuation, a signed byte
/// (`phy_bt_get_tx_tab_new`'s subtraction), less the correction.
#[test]
fn the_target_is_the_base_less_the_adjustment() {
    for (base, adjustment, target) in [(0x10, 0, 16), (-0x10, 0, -16), (-0x80, 2, -130)] {
        let generator = begin_bluetooth_tx_gain(BluetoothTxGainRequest {
            curve: crate::tx::power::PhyTxPowerOutcome::UNMEASURED.power_curve,
            adjustment: GainAdjustment::new(adjustment),
            base: GainBase::new(base),
        });
        assert_eq!(generator.target, GainReference::new(target), "{base}");
    }
}

/// The walk over the gain table needs it to fall entry by entry.
#[test]
fn the_gain_table_falls_entry_by_entry() {
    assert!(
        BLUETOOTH_TX_GAIN_TABLE_HIGH
            .windows(2)
            .all(|pair| pair[0] > pair[1])
    );
}
