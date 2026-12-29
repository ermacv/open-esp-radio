//! The gain control's operations, each against the generated accessors with literal values, over memory
//! of no bits and of every bit set.

use oer_ip_espressif_wifi_bb_block::{
    agc::GainIndex,
    registers::{self as wifi_bb, agc_shared_control::ForcedGainEnable},
};
use oer_portable_machine_model::{JournalLog, OneBlock};
use oer_portable_values_bounded::bits::U32;

use super::on_journal::{Clock, on_journal, same};

/// `index` as the fields hold it.
fn seven(index: usize) -> U32<7> {
    U32::from(GainIndex::new(index).expect("seven bits"))
}

#[test]
fn the_work_mode_s_pulse_forces_gain_index_0x32_then_enables_the_force() {
    // SOURCE(esp32s31): ROM_REV0_PHY_PBUS: after the work mode's 1 µs delay, the
    // forced gain index, then its enable, each by a fresh read.
    same(
        |bb| bb.agc.configure_pbus_work_mode_pulse(),
        |bb| {
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_index(0x32);
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
        },
    );
}

#[test]
fn the_work_mode_s_pulse_ends_with_the_force_disabled() {
    // SOURCE(esp32s31): ROM_REV0_PHY_PBUS: after the 2 µs delay, the force's enable
    // cleared by a fresh read; the index stays.
    same(
        |bb| bb.agc.clear_pbus_work_mode_pulse(),
        |bb| {
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Disabled);
            });
        },
    );
}

/// The update's twelve whole words by their numbers, in the ROM's order: each is stored without a
/// read, and two fields are read and written between them (SOURCE(esp32s31): ROM_REV0_PHY_AGC).
#[test]
fn the_baseband_update_stores_its_twelve_words_whole() {
    use oer_portable_machine_model::{Direction, JournalLog, OneBlock};
    let mut log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::WIFI_BB));
    on_journal(&mut log, 0, |bb| {
        bb.receiver_agc.clocked(&Clock).update(&mut bb.agc);
    });
    let accesses = log.accesses();
    let baseband = accesses.iter();
    let touched: Vec<_> = baseband
        .clone()
        .filter(|access| ![0x1004, 0x1078].contains(&access.offset.get()))
        .map(|access| (access.offset.get(), access.direction, access.value))
        .collect();
    let write = Direction::Write;
    assert_eq!(
        touched,
        [
            (0x1070, write, 0x0000_08c7),
            (0x08a4, write, 0x0001_721f),
            (0x1010, write, 0x0008_52a1),
            (0x1018, write, 0x0060_0030),
            (0x101c, write, 0x0100_00a0),
            (0x1020, write, 0x0000_0180),
            (0x1028, write, 0xc040_3020),
            (0x102c, write, 0x0100_0080),
            (0x0044, write, 0xfe3f_e1fe),
            (0x0048, write, 0xff7d_a4f3),
            (0x0104, write, 0x06ac_c7c8),
            (0x0124, write, 0xb220_8553),
        ]
    );
    // The two fields' words: a read and a write each.
    assert_eq!(baseband.count(), 12 + 4);
}

#[test]
fn the_baseband_update_writes_its_images_and_fields_in_the_rom_s_order() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_bb_agc_reg_update`).
    same(
        |bb| {
            bb.receiver_agc.clocked(&Clock).update(&mut bb.agc);
        },
        |bb| {
            bb.receiver_agc.write_word_1070_opaque(|w| {
                w.set_bits_0_31_opaque(0x0000_08c7);
            });
            bb.agc.write_word_08a4_opaque(|w| {
                w.set_bits_0_31_opaque(0x0001_721f);
            });
            bb.receiver_agc.modify_rx_11b_mode_control(|w| {
                w.clear_bit_26_opaque();
            });
            bb.receiver_agc.write_word_1010_opaque(|w| {
                w.set_bits_0_31_opaque(0x0008_52a1);
            });
            bb.receiver_agc.write_word_1018_opaque(|w| {
                w.set_bits_0_31_opaque(0x0060_0030);
            });
            bb.receiver_agc.write_word_101c_opaque(|w| {
                w.set_bits_0_31_opaque(0x0100_00a0);
            });
            bb.receiver_agc.write_word_1020_opaque(|w| {
                w.set_bits_0_31_opaque(0x0000_0180);
            });
            bb.receiver_agc.write_word_1028_opaque(|w| {
                w.set_bits_0_31_opaque(0xc040_3020);
            });
            bb.receiver_agc.write_word_102c_opaque(|w| {
                w.set_bits_0_31_opaque(0x0100_0080);
            });
            bb.receiver_agc.modify_agc_update_8078_control(|w| {
                w.set_bits_20_22_opaque(U32::constant::<0x7>());
            });
            bb.agc
                .store_rx_11b_path_control_0(wifi_bb::rx_11b_path_control_0::Whole {
                    rx_sense: 0xfe,
                    bits_8_13_opaque: U32::constant::<0x21>(),
                    bits_14_15_opaque: U32::constant::<0x3>(),
                    bits_16_21_opaque: U32::constant::<0x3f>(),
                    bits_22_31_opaque: U32::constant::<0x3f8>(),
                });
            bb.agc.write_word_0048_opaque(|w| {
                w.set_bits_0_31_opaque(0xff7d_a4f3);
            });
            bb.agc
                .store_rx_11b_window_control(wifi_bb::rx_11b_window_control::Whole {
                    bits_0_8_opaque: U32::constant::<0x1c8>(),
                    bits_9_31_opaque: U32::constant::<0x35663>(),
                });
            bb.agc
                .store_rx_11b_path_control_1(wifi_bb::rx_11b_path_control_1::Whole {
                    bits_0_3_opaque: U32::constant::<0x3>(),
                    bits_4_9_opaque: U32::constant::<0x15>(),
                    bits_10_15_opaque: U32::constant::<0x21>(),
                    rx_sense: 0x20,
                    bits_24_31_opaque: 0xb2,
                });
        },
    );
}

#[test]
fn the_enable_clears_the_antenna_bit_and_pulses_the_force() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_enable_agc`).
    same(
        |bb| {
            bb.agc.enable();
        },
        |bb| {
            bb.agc.modify_agc_antenna_control(|w| {
                w.clear_agc_disable();
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Disabled);
            });
        },
    );
}

#[test]
fn the_disable_sets_the_antenna_bit() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_disable_agc`).
    same(
        |bb| {
            bb.agc.disable();
        },
        |bb| {
            bb.agc.modify_agc_antenna_control(|w| {
                w.set_agc_disable();
            });
        },
    );
}

#[test]
fn the_initialization_s_two_parts_take_parameter_121_less_one_then_pulse_the_forced_gain() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_agc_reg_init`): parameter 121 0x40
    // gives the limits 0x3f and the index 0x40.
    same(
        |bb| {
            bb.agc.initialize_limits(GainIndex::constant::<0x40>());
            bb.agc.initialize_forced_gain();
        },
        |bb| {
            bb.agc.modify_rx_gain_limit_control(|w| {
                w.set_initial_gain_index(U32::constant::<0x3f>());
            });
            bb.agc.modify_agc_gain_limit_low(|w| {
                w.set_initial_gain_index(U32::constant::<0x3f>());
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_wifi_max_gain_index(U32::constant::<0x40>());
            });
            bb.agc.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0xbb8>());
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_index(0x32);
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
            bb.agc.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Disabled);
            });
            bb.agc.modify_agc_init_high_control(|w| {
                w.set_bits_24_31_opaque(0xd2);
            });
        },
    );
}

#[test]
fn the_gain_limits_take_the_last_index_and_the_limit_clamped_to_0x4c() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE: below the maximum the
    // limit is the index; above it, the maximum.
    for (index, limit) in [(0x30, 0x30), (0x4c, 0x4c), (0x60, 0x4c)] {
        same(
            |bb| {
                bb.agc
                    .configure_rx_gain_limits(GainIndex::new(index).expect("seven bits"))
            },
            |bb| {
                bb.agc.modify_agc_shared_control(|w| {
                    w.set_wifi_max_gain_index(seven(index));
                });
                bb.agc.modify_rx_gain_limit_control(|w| {
                    w.set_initial_gain_index(seven(limit));
                });
            },
        );
    }
}

#[test]
fn the_saturation_s_enable_and_disable_differ_in_their_bits_and_threshold() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_rfrx_sat_rst`), its two branches.
    same(
        |bb| {
            bb.agc.enable_rf_rx_saturation();
        },
        |bb| {
            bb.agc.write_rf_rx_saturation_config(|w| {
                w.set_value(0x0404);
            });
            bb.agc.modify_agc_saturation_control(|w| {
                w.set_bit_19_opaque()
                    .set_bit_24_opaque()
                    .set_bit_28_opaque()
                    .set_bits_30_31_opaque(U32::constant::<0x3>());
            });
            bb.agc.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0x800>());
            });
        },
    );
    same(
        |bb| {
            bb.agc.disable_rf_rx_saturation();
        },
        |bb| {
            bb.agc.write_rf_rx_saturation_config(|w| {
                w.set_value(0x0404);
            });
            bb.agc.modify_agc_saturation_control(|w| {
                w.clear_bit_19_opaque()
                    .clear_bit_24_opaque()
                    .clear_bit_28_opaque()
                    .set_bits_30_31_opaque(U32::constant::<0x0>());
            });
            bb.agc.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0x400>());
            });
        },
    );
}

#[test]
fn the_post_initialization_writes_the_saturation_gain_to_both_words() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW: the gain 0x0818_212d in its
    // two words between the saturation bit and the window and RX fields.
    same(
        |bb| {
            bb.agc.update_post_initialization();
        },
        |bb| {
            bb.agc.modify_agc_saturation_control(|w| {
                w.set_bit_26_opaque();
            });
            bb.agc.write_saturation_gain_low(|w| {
                w.set_value(0x0818_212d);
            });
            bb.agc.write_saturation_gain_high(|w| {
                w.set_value(0x0818_212d);
            });
            bb.agc.modify_rx_11b_window_control(|w| {
                w.set_bits_0_8_opaque(U32::constant::<0x1c0>());
            });
            bb.agc.modify_post_init_rx_control(|w| {
                w.set_bits_0_6_opaque(U32::constant::<0x17>());
            });
            bb.agc.modify_post_init_rx_control(|w| {
                w.set_bits_7_13_opaque(U32::constant::<0x17>());
            });
        },
    );
}

#[test]
fn the_11b_optimization_writes_its_values() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_rx_11b_opt`), its enabling branch.
    same(
        |bb| {
            bb.receiver_agc
                .clocked(&Clock)
                .enable_11b_optimization(&mut bb.agc);
        },
        |bb| {
            bb.agc.modify_rx_11b_path_control_0(|w| {
                w.set_bits_16_21_opaque(U32::constant::<0x3f>());
            });
            bb.agc.modify_rx_11b_path_control_0(|w| {
                w.set_bits_8_13_opaque(U32::constant::<0x21>());
            });
            bb.agc.modify_rx_11b_path_control_1(|w| {
                w.set_bits_10_15_opaque(U32::constant::<0x21>());
            });
            bb.agc.modify_rx_11b_path_control_1(|w| {
                w.set_bits_0_3_opaque(U32::constant::<0x3>());
            });
            bb.receiver_agc.modify_rx_11b_mode_control(|w| {
                w.set_bits_12_15_opaque(U32::constant::<0x9>());
            });
            bb.agc.modify_rx_11b_window_control(|w| {
                w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
            });
        },
    );
}

#[test]
fn the_antenna_clears_its_selection_then_sets_0x34_then_both_thresholds_0x1e() {
    // SOURCE(esp32s31): ROM_REV0_PHY_ANT_INIT, each word by a fresh read.
    same(
        |bb| bb.agc.configure_antenna(),
        |bb| {
            bb.agc.modify_antenna_control_0(|w| {
                w.set_bits_2_10_opaque(U32::constant::<0x0>())
                    .clear_rx_antenna_auto()
                    .clear_bit_0_opaque()
                    .clear_bit_12_opaque();
            });
            bb.agc.modify_agc_antenna_control(|w| {
                w.set_bits_11_17_opaque(U32::constant::<0x34>());
            });
            bb.agc.modify_antenna_control_2(|w| {
                w.set_bits_8_15_opaque(0x1e).set_bits_24_31_opaque(0x1e);
            });
        },
    );
}

#[test]
fn the_receive_compensation_writes_0xed_to_its_shared_then_its_high_field() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC, each word by a fresh read.
    same(
        |bb| bb.agc.configure_rx_compensation(),
        |bb| {
            bb.agc.modify_agc_shared_control(|w| {
                w.set_rx_compensation(0xed);
            });
            bb.agc.modify_rx_compensation_high_control(|w| {
                w.set_rx_compensation(0xed);
            });
        },
    );
}

#[test]
fn the_dc_memory_clear_sets_its_bit_then_clears_it() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_DC_MEM_CLR, each edge by a fresh read.
    same(
        |bb| bb.agc.clear_dc_memory(),
        |bb| {
            bb.agc.modify_dc_memory_control(|w| {
                w.set_bit_20_opaque();
            });
            bb.agc.modify_dc_memory_control(|w| {
                w.clear_bit_20_opaque();
            });
        },
    );
}

/// Of the first index the one before is the last that seven bits hold, as the ROM's byte less one
/// leaves it in the field.
#[test]
fn the_limits_of_the_first_index_are_the_last_of_seven_bits() {
    let mut log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::WIFI_BB));
    on_journal(&mut log, 0, |bb| {
        bb.agc.initialize_limits(GainIndex::constant::<0>());
        assert_eq!(
            bb.agc
                .read_rx_gain_limit_control()
                .initial_gain_index()
                .get(),
            0x7f
        );
        assert_eq!(
            bb.agc.read_agc_gain_limit_low().initial_gain_index().get(),
            0x7f
        );
        assert_eq!(
            bb.agc.read_agc_shared_control().wifi_max_gain_index().get(),
            0
        );
    });
}

#[test]
fn the_saturation_s_first_gain_is_written_to_both_words() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_reg_init`).
    same(
        |bb| bb.agc.initialize_saturation_gain(),
        |bb| {
            bb.agc.write_saturation_gain_low(|w| {
                w.set_value(0x0008_1825);
            });
            bb.agc.write_saturation_gain_high(|w| {
                w.set_value(0x0008_1825);
            });
        },
    );
}
