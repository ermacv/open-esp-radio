//! The operations of the receiver's DC correction on the journal of register accesses.

use crate::on_journal;
use oer_portable_machine_model::OneBlock;
use oer_portable_values_bounded::bits::U32;

/// SOURCE(esp32s31): BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL: the field cleared
/// before a measurement; HW_S31_RX_DCO_CONTROL_ZERO_20261203: the value it is left at.
#[test]
fn a_calibration_clears_the_field_and_leaves_it_clear_and_an_observation_writes_nothing() {
    for fill in [0, u32::MAX] {
        on_journal::same(
            || OneBlock(&oer_ip_espressif_testing_words::FE),
            fill,
            |hardware| {
                let correction = &mut hardware.receive_dc_offset;
                correction.clear_control();
                correction.leave_control();
                assert_eq!(correction.observe_control(), U32::constant::<0>());
            },
            |hardware| {
                let correction = &mut hardware.receive_dc_offset;
                for _ in 0..2 {
                    correction.modify_control(|w| {
                        w.set_bits_22_23_opaque(U32::constant::<0>());
                    });
                }
                let _control = correction.read_control();
            },
        );
    }
}
