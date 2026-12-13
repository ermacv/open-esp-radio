use super::*;

#[test]
fn gain_index_conversion_preserves_only_the_two_rom_encodings() {
    assert_eq!(bluetooth_gain_index_to_baseband(0), 0);
    assert_eq!(bluetooth_gain_index_to_baseband(1), 0x80);
    assert_eq!(bluetooth_gain_index_to_baseband(2), 0x100);
    assert_eq!(bluetooth_gain_index_to_baseband(3), 0);
    assert_eq!(bluetooth_gain_index_to_baseband(u32::MAX), 0);
}

#[test]
fn baseband_conversion_rejects_noncanonical_values() {
    assert_eq!(bluetooth_baseband_to_gain_index(0), 0);
    assert_eq!(bluetooth_baseband_to_gain_index(0x80), 1);
    assert_eq!(bluetooth_baseband_to_gain_index(0x100), 2);
    assert_eq!(bluetooth_baseband_to_gain_index(0x180), 0);
    assert_eq!(bluetooth_baseband_to_gain_index(u32::MAX), 0);
}

/// The step's initial gain image: the parameters of a chain whose places
/// hold their initial data, no TX power curve and the vendor's base.
fn initial_image() -> PhyBluetoothTxGainImage {
    calculate_bluetooth_tx_gain(PhyBluetoothTxGainParameters {
        seed: [0; 6],
        config: crate::tx::chain::TxResults::UNMEASURED.iq().coefficient[0],
        calibration_curve: [0; 3],
        correction: 0,
        base: 0,
    })
}

#[test]
fn bluetooth_gain_image_matches_the_linked_vendor_cold_state() {
    let image = initial_image();
    assert_eq!(
        image.output_72,
        [1, 1, 1, 2, 3, 5, 11, 13, 14, 22, 22, 31, 63, 63, 63, 63]
    );
    assert_eq!(
        image.output_64.map(PhyBluetoothBasebandGain::word),
        [
            0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x100, 0x100, 0x100, 0x100, 0x100,
            0x100, 0x100, 0x100,
        ]
    );
    assert_eq!(
        image.output_32,
        [5, 5, 5, 2, 4, 2, 3, 1, 0, 0, 12, 10, 1, 13, 24, 24]
    );
}
