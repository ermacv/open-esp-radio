use super::{TonePath0, TxIqToneControlFields, configure_tone_path_0, reset_frontend_txrx};
use crate::radio::phy::registers::BasebandRegisters;
use oer_ip_espressif_fe_block::registers::FrontEndData;
use oer_portable_values_bounded::bits::U32;
use std::{vec, vec::Vec};

fn changed(before: &[u32], after: &[u32]) -> Vec<u32> {
    before
        .iter()
        .zip(after)
        .map(|(before, after)| before ^ after)
        .filter(|bits| *bits != 0)
        .collect()
}

#[test]
fn a_restored_tone_control_capture_reproduces_the_word() {
    for fill in [0, u32::MAX, 0x9a5c_3e71] {
        let before = vec![fill; 31956 / 4];
        let mut after = before.clone();
        let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
        let captured = TxIqToneControlFields::capture(&block);
        captured.restore(&mut block);
        assert_eq!(TxIqToneControlFields::capture(&block), captured);
        assert!(changed(&before, &after).is_empty(), "{fill:#x}");
    }
}

#[test]
fn a_tone_path_edge_zeroes_both_reserved_lanes_and_keeps_the_high_nibble() {
    let before = vec![u32::MAX; 31956 / 4];
    let mut after = before.clone();
    let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
    configure_tone_path_0(
        &mut block,
        TonePath0 {
            selector_high: 0x12,
            negated_step: 0x34,
            tone: crate::types::PhyTone::Armed,
            mismatch_mode: U32::constant::<5>(),
            polarity: U32::constant::<4>(),
        },
    );
    let control = block.fe.read_tone_path_0_control();
    assert_eq!(control.selector_high(), 0x12);
    assert_eq!(control.negated_step_or_attenuation(), 0x34);
    assert_eq!(
        control.tone_enable_or_arm(),
        oer_ip_espressif_fe_block::registers::tone_path_0_control::ToneEnableOrArm::Armed
    );
    assert_eq!(control.bits_19_21_opaque().get(), 5);
    assert_eq!(control.txiq_polarity_image().get(), 4);
    assert_eq!(control.bits_8_9_opaque().get(), 0);
    assert_eq!(control.bits_22_23_opaque().get(), 0);
    assert_eq!(control.bits_28_31_opaque().get(), 0xf, "the RMW keeps it");
    assert_eq!(changed(&before, &after).len(), 1);
}

#[test]
fn the_frontend_reset_ends_with_both_reset_bits_raised_and_keeps_every_other_bit() {
    for initial in [0xffff_ffff_u32, 0x01ff_f000, 0x0600_0000, 0x9155_aa55, 0] {
        let mut memory: Vec<u32> =
            vec![initial; oer_soc_espressif_esp32s31_pac::instances::fe::SIZE / 4];
        let mut block = FrontEndData::host(&mut memory).expect("memory holds the block");
        reset_frontend_txrx(&mut block);
        let raised = block.read_word_0440_opaque();
        assert!(raised.tx_rx_reset_bit_25() && raised.tx_rx_reset_bit_26());
        drop(block);
        let differing: Vec<u32> = changed(
            &[initial; oer_soc_espressif_esp32s31_pac::instances::fe::SIZE / 4],
            &memory,
        );
        assert!(differing.len() <= 1, "one word at most");
        for bits in differing {
            assert_eq!(bits & initial, 0, "the edges only raise the reset bits");
            assert!(bits.count_ones() <= 2);
        }
    }
}

#[test]
fn rx_gain_dc_calibration_writes_its_named_state_and_keeps_the_word() {
    use crate::types::PhyRxGainDcCalibration as Calibration;
    for (fill, state, expected) in [
        (0, Calibration::Enabled, 0b11),
        (u32::MAX, Calibration::Disabled, 0b00),
        (0x9a5c_3e71, Calibration::Enabled, 0b11),
        (0x9a5c_3e71, Calibration::Disabled, 0b00),
    ] {
        let before = vec![fill; 31956 / 4];
        let mut after = before.clone();
        let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
        super::set_rx_gain_dc_calibration(&mut block, state);
        let control = block.fe.read_rx_gain_dc_control();
        // SOURCE: ROM `phy_set_rx_gain_cal_dc`: bits 6:5 are 0b11 before the
        // calibration graph and 0b00 in its cleanup.
        assert_eq!(control.bits_5_6_opaque().get(), expected, "{fill:#x}");
        assert_eq!(control.bits_5_6_opaque_variant(), Some(state));
        // Only those two bits of the one word may change.
        for bits in changed(&before, &after) {
            assert_eq!(bits & !(0b11 << 5), 0, "{fill:#x}: {bits:#x}");
        }
    }
}

/// The ADC rate's two registers on the journal of register accesses,
/// against the PAC's accessors with literal values on a second journal.
mod adc_rate {
    use oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::{
        Bit0Opaque, Bit1Opaque,
    };
    use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};

    use crate::phy_blocks_mut;
    use crate::radio::domain::PhyHardware;
    use crate::radio::phy::i2c::PhyAdcRate;
    use crate::radio::phy::registers::journal::JournalPlacement;
    use crate::radio::phy::registers::journal::RadioMemories;
    use crate::radio::phy::registers::journal::with_hardware;
    use crate::system::owner::SharedPhyAccess;
    use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
    use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

    type Devices = PhyDevices<AsWritten>;
    type Hardware<'h, 'a> = PhyHardware<
        'h,
        JournalPlacement<'a, Devices, Unmarked>,
        crate::radio::domain::WithCalibration,
    >;

    fn on_journal(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>)) {
        let memories = RadioMemories::new(log, 0);
        with_hardware(log, memories, run).expect("each memory holds its block's window");
    }

    #[test]
    fn the_owner_s_adc_rate_writes_bit_1_then_bit_0_of_its_word() {
        // SOURCE: ROM_REV0 `phy_adc_rate_set` (0x2f82_a6d2): two fresh-read
        // writes, bit 1 first, each one for the high rate, zero for the low.
        for (rate, high) in [(PhyAdcRate::High, true), (PhyAdcRate::Low, false)] {
            let difference = compare_runs(
                || {
                    PhyDevices::new(
                        PbusScript::Idle(HostIdle::AtFirstRead),
                        WifiBaseband::Enabled,
                        AsWritten,
                    )
                },
                |log| {
                    on_journal(log, |hardware| hardware.configure_adc_rate(rate));
                },
                |log| {
                    on_journal(log, |hardware| {
                        let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
                        fe.modify_adc_rate_and_front_end_control(|w| {
                            w.set_bit_1_opaque(if high {
                                Bit1Opaque::High
                            } else {
                                Bit1Opaque::Low
                            });
                        });
                        fe.modify_adc_rate_and_front_end_control(|w| {
                            w.set_bit_0_opaque(if high {
                                Bit0Opaque::High
                            } else {
                                Bit0Opaque::Low
                            });
                        });
                    });
                },
            );
            assert_eq!(difference, None, "{rate:?}");
        }
    }
}

/// The baseband's operations on the journal of register accesses, each
/// against the PAC's accessors with literal values on a second journal,
/// over memory of no bits and of every bit set.
mod operations {
    use oer_ip_espressif_fe_block::registers::{
        self as fe,
        adc_rate_and_front_end_control::{Bit0Opaque, Bit1Opaque},
    };
    use oer_portable_values_bounded::bits::U32;

    use super::super::{self as ops, TxIqMismatchPolarity};
    use crate::{
        phy_blocks_mut,
        radio::phy::{
            on_journal::{Placement, quiet, same_accesses},
            registers::{BasebandRegisters, ClockRegisters},
        },
        types::{PhyForcedDigitalGain, PhyTone, PhyTxPowerTracking},
    };

    /// `operation` and `expected` on the baseband's block make the same
    /// accesses over each fill.
    fn same_on_baseband(
        operation: impl for<'a> Fn(&mut BasebandRegisters<Placement<'a>>),
        expected: impl for<'a> Fn(&mut BasebandRegisters<Placement<'a>>),
    ) {
        for fill in [0, u32::MAX] {
            same_accesses(
                quiet,
                fill,
                |hardware| operation(&mut phy_blocks_mut(hardware).phy_baseband_config_oracle),
                |hardware| expected(&mut phy_blocks_mut(hardware).phy_baseband_config_oracle),
            );
        }
    }

    #[test]
    fn the_power_tracking_writes_its_fourteen_fields_in_the_blob_s_order() {
        // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG: the enable, then each
        // field by a fresh read, the adjacent bits of word 1 apart.
        same_on_baseband(
            |bb| ops::configure_tx_power_tracking(bb, PhyTxPowerTracking::Enabled),
            |bb| {
                let w = &mut bb.wifi_bb;
                w.modify_tx_power_track_control_0(|w| {
                    w.set_track_enable(PhyTxPowerTracking::Enabled);
                });
                w.modify_tx_power_track_control_0(|w| {
                    w.set_bits_1_4_opaque(U32::constant::<0x0>());
                });
                w.modify_tx_power_track_control_0(|w| {
                    w.set_bits_5_9_opaque(U32::constant::<0x1f>());
                });
                w.modify_tx_power_track_control_1(|w| {
                    w.clear_bit_0_opaque();
                });
                w.modify_tx_power_track_control_1(|w| {
                    w.clear_bit_1_opaque();
                });
                w.modify_tx_power_track_control_3(|w| {
                    w.set_bits_8_15_opaque(0x79);
                });
                w.modify_tx_power_track_control_3(|w| {
                    w.set_bits_0_7_opaque(0x83);
                });
                w.modify_tx_power_track_control_2(|w| {
                    w.set_bits_24_31_opaque(0x8d);
                });
                w.modify_tx_power_track_control_2(|w| {
                    w.set_bits_16_23_opaque(0x96);
                });
                w.modify_tx_power_track_control_2(|w| {
                    w.set_bits_8_15_opaque(0xa0);
                });
                w.modify_tx_power_track_control_2(|w| {
                    w.set_bits_0_7_opaque(0xb1);
                });
                w.modify_tx_power_track_control_1(|w| {
                    w.set_bits_23_30_opaque(0xbe);
                });
                w.modify_tx_power_track_control_1(|w| {
                    w.set_bits_15_22_opaque(0xd2);
                });
                w.modify_tx_power_track_control_1(|w| {
                    w.set_bits_7_14_opaque(0xe6);
                });
            },
        );
    }

    #[test]
    fn channel_14_s_field_is_one_on_channel_14_and_three_elsewhere() {
        // SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: bits 14:13 of
        // the word are 1 for channel 14 and 3 for any other channel.
        use crate::radio::phy::baseband::PhyChannel14Field;
        for (field, image) in [
            (PhyChannel14Field::Channel14, U32::constant::<0x1>()),
            (PhyChannel14Field::OtherChannel, U32::constant::<0x3>()),
        ] {
            same_on_baseband(
                |bb| ops::configure_channel_14_field(bb, field),
                |bb| {
                    bb.wifi_bb.modify_word_0400_opaque(|w| {
                        w.set_tx_11b_filter_select(image);
                    });
                },
            );
        }
    }

    #[test]
    fn the_baseband_initialization_writes_its_prefix_middle_and_tail() {
        // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init`):
        // the three local parts in their order.
        same_on_baseband(
            |bb| {
                ops::initialize_baseband_prefix(bb);
                ops::initialize_baseband_middle(bb);
                ops::initialize_baseband_tail(bb);
            },
            |bb| {
                let w = &mut bb.wifi_bb;
                w.modify_word_0400_opaque(|w| {
                    w.set_tx_11b_filter_select(U32::constant::<0x3>());
                });
                w.modify_word_0808_opaque(|w| {
                    w.set_bits_7_13_opaque(U32::constant::<0x60>());
                });
                w.modify_word_08dc_opaque(|w| {
                    w.set_bits_7_13_opaque(U32::constant::<0x2>());
                });
                w.modify_word_08e4_opaque(|w| {
                    w.clear_bit_22_opaque();
                });
                w.modify_baseband_tx_pa_timing(|w| {
                    w.set_bits_12_19_opaque(0x0);
                });
                w.modify_word_090c_opaque(|w| {
                    w.clear_bit_11_opaque();
                });
                w.modify_word_0ca8_opaque(|w| {
                    w.set_bit_20_opaque();
                });
                w.modify_word_0980_opaque(|w| {
                    w.clear_bit_25_opaque();
                });
                w.modify_word_0890_opaque(|w| {
                    w.clear_he_ru26_good_response_disable();
                });
                w.modify_word_0890_opaque(|w| {
                    w.set_he_ru26_good_response_enable();
                });
                w.modify_word_0a28_opaque(|w| {
                    w.clear_bit_22_opaque();
                });
                w.modify_word_0cd0_opaque(|w| {
                    w.set_bit_0_opaque()
                        .set_bit_1_opaque()
                        .set_bit_2_opaque()
                        .set_bit_3_opaque()
                        .set_bits_16_19_opaque(U32::constant::<0xf>());
                });
                w.modify_baseband_tx_pa_control(|w| {
                    w.set_bit_9_opaque();
                });
                w.modify_word_043c_opaque(|w| {
                    w.set_bits_6_7_opaque(U32::constant::<0x0>());
                });
                w.modify_word_043c_opaque(|w| {
                    w.clear_bit_8_opaque();
                });
                w.modify_word_0428_opaque(|w| {
                    w.set_bit_14_opaque();
                });
                w.modify_word_0428_opaque(|w| {
                    w.set_bits_8_13_opaque(U32::constant::<0x15>());
                });
                w.modify_word_0cd0_opaque(|w| {
                    w.set_bit_0_opaque()
                        .set_bit_1_opaque()
                        .set_bit_2_opaque()
                        .set_bit_3_opaque()
                        .set_bits_16_19_opaque(U32::constant::<0xf>());
                });
            },
        );
    }

    #[test]
    fn the_pa_on_configuration_writes_its_six_edges() {
        // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION.
        same_on_baseband(
            |bb| {
                ops::configure_tx_pa_on(bb);
            },
            |bb| {
                bb.wifi_bb.modify_baseband_tx_pa_control(|w| {
                    w.set_bits_11_20_opaque(U32::constant::<0x14>());
                });
                bb.fe.modify_tx_pa_control_0(|w| {
                    w.set_bits_8_15_opaque(0x78);
                });
                bb.wifi_bb.initialize_tx_pa_table();
                bb.wifi_bb.modify_baseband_tx_pa_timing(|w| {
                    w.set_bits_0_9_opaque(U32::constant::<0x1e>());
                });
                bb.fe.modify_tx_pa_control_1(|w| {
                    w.set_bits_16_31_opaque(0xa0e);
                });
                bb.fe.modify_tx_pa_control_1(|w| {
                    w.set_pa_on_bt_delay(0xc8);
                });
            },
        );
    }

    #[test]
    fn the_power_detector_initialization_writes_its_tables_and_reference_0xaaaa() {
        // SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`).
        same_on_baseband(
            |bb| {
                ops::initialize_power_detector_registers(bb);
            },
            |bb| {
                bb.fe.write_word_0810_opaque(|w| {
                    w.set_bits_0_31_opaque(0x0f0f_0fff);
                });
                bb.fe
                    .store_power_detector_table_1(fe::power_detector_table_1::Whole {
                        bits_0_7_opaque: 0x64,
                        bits_8_31_opaque: U32::constant::<0xff0f>(),
                    });
                bb.fe.modify_power_detector_control(|w| {
                    w.set_bits_4_11_opaque(0x50);
                });
                bb.fe.write_power_detector_reference(|w| {
                    w.set_reference_code(0xaaaa);
                });
                bb.fe.modify_power_detector_control(|w| {
                    w.set_bits_20_22_opaque(U32::constant::<0x2>());
                });
            },
        );
    }

    /// The tone's common head: the stop control cleared, the gain
    /// compensation cleared, both selectors' low bits, then both paths for
    /// selector 0x155 and step 3 (0x55 high, 1 low, the step negated 0xfd).
    fn tone_head(bb: &mut BasebandRegisters<Placement<'_>>, tone: PhyTone) {
        bb.fe.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x0>());
        });
        bb.fe
            .store_tx_gain_compensation(fe::tx_gain_compensation::Whole {
                bits_0_7_opaque: 0,
                bits_8_15_opaque: 0,
                bits_16_23_opaque: 0,
                bits_24_31_opaque: 0,
            });
        bb.fe.write_tx_gain_compensation_aux(|w| {
            w.set_value(0);
        });
        bb.fe.modify_tone_selector_control(|w| {
            w.set_path_0_selector_low(U32::constant::<1>());
        });
        bb.fe.modify_tone_selector_control(|w| {
            w.set_path_1_selector_low(U32::constant::<0>());
        });
        bb.fe.modify_tone_path_0_control(|w| {
            w.set_selector_high(0x55)
                .set_bits_8_9_opaque(U32::constant::<0>())
                .set_negated_step_or_attenuation(0xfd)
                .set_tone_enable_or_arm(tone)
                .set_bits_19_21_opaque(U32::constant::<0>())
                .set_bits_22_23_opaque(U32::constant::<0>())
                .set_txiq_polarity_image(U32::constant::<0>());
        });
        bb.fe.modify_tone_path_1_control(|w| {
            w.set_selector_high(fe::tone_path_1_control::SelectorHigh::Cleared)
                .set_bits_8_9_opaque(fe::tone_path_1_control::Bits8_9Opaque::Cleared)
                .set_negated_step_or_attenuation(
                    fe::tone_path_1_control::NegatedStepOrAttenuation::Cleared,
                )
                .clear_tone_enable_or_arm()
                .set_bits_19_27_opaque(fe::tone_path_1_control::Bits19_27Opaque::Cleared);
        });
    }

    #[test]
    fn the_calibration_tone_starts_armed() {
        // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW.
        same_on_baseband(
            |bb| ops::start_calibration_tone(bb, 0x155, 3),
            |bb| tone_head(bb, PhyTone::Armed),
        );
    }

    #[test]
    fn the_calibration_tone_stops_disarmed_and_restores_the_gain_compensation() {
        // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, BLOB_LIBPHY_CALIBRATION_20260907
        // (`phy_txgain_comp_pacfg_new(1)`: 0, 0xfb, 3, 0 a byte).
        same_on_baseband(
            |bb| ops::stop_calibration_tone(bb, 0x155, 3),
            |bb| {
                tone_head(bb, PhyTone::Disarmed);
                bb.fe.modify_front_end_and_tone_stop_control(|w| {
                    w.set_bits_0_1_opaque(U32::constant::<0x3>());
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_0_7_opaque(0x0);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_8_15_opaque(0xfb);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_16_23_opaque(0x3);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_24_31_opaque(0x0);
                });
            },
        );
    }

    #[test]
    fn the_power_control_tone_s_stop_writes_its_paths_then_after_its_wait_its_controls() {
        // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, `phy_start_tx_tone_step(0,
        // 600, 0x78, 0, 0, 0)`: the prefix skipped; `0x428` path 0's low
        // selector 600 & 3 = 0, then path 1's 0; `0x41c` selector 600 >> 2 =
        // 0x96, step 0x78 negated 0x88, bit 18 clear, bits 19..27 zero;
        // `0x420` all zero; the 5 µs wait; `0x40c |= 3`;
        // `phy_txgain_comp_pacfg_new(1)`; `phy_dac_scale_set(1)`.
        same_on_baseband(
            |bb| ops::disarm_power_control_tone(bb, 600, 0x78),
            |bb| {
                bb.fe.modify_tone_selector_control(|w| {
                    w.set_path_0_selector_low(U32::constant::<0>());
                });
                bb.fe.modify_tone_selector_control(|w| {
                    w.set_path_1_selector_low(U32::constant::<0>());
                });
                bb.fe.modify_tone_path_0_control(|w| {
                    w.set_selector_high(0x96)
                        .set_bits_8_9_opaque(U32::constant::<0>())
                        .set_negated_step_or_attenuation(0x88)
                        .set_tone_enable_or_arm(PhyTone::Disarmed)
                        .set_bits_19_21_opaque(U32::constant::<0>())
                        .set_bits_22_23_opaque(U32::constant::<0>())
                        .set_txiq_polarity_image(U32::constant::<0>());
                });
                bb.fe.modify_tone_path_1_control(|w| {
                    w.set_selector_high(fe::tone_path_1_control::SelectorHigh::Cleared)
                        .set_bits_8_9_opaque(fe::tone_path_1_control::Bits8_9Opaque::Cleared)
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
                ops::release_power_control_tone(bb);
            },
            |bb| {
                bb.fe.modify_front_end_and_tone_stop_control(|w| {
                    w.set_bits_0_1_opaque(U32::constant::<0x3>());
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_0_7_opaque(0x0);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_8_15_opaque(0xfb);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_16_23_opaque(0x3);
                });
                bb.fe.modify_tx_gain_compensation(|w| {
                    w.set_bits_24_31_opaque(0x0);
                });
                bb.fe.modify_dac_scale_control(|w| {
                    w.set_bits_16_23_opaque(0xff);
                });
                bb.fe.modify_dac_scale_control(|w| {
                    w.set_bits_8_15_opaque(0xff);
                });
            },
        );
    }

    #[test]
    fn the_mismatch_power_s_first_edge_takes_mode_5_and_its_polarity() {
        // SOURCE: ROM_REV0_PHY_TXIQ_GET_MIS_PWR: selector 0x2a6 (0xa9 high,
        // 2 low), attenuation 7 negated 0xf9, polarity 4 inverted, 0 normal.
        for (polarity, image) in [
            (TxIqMismatchPolarity::Inverted, U32::constant::<4>()),
            (TxIqMismatchPolarity::Normal, U32::constant::<0>()),
        ] {
            same_on_baseband(
                |bb| ops::configure_txiq_mismatch_power_first(bb, polarity, 7, 0x2a6),
                |bb| {
                    bb.fe.modify_tone_path_0_control(|w| {
                        w.set_selector_high(0xa9)
                            .set_bits_8_9_opaque(U32::constant::<0>())
                            .set_negated_step_or_attenuation(0xf9)
                            .set_tone_enable_or_arm(PhyTone::Armed)
                            .set_bits_19_21_opaque(U32::constant::<5>())
                            .set_bits_22_23_opaque(U32::constant::<0>())
                            .set_txiq_polarity_image(image);
                    });
                    bb.fe.modify_tone_selector_control(|w| {
                        w.set_path_0_selector_low(U32::constant::<2>());
                    });
                },
            );
        }
    }

    #[test]
    fn the_mismatch_power_s_second_edge_takes_8_inverted_and_1_normal() {
        // SOURCE: ROM_REV0_PHY_TXIQ_GET_MIS_PWR.
        for (polarity, image) in [
            (TxIqMismatchPolarity::Inverted, U32::constant::<8>()),
            (TxIqMismatchPolarity::Normal, U32::constant::<1>()),
        ] {
            same_on_baseband(
                |bb| ops::configure_txiq_mismatch_power_second(bb, polarity),
                |bb| {
                    bb.fe.modify_tone_path_0_control(|w| {
                        w.set_txiq_polarity_image(image);
                    });
                },
            );
        }
    }

    #[test]
    fn each_iq_coefficient_is_one_fresh_read_of_its_field() {
        // SOURCE: ROM_REV0_PHY_IQ_CORRECTION: TX saturates, RX keeps the
        // low bits, each its own read.
        same_on_baseband(
            |bb| {
                ops::set_tx_iq_gain_coefficient(bb, -40);
                ops::set_tx_iq_phase_coefficient(bb, 100);
                ops::set_tx_iq_gain_coefficient(bb, 0x15);
                ops::set_tx_iq_phase_coefficient(bb, -0x0a);
                ops::set_rx_iq_gain_coefficient(bb, -1);
                ops::set_rx_iq_phase_coefficient(bb, -100);
            },
            |bb| {
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_gain_coefficient_saturated(-40);
                });
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_phase_coefficient_saturated(100);
                });
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_gain_coefficient_saturated(0x15);
                });
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_phase_coefficient_saturated(-0x0a);
                });
                bb.fe.modify_iq_correction_control(|w| {
                    w.set_rx_iq_gain_coefficient_low_bits(-1);
                });
                bb.fe.modify_iq_correction_control(|w| {
                    w.set_rx_iq_phase_coefficient_low_bits(-100);
                });
            },
        );
    }

    #[test]
    fn the_tx_iq_correction_mode_is_entered_low_and_left_high() {
        // SOURCE: ROM_REV0_PHY_IQ_CORRECTION.
        same_on_baseband(
            |bb| {
                ops::begin_tx_iq_correction(bb);
                ops::end_tx_iq_correction(bb);
            },
            |bb| {
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_correction_mode_low();
                });
                bb.fe.modify_iq_correction_aux(|w| {
                    w.clear_tx_iq_correction_mode_high();
                });
                bb.fe.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_correction_mode_high();
                });
            },
        );
    }

    #[test]
    fn the_rx_iq_calibration_mode_sets_its_low_bit_and_clears_its_high_bit() {
        // SOURCE: libphy `phy_rfcal_rxiq`, two fresh reads.
        same_on_baseband(
            |bb| {
                ops::configure_rx_iq_calibration_mode(bb);
            },
            |bb| {
                bb.fe.modify_iq_correction_control(|w| {
                    w.set_rx_iq_correction_mode_low();
                });
                bb.fe.modify_iq_correction_control(|w| {
                    w.clear_rx_iq_correction_mode_high();
                });
            },
        );
    }

    #[test]
    fn the_front_end_suffix_writes_its_twelve_edges() {
        // SOURCE: ROM_REV0_PHY_FE_REG_INIT (`phy_fe_reg_init`), each edge
        // by a fresh read, the repeated sets kept.
        same_on_baseband(
            |bb| {
                ops::initialize_front_end_suffix(bb);
            },
            |bb| {
                let f = &mut bb.fe;
                f.modify_front_end_and_tone_stop_control(|w| {
                    w.set_bit_2_opaque();
                });
                f.modify_iq_correction_control(|w| {
                    w.set_rx_iq_correction_mode_low()
                        .set_rx_iq_correction_mode_high();
                });
                f.modify_iq_correction_aux(|w| {
                    w.set_tx_iq_correction_mode_low()
                        .set_tx_iq_correction_mode_high();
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
    fn the_forced_digital_gain_writes_the_enable_then_both_bytes() {
        // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG: the bytes as two's
        // complement, -2 as 0xfe.
        for fill in [0, u32::MAX] {
            same_accesses(
                quiet,
                fill,
                |hardware| {
                    ops::configure_forced_digital_gain(
                        &mut phy_blocks_mut(hardware).phy_clock_oracle,
                        PhyForcedDigitalGain::Enabled,
                        -2,
                        5,
                    );
                },
                |hardware| {
                    let clock: &mut ClockRegisters<Placement<'_>> =
                        &mut phy_blocks_mut(hardware).phy_clock_oracle;
                    clock.fe.modify_table_memory_index_source(|w| {
                        w.set_force_digital_gain_enable(PhyForcedDigitalGain::Enabled);
                    });
                    clock.fe.modify_table_memory_index_source(|w| {
                        w.set_forced_digital_gain_0(0xfe);
                    });
                    clock.fe.modify_table_memory_index_source(|w| {
                        w.set_forced_digital_gain_1(0x05);
                    });
                },
            );
        }
    }
}

/// The baseband model's view without the tone word's reads, over the
/// HAL's capture and write-back of the word.
mod tone_word_view {
    use crate::radio::phy::baseband::{read_txiq_tone_control, write_back_txiq_tone_control};
    use crate::radio::phy::registers::journal::{RadioMemories, with_hardware};
    use crate::system::owner::SharedPhyAccess;
    use oer_portable_machine_model::{AsWritten, Entry, JournalLog};
    use oer_soc_espressif_esp32s31_testing_models::phy::baseband::without_tone_word_reads;

    /// The view keeps every entry but the word's reads, each at its index;
    /// the word's write and another word's read stay.
    #[test]
    fn the_view_leaves_out_the_tone_word_s_reads_alone() {
        let mut log = JournalLog::<AsWritten, u8>::marked(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let log = &log;
        with_hardware(log, memories, |hardware| {
            let word = read_txiq_tone_control(hardware);
            log.mark(1);
            hardware.configure_power_control_tone(0x80, 0x30);
            write_back_txiq_tone_control(hardware, word);
            let _other = crate::radio::phy::baseband::observe_tx_dc_pwdet(hardware);
        })
        .expect("each memory holds its block's window");
        let entries = log.entries();
        let view = without_tone_word_reads(&entries);
        let left: std::vec::Vec<usize> = (0..entries.len())
            .filter(|at| !view.iter().any(|(kept, _)| kept.get() == *at))
            .collect();
        // The capture's read, the tone's read of the word before its
        // write, and the write back's own.
        assert_eq!(left, [0, 14, 18], "{entries:?}");
        assert!(view.iter().all(|(at, entry)| entries[at.get()] == *entry));
        assert!(view.iter().any(|(_, entry)| *entry == Entry::Mark(1)));
        assert_eq!(view.len() + left.len(), entries.len());
        // A read at the word's offset in another region is another
        // word's: it stays.
        let Entry::Access(read) = entries[0] else {
            panic!("the capture's read first: {entries:?}");
        };
        let elsewhere = [Entry::<u8>::Access(oer_portable_machine_model::Access {
            region: oer_soc_espressif_esp32s31_testing_models::regions::wifi_bb::REGION,
            ..read
        })];
        assert_eq!(
            without_tone_word_reads(&elsewhere),
            [(oer_portable_machine_model::EntryIndex::new(0), elsewhere[0])]
        );
    }
}
