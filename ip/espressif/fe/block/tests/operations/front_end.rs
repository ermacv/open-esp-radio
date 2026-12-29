//! The front end's own settings, each operation against the generated accessors with literal values on
//! a second journal, over memory of no bits and of every bit set.

use oer_ip_espressif_fe_block::registers::dictionaries::IqCoefficientSource;
use oer_ip_espressif_fe_block::{
    front_end::AdcRate,
    registers::{
        Baseband,
        adc_rate_and_front_end_control::{Bit0Opaque, Bit1Opaque},
        rx_gain_dc_control::Bits5_6Opaque as RxGainDcCalibration,
    },
};

use super::on_journal::{Devices, Placed, quiet, same, same_over_fills};

/// `operation` and `expected` on the front end's settings make the same accesses over memory of no
/// bits and of every bit set.
fn same_on_baseband(
    operation: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
    expected: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
) {
    for fill in [0, u32::MAX] {
        same(
            quiet,
            fill,
            |hardware| operation(&mut hardware.baseband),
            |hardware| expected(&mut hardware.baseband),
        );
    }
}

#[test]
fn the_front_end_suffix_writes_its_twelve_edges() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT (`phy_fe_reg_init`), each edge
    // by a fresh read, the repeated sets kept.
    same_on_baseband(
        |bb| {
            bb.initialize_front_end_suffix();
        },
        |bb| {
            let f = bb;
            f.modify_front_end_and_tone_stop_control(|w| {
                w.set_bit_2_opaque();
            });
            f.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_enable()
                    .set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            f.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_enable()
                    .set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            f.modify_front_end_clear_control(|w| {
                w.clear_bit_11_opaque();
            });
            f.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_1_opaque(Bit1Opaque::High);
            });
            f.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_0_opaque(Bit0Opaque::High);
            });
            f.modify_tx_pa_control_0(|w| {
                w.set_bits_0_7_opaque(0x4);
            });
            f.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_0_opaque(Bit0Opaque::High);
            });
            f.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_1_opaque(Bit1Opaque::High);
            });
            f.modify_iq_correction_control(|w| {
                w.set_bit_31_opaque();
            });
            f.modify_iq_correction_aux(|w| {
                w.set_bit_15_opaque();
            });
            f.modify_word_0c20_opaque(|w| {
                w.set_bits_0_7_opaque(0x57);
            });
        },
    );
}

#[test]
fn the_front_end_update_sets_two_bits_both_rate_bits_and_the_dac_scale() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, its tail `phy_dac_scale_set(1)`.
    same_on_baseband(
        |bb| {
            bb.update_front_end();
        },
        |bb| {
            bb.modify_word_0c08_opaque(|w| {
                w.set_bit_25_opaque();
            });
            bb.modify_word_0c08_opaque(|w| {
                w.set_bit_26_opaque();
            });
            bb.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_0_opaque(Bit0Opaque::High)
                    .set_bit_1_opaque(Bit1Opaque::High);
            });
            bb.modify_dac_scale_control(|w| {
                w.set_bits_16_23_opaque(0xff);
            });
            bb.modify_dac_scale_control(|w| {
                w.set_bits_8_15_opaque(0xff);
            });
        },
    );
}

#[test]
fn the_front_end_reset_lowers_both_bits_then_raises_both() {
    // SOURCE(esp32s31): ROM_REV0_PHY_BLOBRAY_GAPS (`phy_fe_txrx_reset`), each edge
    // by a fresh read.
    same_over_fills(
        quiet,
        |hardware| {
            hardware.data.reset_frontend_txrx();
        },
        |hardware| {
            let fedata = &mut hardware.data;
            fedata.modify_word_0440_opaque(|w| {
                w.clear_tx_rx_reset_bit_25().clear_tx_rx_reset_bit_26();
            });
            fedata.modify_word_0440_opaque(|w| {
                w.set_tx_rx_reset_bit_25().set_tx_rx_reset_bit_26();
            });
        },
    );
}

#[test]
fn the_prefix_sets_two_bits_and_clears_a_third() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT.
    same_on_baseband(
        |bb| {
            bb.initialize_front_end_prefix();
        },
        |bb| {
            bb.modify_word_0c08_opaque(|w| {
                w.set_bit_25_opaque();
            });
            bb.modify_word_0c08_opaque(|w| {
                w.set_bit_26_opaque();
            });
            bb.modify_front_end_clear_control(|w| {
                w.clear_bit_8_opaque();
            });
        },
    );
}

#[test]
fn the_converter_s_rate_writes_bit_1_then_bit_0_of_its_word() {
    // SOURCE(esp32s31): ROM_REV0 `phy_adc_rate_set` (0x2f82_a6d2): two fresh-read
    // writes, bit 1 first, each one for the high rate, zero for the low.
    for (rate, first, second) in [
        (AdcRate::High, Bit1Opaque::High, Bit0Opaque::High),
        (AdcRate::Low, Bit1Opaque::Low, Bit0Opaque::Low),
    ] {
        same_on_baseband(
            |bb| bb.configure_adc_rate(rate),
            |bb| {
                bb.modify_adc_rate_and_front_end_control(|w| {
                    w.set_bit_1_opaque(first);
                });
                bb.modify_adc_rate_and_front_end_control(|w| {
                    w.set_bit_0_opaque(second);
                });
            },
        );
    }
}

#[test]
fn the_calibration_of_the_receive_gain_s_dc_is_0b11_set_and_0b00_in_its_cleanup() {
    // SOURCE(esp32s31): ROM `phy_set_rx_gain_cal_dc`.
    for (state, code) in [
        (RxGainDcCalibration::Enabled, 0b11),
        (RxGainDcCalibration::Disabled, 0b00),
    ] {
        same_on_baseband(
            |bb| bb.set_rx_gain_dc_calibration(state),
            |bb| {
                bb.modify_rx_gain_dc_control(|w| {
                    w.set_bits_5_6_opaque(
                        oer_portable_values_bounded::bits::U32::new(code).expect("two bits"),
                    );
                });
            },
        );
    }
}

#[test]
fn the_power_amplifier_s_times_are_one_field_then_two() {
    // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION.
    same_on_baseband(
        |bb| {
            bb.configure_tx_pa_on();
            bb.configure_tx_pa_on_delays();
        },
        |bb| {
            bb.modify_tx_pa_control_0(|w| {
                w.set_bits_8_15_opaque(0x78);
            });
            bb.modify_tx_pa_control_1(|w| {
                w.set_bits_16_31_opaque(0xa0e);
            });
            bb.modify_tx_pa_control_1(|w| {
                w.set_pa_on_bt_delay(0xc8);
            });
        },
    );
}
