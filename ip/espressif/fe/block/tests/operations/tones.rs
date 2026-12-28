//! The tones' operations, each against the generated accessors with literal values on a second
//! journal, over memory of no bits and of every bit set.

use oer_ip_espressif_fe_block::{
    registers::{self as fe, Baseband, tone_path_0_control::ToneEnableOrArm as ToneArm},
    tones::{Attenuation, Selector, TxIqMismatchPolarity},
};
use oer_portable_values_bounded::bits::U32;

use super::on_journal::{Devices, Placed, on_journal, quiet, same};

/// The selector `code`, of ten bits.
fn selector(code: u32) -> Selector {
    Selector::new(U32::new(code).expect("ten bits"))
}

fn quarters(attenuation: i8) -> Attenuation {
    Attenuation::from_quarters(attenuation)
}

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

/// The tone's common head: the stop control cleared, the gain
/// compensation cleared, both selectors' low bits, then both paths for
/// selector 0x155 and step 3 (0x55 high, 1 low, the step negated 0xfd).
fn tone_head(bb: &mut Baseband<Placed<'_, Devices>>, tone: ToneArm) {
    bb.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x0>());
    });
    bb.store_tx_gain_compensation(fe::tx_gain_compensation::Whole {
        bits_0_7_opaque: 0,
        bits_8_15_opaque: 0,
        bits_16_23_opaque: 0,
        bits_24_31_opaque: 0,
    });
    bb.write_tx_gain_compensation_aux(|w| {
        w.set_value(0);
    });
    bb.modify_tone_selector_control(|w| {
        w.set_path_0_selector_low(U32::constant::<1>());
    });
    bb.modify_tone_selector_control(|w| {
        w.set_path_1_selector_low(U32::constant::<0>());
    });
    bb.modify_tone_path_0_control(|w| {
        w.set_selector_high(0x55)
            .set_selector_top(U32::constant::<0>())
            .set_negated_step_or_attenuation(0xfd)
            .set_tone_enable_or_arm(tone)
            .set_bits_19_21_opaque(U32::constant::<0>())
            .set_bits_22_23_opaque(U32::constant::<0>())
            .set_txiq_polarity_image(U32::constant::<0>());
    });
    bb.modify_tone_path_1_control(|w| {
        w.set_selector_high(fe::tone_path_1_control::SelectorHigh::Cleared)
            .set_selector_top(fe::tone_path_1_control::SelectorTop::Cleared)
            .set_negated_step_or_attenuation(
                fe::tone_path_1_control::NegatedStepOrAttenuation::Cleared,
            )
            .clear_tone_enable_or_arm()
            .set_bits_19_27_opaque(fe::tone_path_1_control::Bits19_27Opaque::Cleared);
    });
}

#[test]
fn the_calibration_tone_starts_armed() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW.
    same_on_baseband(
        |bb| bb.start_calibration_tone(selector(0x155), quarters(3)),
        |bb| tone_head(bb, ToneArm::Armed),
    );
}

#[test]
fn the_calibration_tone_stops_disarmed_and_restores_the_gain_compensation() {
    // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, BLOB_LIBPHY_CALIBRATION_20260907
    // (`phy_txgain_comp_pacfg_new(1)`: 0, 0xfb, 3, 0 a byte).
    same_on_baseband(
        |bb| bb.stop_calibration_tone(selector(0x155), quarters(3)),
        |bb| {
            tone_head(bb, ToneArm::Disarmed);
            bb.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0x3>());
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_0_7_opaque(0x0);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_8_15_opaque(0xfb);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_16_23_opaque(0x3);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_24_31_opaque(0x0);
            });
        },
    );
}

#[test]
fn the_power_control_tone_s_stop_writes_its_paths_then_after_its_wait_its_controls() {
    // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, `phy_start_tx_tone_step(0,
    // 600, 0x78, 0, 0, 0)`: the prefix skipped; `0x428` path 0's low
    // selector 600 & 3 = 0, then path 1's 0; `0x41c` selector 600 >> 2 =
    // 0x96, step 0x78 negated 0x88, bit 18 clear, bits 19..27 zero;
    // `0x420` all zero; the 5 µs wait; `0x40c |= 3`;
    // `phy_txgain_comp_pacfg_new(1)`; `phy_dac_scale_set(1)`.
    same_on_baseband(
        |bb| bb.disarm_power_control_tone(selector(600), quarters(0x78)),
        |bb| {
            bb.modify_tone_selector_control(|w| {
                w.set_path_0_selector_low(U32::constant::<0>());
            });
            bb.modify_tone_selector_control(|w| {
                w.set_path_1_selector_low(U32::constant::<0>());
            });
            bb.modify_tone_path_0_control(|w| {
                w.set_selector_high(0x96)
                    .set_selector_top(U32::constant::<0>())
                    .set_negated_step_or_attenuation(0x88)
                    .set_tone_enable_or_arm(ToneArm::Disarmed)
                    .set_bits_19_21_opaque(U32::constant::<0>())
                    .set_bits_22_23_opaque(U32::constant::<0>())
                    .set_txiq_polarity_image(U32::constant::<0>());
            });
            bb.modify_tone_path_1_control(|w| {
                w.set_selector_high(fe::tone_path_1_control::SelectorHigh::Cleared)
                    .set_selector_top(fe::tone_path_1_control::SelectorTop::Cleared)
                    .set_negated_step_or_attenuation(
                        fe::tone_path_1_control::NegatedStepOrAttenuation::Cleared,
                    )
                    .clear_tone_enable_or_arm()
                    .set_bits_19_27_opaque(fe::tone_path_1_control::Bits19_27Opaque::Cleared);
            });
        },
    );
    same_on_baseband(
        |bb| {
            bb.release_power_control_tone();
        },
        |bb| {
            bb.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0x3>());
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_0_7_opaque(0x0);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_8_15_opaque(0xfb);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_16_23_opaque(0x3);
            });
            bb.modify_tx_gain_compensation(|w| {
                w.set_bits_24_31_opaque(0x0);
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
fn the_mismatch_power_s_first_edge_takes_mode_5_and_its_polarity() {
    // SOURCE(esp32s31): ROM_REV0_PHY_TXIQ_GET_MIS_PWR: selector 0x2a6 (0xa9 high,
    // 2 low), attenuation 7 negated 0xf9, polarity 4 inverted, 0 normal.
    for (polarity, image) in [
        (TxIqMismatchPolarity::Inverted, U32::constant::<4>()),
        (TxIqMismatchPolarity::Normal, U32::constant::<0>()),
    ] {
        same_on_baseband(
            |bb| bb.configure_txiq_mismatch_power_first(polarity, quarters(7), selector(0x2a6)),
            |bb| {
                bb.modify_tone_path_0_control(|w| {
                    w.set_selector_high(0xa9)
                        .set_selector_top(U32::constant::<0>())
                        .set_negated_step_or_attenuation(0xf9)
                        .set_tone_enable_or_arm(ToneArm::Armed)
                        .set_bits_19_21_opaque(U32::constant::<5>())
                        .set_bits_22_23_opaque(U32::constant::<0>())
                        .set_txiq_polarity_image(image);
                });
                bb.modify_tone_selector_control(|w| {
                    w.set_path_0_selector_low(U32::constant::<2>());
                });
            },
        );
    }
}

#[test]
fn the_mismatch_power_s_second_edge_takes_8_inverted_and_1_normal() {
    // SOURCE(esp32s31): ROM_REV0_PHY_TXIQ_GET_MIS_PWR.
    for (polarity, image) in [
        (TxIqMismatchPolarity::Inverted, U32::constant::<8>()),
        (TxIqMismatchPolarity::Normal, U32::constant::<1>()),
    ] {
        same_on_baseband(
            |bb| bb.configure_txiq_mismatch_power_second(polarity),
            |bb| {
                bb.modify_tone_path_0_control(|w| {
                    w.set_txiq_polarity_image(image);
                });
            },
        );
    }
}

#[test]
fn the_power_control_tone_clears_its_stop_and_scales_then_arms_its_first_path_at_the_step() {
    // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE: the stop field cleared, the
    // two DAC scale bytes 0, the TX gain compensation 0, the two paths'
    // selectors' low bits, then the first path armed at the step negated
    // with the selector's upper byte, the second path cleared. Selector
    // 0x103 at step 40: low bits 3, upper byte 0x40, negated step 0xd8.
    use oer_ip_espressif_fe_block::registers::tone_path_1_control as path_1;
    same(
        quiet,
        u32::MAX,
        |hardware| {
            hardware
                .baseband
                .configure_power_control_tone(selector(0x103), quarters(40))
        },
        |hardware| {
            let fe = &mut hardware.baseband;
            fe.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0>());
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_16_23_opaque(0);
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_8_15_opaque(0);
            });
            fe.store_tx_gain_compensation(
                oer_ip_espressif_fe_block::registers::tx_gain_compensation::Whole {
                    bits_0_7_opaque: 0,
                    bits_8_15_opaque: 0,
                    bits_16_23_opaque: 0,
                    bits_24_31_opaque: 0,
                },
            );
            fe.write_tx_gain_compensation_aux(|w| {
                w.set_value(0);
            });
            fe.modify_tone_selector_control(|w| {
                w.set_path_0_selector_low(U32::constant::<3>());
            });
            fe.modify_tone_selector_control(|w| {
                w.set_path_1_selector_low(U32::constant::<0>());
            });
            fe.modify_tone_path_0_control(|w| {
                w.set_selector_high(0x40)
                    .set_selector_top(U32::constant::<0>())
                    .set_negated_step_or_attenuation(0xd8)
                    .set_tone_enable_or_arm(ToneArm::Armed)
                    .set_bits_19_21_opaque(U32::constant::<0>())
                    .set_bits_22_23_opaque(U32::constant::<0>())
                    .set_txiq_polarity_image(U32::constant::<0>());
            });
            fe.modify_tone_path_1_control(|w| {
                w.set_selector_high(path_1::SelectorHigh::Cleared)
                    .set_selector_top(path_1::SelectorTop::Cleared)
                    .set_negated_step_or_attenuation(path_1::NegatedStepOrAttenuation::Cleared)
                    .clear_tone_enable_or_arm()
                    .set_bits_19_27_opaque(path_1::Bits19_27Opaque::Cleared);
            });
        },
    );
}

#[test]
fn the_power_detector_s_tone_stop_disarms_both_paths_and_restores_the_scales() {
    // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE (`phy_stop_tx_tone(1)`): both
    // paths off, the stop field 3, then the two DAC scale bytes 0xff.
    same(
        quiet,
        0,
        |hardware| hardware.baseband.stop_power_detector_tone(),
        |hardware| {
            let fe = &mut hardware.baseband;
            fe.modify_tone_path_0_control(|w| {
                w.set_tone_enable_or_arm(ToneArm::Disarmed);
            });
            fe.modify_tone_path_1_control(|w| {
                w.clear_tone_enable_or_arm();
            });
            fe.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<3>());
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_16_23_opaque(0xff);
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_8_15_opaque(0xff);
            });
        },
    );
}

#[test]
fn the_tone_s_arm_is_one_read_modify_write_of_its_bit() {
    for tone in [ToneArm::Armed, ToneArm::Disarmed] {
        same(
            quiet,
            0,
            |hardware| hardware.baseband.set_power_detector_tone(tone),
            |hardware| {
                hardware.baseband.modify_tone_path_0_control(|w| {
                    w.set_tone_enable_or_arm(tone);
                });
            },
        );
    }
}

#[test]
fn a_control_word_read_and_written_back_is_the_word() {
    for fill in [0, u32::MAX, 0x9a5c_3e71] {
        let mut log = oer_portable_machine_model::JournalLog::new(quiet());
        on_journal(&mut log, fill, |hardware| {
            let read = hardware.baseband.read_tone_control();
            hardware.baseband.write_back_tone_control(read);
            assert_eq!(hardware.baseband.read_tone_control(), read);
        });
        let written: Vec<u32> = log
            .accesses()
            .iter()
            .filter(|access| access.direction == oer_portable_machine_model::Direction::Write)
            .map(|access| access.value)
            .collect();
        assert_eq!(written, [fill]);
    }
}
