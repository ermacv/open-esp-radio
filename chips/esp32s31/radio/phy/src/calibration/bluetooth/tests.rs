use super::*;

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
