//! The AGC's operations on the journal of register accesses, each
//! operation against the PAC's accessors with literal values on a second
//! journal, over memory of no bits and of every bit set.

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable;

use super::ops;
use crate::{
    phy_blocks_mut,
    radio::phy::{
        on_journal::{Hardware, Placement, quiet},
        registers::AgcRegisters,
    },
};

/// The fills of memory each operation runs over.
const FILLS: [u32; 2] = [0, u32::MAX];

/// `operation` and `expected` make the same accesses over each fill.
fn same_accesses(
    operation: impl Fn(&mut Hardware<'_, '_>),
    expected: impl Fn(&mut Hardware<'_, '_>),
) {
    for fill in FILLS {
        crate::radio::phy::on_journal::same_accesses(quiet, fill, &operation, &expected);
    }
}

/// `operation` on the AGC's block against `expected` on the same block.
fn same_on_agc(
    operation: impl for<'a> Fn(&mut AgcRegisters<Placement<'a>>),
    expected: impl for<'a> Fn(&mut AgcRegisters<Placement<'a>>),
) {
    same_accesses(
        |hardware| operation(&mut phy_blocks_mut(hardware).phy_agc_oracle),
        |hardware| expected(&mut phy_blocks_mut(hardware).phy_agc_oracle),
    );
}

#[test]
fn the_work_mode_s_pulse_forces_gain_index_0x32_then_enables_the_force() {
    // SOURCE: ROM_REV0_PHY_PBUS: after the work mode's 1 µs delay, the
    // forced gain index, then its enable, each by a fresh read.
    same_accesses(
        |hardware| super::configure_pbus_work_mode_pulse(hardware),
        |hardware| {
            let agc = &mut phy_blocks_mut(hardware).phy_agc_oracle;
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_index(0x32);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
        },
    );
}

#[test]
fn the_work_mode_s_pulse_ends_with_the_force_disabled() {
    // SOURCE: ROM_REV0_PHY_PBUS: after the 2 µs delay, the force's enable
    // cleared by a fresh read; the index stays.
    same_accesses(
        |hardware| super::clear_pbus_work_mode_pulse(hardware),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_agc_oracle
                .wifi_bb
                .modify_agc_shared_control(|w| {
                    w.set_forced_gain_enable(ForcedGainEnable::Disabled);
                });
        },
    );
}

/// The two RX 11b path words are stored whole, without a read, with the
/// ROM's values (SOURCE: ROM_REV0_PHY_AGC).
#[test]
fn the_baseband_update_stores_the_rx_11b_path_words_whole() {
    let mut log =
        oer_portable_machine_model::JournalLog::new(oer_portable_machine_model::AsWritten);
    crate::radio::phy::on_journal::on_journal(&mut log, 0, |hardware| {
        super::update_baseband_registers(hardware);
    });
    let touched: std::vec::Vec<_> = log
        .accesses()
        .iter()
        .filter(|access| {
            access.region.name() == "wifi_bb" && [0x044, 0x124].contains(&access.offset.get())
        })
        .map(|access| (access.offset.get(), access.direction, access.value))
        .collect();
    let write = oer_portable_machine_model::Direction::Write;
    assert_eq!(
        touched,
        [(0x044, write, 0xfe3f_e1fe), (0x124, write, 0xb220_8553)]
    );
}

#[test]
fn the_baseband_update_writes_its_images_and_fields_in_the_rom_s_order() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_bb_agc_reg_update`).
    same_on_agc(
        |agc| {
            ops::update_baseband_registers(agc);
        },
        |agc| {
            agc.wifi_bb_brx.initialize_agc_update_8070();
            agc.wifi_bb.initialize_agc_update_78a4();
            agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
                w.clear_bit_26_opaque();
            });
            agc.wifi_bb_brx.initialize_agc_update_8010();
            agc.wifi_bb_brx.initialize_agc_update_8018();
            agc.wifi_bb_brx.initialize_agc_update_801c();
            agc.wifi_bb_brx.initialize_agc_update_8020();
            agc.wifi_bb_brx.initialize_agc_update_8028();
            agc.wifi_bb_brx.initialize_agc_update_802c();
            agc.wifi_bb_brx.modify_agc_update_8078_control(|w| {
                w.set_bits_20_22_opaque(U32::constant::<0x7>());
            });
            agc.wifi_bb.update_rx_11b_path_control_0();
            agc.wifi_bb.initialize_agc_update_7048();
            agc.wifi_bb.initialize_rx_11b_window_control();
            agc.wifi_bb.update_rx_11b_path_control_1();
        },
    );
}

#[test]
fn the_enable_clears_the_antenna_bit_and_pulses_the_force() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_enable_agc`).
    same_on_agc(
        |agc| {
            ops::enable(agc);
        },
        |agc| {
            agc.wifi_bb.modify_agc_antenna_control(|w| {
                w.clear_bit_29_opaque();
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Disabled);
            });
        },
    );
}

#[test]
fn the_disable_sets_the_antenna_bit() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_disable_agc`).
    same_on_agc(
        |agc| {
            ops::disable(agc);
        },
        |agc| {
            agc.wifi_bb.modify_agc_antenna_control(|w| {
                w.set_bit_29_opaque();
            });
        },
    );
}

#[test]
fn the_initialization_takes_parameter_121_less_one_and_parameter_120_offset() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_agc_reg_init`): parameter 121 0x40
    // gives the limits 0x3f and the index 0x40; parameter 120 0x12 gives
    // 0x62.
    same_on_agc(
        |agc| ops::initialize_registers(agc, 0x40, 0x12),
        |agc| {
            agc.wifi_bb.modify_rx_gain_limit_control(|w| {
                w.set_rx_initial_gain_index_low_bits(0x3f);
            });
            agc.wifi_bb.modify_agc_gain_limit_low(|w| {
                w.set_agc_initial_gain_index_low_bits(0x3f);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_wifi_max_gain_index_low_bits(0x40);
            });
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0xbb8>());
            });
            agc.fe.modify_agc_parameter_control(|w| {
                w.set_bits_4_11_opaque(0x40);
            });
            agc.fe.modify_agc_parameter_control(|w| {
                w.set_bits_12_19_opaque(0x62);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_index(0x32);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Disabled);
            });
            agc.wifi_bb.modify_agc_init_high_control(|w| {
                w.set_bits_24_31_opaque(0xd2);
            });
        },
    );
}

#[test]
fn the_gain_limits_take_the_last_index_and_the_limit_clamped_to_0x4c() {
    // SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE: below the maximum the
    // limit is the index; above it, the maximum.
    for (index, limit) in [(0x30, 0x30), (0x4c, 0x4c), (0x60, 0x4c)] {
        same_on_agc(
            |agc| ops::configure_rx_gain_limits(agc, index),
            |agc| {
                agc.wifi_bb.modify_agc_shared_control(|w| {
                    w.set_wifi_max_gain_index_low_bits(index);
                });
                agc.wifi_bb.modify_rx_gain_limit_control(|w| {
                    w.set_rx_initial_gain_index_low_bits(limit);
                });
            },
        );
    }
}

#[test]
fn the_saturation_s_enable_and_disable_differ_in_their_bits_and_threshold() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_rfrx_sat_rst`), its two branches.
    same_on_agc(
        |agc| {
            ops::enable_rf_rx_saturation(agc);
        },
        |agc| {
            agc.wifi_bb.initialize_rf_rx_saturation_config();
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.set_bit_19_opaque()
                    .set_bit_24_opaque()
                    .set_bit_28_opaque()
                    .set_bits_30_31_opaque(U32::constant::<0x3>());
            });
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0x800>());
            });
        },
    );
    same_on_agc(
        |agc| {
            ops::disable_rf_rx_saturation(agc);
        },
        |agc| {
            agc.wifi_bb.initialize_rf_rx_saturation_config();
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.clear_bit_19_opaque()
                    .clear_bit_24_opaque()
                    .clear_bit_28_opaque()
                    .set_bits_30_31_opaque(U32::constant::<0x0>());
            });
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.set_bits_0_18_opaque(U32::constant::<0x400>());
            });
        },
    );
}

#[test]
fn the_post_initialization_writes_the_saturation_gain_to_both_words() {
    // SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW: the gain 0x0818_212d in its
    // two words between the saturation bit and the window and RX fields.
    same_on_agc(
        |agc| {
            ops::update_post_initialization(agc);
        },
        |agc| {
            agc.wifi_bb.modify_agc_saturation_control(|w| {
                w.set_bit_26_opaque();
            });
            agc.wifi_bb.write_saturation_gain_low(|w| {
                w.set_value(0x0818_212d);
            });
            agc.wifi_bb.write_saturation_gain_high(|w| {
                w.set_value(0x0818_212d);
            });
            agc.wifi_bb.modify_rx_11b_window_control(|w| {
                w.set_bits_0_8_opaque(U32::constant::<0x1c0>());
            });
            agc.wifi_bb.modify_post_init_rx_control(|w| {
                w.set_bits_0_6_opaque(U32::constant::<0x17>());
            });
            agc.wifi_bb.modify_post_init_rx_control(|w| {
                w.set_bits_7_13_opaque(U32::constant::<0x17>());
            });
        },
    );
}

#[test]
fn the_11b_optimization_s_branches_write_their_values() {
    // SOURCE: ROM_REV0_PHY_AGC (`phy_rx_11b_opt`), its two branches: the
    // same six fields, the window alike.
    same_on_agc(
        |agc| {
            ops::enable_rx_11b_optimization(agc);
        },
        |agc| {
            agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
                w.set_bits_16_21_opaque(U32::constant::<0x3f>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
                w.set_bits_8_13_opaque(U32::constant::<0x21>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
                w.set_bits_10_15_opaque(U32::constant::<0x21>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
                w.set_bits_0_3_opaque(U32::constant::<0x3>());
            });
            agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
                w.set_bits_12_15_opaque(U32::constant::<0x9>());
            });
            agc.wifi_bb.modify_rx_11b_window_control(|w| {
                w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
            });
        },
    );
    same_on_agc(
        |agc| {
            ops::disable_rx_11b_optimization(agc);
        },
        |agc| {
            agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
                w.set_bits_16_21_opaque(U32::constant::<0x3e>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
                w.set_bits_8_13_opaque(U32::constant::<0x18>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
                w.set_bits_10_15_opaque(U32::constant::<0x18>());
            });
            agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
                w.set_bits_0_3_opaque(U32::constant::<0x4>());
            });
            agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
                w.set_bits_12_15_opaque(U32::constant::<0x6>());
            });
            agc.wifi_bb.modify_rx_11b_window_control(|w| {
                w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
            });
        },
    );
}

#[test]
fn the_antenna_clears_its_selection_then_sets_0x34_then_both_thresholds_0x1e() {
    // SOURCE: ROM_REV0_PHY_ANT_INIT, each word by a fresh read.
    same_accesses(
        |hardware| super::configure_antenna(hardware),
        |hardware| {
            let agc = &mut phy_blocks_mut(hardware).phy_agc_oracle;
            agc.wifi_bb.modify_antenna_control_0(|w| {
                w.set_bits_0_10_opaque(U32::constant::<0x0>())
                    .clear_bit_12_opaque();
            });
            agc.wifi_bb.modify_agc_antenna_control(|w| {
                w.set_bits_11_17_opaque(U32::constant::<0x34>());
            });
            agc.wifi_bb.modify_antenna_control_2(|w| {
                w.set_bits_8_15_opaque(0x1e).set_bits_24_31_opaque(0x1e);
            });
        },
    );
}

#[test]
fn the_receive_compensation_writes_0xed_to_its_shared_then_its_high_field() {
    // SOURCE: ROM_REV0_PHY_AGC, each word by a fresh read.
    same_accesses(
        |hardware| super::configure_rx_compensation(hardware),
        |hardware| {
            let agc = &mut phy_blocks_mut(hardware).phy_agc_oracle;
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_bits_0_7_opaque(0xed);
            });
            agc.wifi_bb.modify_rx_compensation_high_control(|w| {
                w.set_bits_24_31_opaque(0xed);
            });
        },
    );
}

#[test]
fn the_dc_memory_clear_sets_its_bit_then_clears_it() {
    // SOURCE: BLOB_LIBPHY_PHY_DC_MEM_CLR, each edge by a fresh read.
    same_accesses(
        |hardware| super::clear_dc_memory(hardware),
        |hardware| {
            let agc = &mut phy_blocks_mut(hardware).phy_agc_oracle;
            agc.wifi_bb.modify_dc_memory_control(|w| {
                w.set_bit_20_opaque();
            });
            agc.wifi_bb.modify_dc_memory_control(|w| {
                w.clear_bit_20_opaque();
            });
        },
    );
}

#[test]
fn the_baseband_update_entry_ends_with_register_updates_enabled() {
    // SOURCE: ROM_REV0_PHY_AGC: the system update follows the fourteen AGC
    // edges.
    same_accesses(
        |hardware| super::update_baseband_registers(hardware),
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            ops::update_baseband_registers(&mut blocks.phy_agc_oracle);
            blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                w.set_bit_11_opaque()
                    .set_bits_12_13_opaque(U32::constant::<0x3>());
            });
        },
    );
}
