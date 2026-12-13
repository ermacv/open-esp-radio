//! AGC register operations over the generated PHY AGC block.
//!
//! Each operation keeps the vendor body's order of fresh-read updates. A
//! whole-word image that writes undeclared bits stays a generated PAC word
//! operation (`initialize_agc_update_*`).

#![forbid(unsafe_code)]

use crate::radio::phy::registers::{AgcRegisters, PhyPlacement};
use oer_portable_bounded::bits::U32;

/// Complete rev0 ROM `phy_reg_update_new` saturation-gain image.
///
/// SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW.
const POST_INITIALIZATION_SATURATION_GAIN: u32 = 0x0818_212d;

/// Complete `phy_set_rx_gain_table` clamps the final limit to this index.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
const RX_GAIN_TABLE_FINAL_LIMIT_MAXIMUM: u8 = 0x4c;

/// Complete `phy_agc_reg_init` adds this offset to parameter 120.
///
/// SOURCE: ROM_REV0_PHY_AGC.
const PARAMETER_120_OFFSET: u8 = 0x50;

/// Apply all fourteen internal MMIO edges of `phy_bb_agc_reg_update`.
pub fn update_baseband_registers<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb_brx.initialize_agc_update_8070();
    agc.wifi_bb.initialize_agc_update_78a4();
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
        w.clear_bit_26_opaque();
    });
    agc.wifi_bb_brx.initialize_agc_update_8010();
    agc.wifi_bb_brx.initialize_agc_update_8018();
    agc.wifi_bb_brx.initialize_agc_update_801c();
    agc.wifi_bb_brx.initialize_agc_update_8020();
    agc.wifi_bb_brx.initialize_agc_update_8028();
    agc.wifi_bb_brx.initialize_agc_update_802c();
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_agc_update_8078_control(|w| {
        w.set_bits_20_22_opaque(U32::constant::<0x7>());
    });
    // SOURCE: ROM_REV0_PHY_AGC. The vendor stores the whole word
    // (`0xfe3fe1fe`) without a read; ours assigns every field in a
    // read-modify-write, so the read is ours and the value written the
    // same (oer-notes/research/671-access-blocks-2026-12-13.md, family 7).
    agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
        w.set_rx_sense(0xfe)
            .set_bits_8_13_opaque(U32::constant::<0x21>())
            .set_bits_14_15_opaque(U32::constant::<0x3>())
            .set_bits_16_21_opaque(U32::constant::<0x3f>())
            .set_bits_22_31_opaque(U32::constant::<0x3f8>());
    });
    agc.wifi_bb.initialize_agc_update_7048();
    agc.wifi_bb.initialize_rx_11b_window_control();
    // SOURCE: ROM_REV0_PHY_AGC. As the word above: the vendor stores
    // `0xb2208553` whole; ours reads, then assigns every field.
    agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
        w.set_bits_0_3_opaque(U32::constant::<0x3>())
            .set_bits_4_9_opaque(U32::constant::<0x15>())
            .set_bits_10_15_opaque(U32::constant::<0x21>())
            .set_bits_16_31_opaque(0xb220);
    });
}

/// Apply complete rev0 ROM `phy_disable_agc`.
pub fn disable<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_antenna_control(|w| {
        w.set_bit_29_opaque();
    });
}

/// Apply complete rev0 ROM `phy_enable_agc`.
pub fn enable<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    use oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable;
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_antenna_control(|w| {
        w.clear_bit_29_opaque();
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(ForcedGainEnable::Enabled);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(ForcedGainEnable::Disabled);
    });
}

/// Publish both complete pinned RX-compensation fields in order.
pub fn configure_rx_compensation<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_bits_0_7_opaque(0xed);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_compensation_high_control(|w| {
        w.set_bits_24_31_opaque(0xed);
    });
}

/// Pulse the DC-memory clear field through two fresh RMWs.
pub fn clear_dc_memory<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_DC_MEM_CLR, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_dc_memory_control(|w| {
        w.set_bit_20_opaque();
    });
    // SOURCE: BLOB_LIBPHY_PHY_DC_MEM_CLR, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_dc_memory_control(|w| {
        w.clear_bit_20_opaque();
    });
}

/// Apply the two MMIO edges after the PBus work-mode 1 µs delay.
pub fn configure_pbus_work_mode_pulse<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_index(0x32);
    });
    // SOURCE: ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable::Enabled,
        );
    });
}

/// Clear the PBus work-mode pulse after the caller-owned 2 µs delay.
pub fn clear_pbus_work_mode_pulse<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable::Disabled,
        );
    });
}

/// Apply all ten fresh-read updates of complete `phy_agc_reg_init`.
///
/// SOURCE: ROM_REV0_PHY_AGC. The first two limits take parameter 121 less
/// one, the gain index parameter 121 itself, each kept to seven bits.
pub fn initialize_registers<P: PhyPlacement>(
    agc: &mut AgcRegisters<P>,
    parameter_121: u8,
    parameter_120: u8,
) {
    let limit = parameter_121.wrapping_sub(1);
    agc.wifi_bb.modify_rx_gain_limit_control(|w| {
        w.set_rx_initial_gain_index_low_bits(limit);
    });
    agc.wifi_bb.modify_agc_gain_limit_low(|w| {
        w.set_agc_initial_gain_index_low_bits(limit);
    });
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_wifi_max_gain_index_low_bits(parameter_121);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bits_0_18_opaque(U32::constant::<0xbb8>());
    });
    agc.fe.modify_agc_parameter_control(|w| {
        w.set_bits_4_11_opaque(parameter_121);
    });
    agc.fe.modify_agc_parameter_control(|w| {
        w.set_bits_12_19_opaque(parameter_120.wrapping_add(PARAMETER_120_OFFSET));
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_index(0x32);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable::Enabled,
        );
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable::Disabled,
        );
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_init_high_control(|w| {
        w.set_bits_24_31_opaque(0xd2);
    });
}

/// Apply all three fresh-read antenna initialization updates.
pub fn configure_antenna<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_antenna_control_0(|w| {
        w.set_bits_0_10_opaque(U32::constant::<0x0>())
            .clear_bit_12_opaque();
    });
    // SOURCE: ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_antenna_control(|w| {
        w.set_bits_11_17_opaque(U32::constant::<0x34>());
    });
    // SOURCE: ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_antenna_control_2(|w| {
        w.set_bits_8_15_opaque(0x1e).set_bits_24_31_opaque(0x1e);
    });
}

/// Apply the enabling branch of complete rev0 ROM `phy_rfrx_sat_rst`, its
/// branch for a nonzero argument.
pub fn enable_rf_rx_saturation<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb.initialize_rf_rx_saturation_config();

    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bit_19_opaque()
            .set_bit_24_opaque()
            .set_bit_28_opaque()
            .set_bits_30_31_opaque(U32::constant::<0x3>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bits_0_18_opaque(U32::constant::<0x800>());
    });
}

/// Set bit 26 of the saturation control, its other bits kept: the baseband
/// initialization's own write before its saturation check.
///
/// SOURCE: pinned libphy `phy_bb_init` +0xf6..+0x104 (Blobray
/// `function-records`, pin `esp32s31/libphy`): `lw [0x2010705c]`,
/// `or 0x4000000`, `sw`, after `phy_rx_table_init` and before
/// `phy_rfrx_sat_rst(0)` (oer-notes/research/671-the-22-blocks-2026-12-13.md,
/// blocks 16, 17, 19, 20).
pub fn set_saturation_bit_26<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bit_26_opaque();
    });
}

/// Apply the disabling branch of complete rev0 ROM `phy_rfrx_sat_rst`, its
/// branch for the argument 0.
pub fn disable_rf_rx_saturation<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb.initialize_rf_rx_saturation_config();

    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.clear_bit_19_opaque()
            .clear_bit_24_opaque()
            .clear_bit_28_opaque()
            .set_bits_30_31_opaque(U32::constant::<0x0>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bits_0_18_opaque(U32::constant::<0x400>());
    });
}

/// Publish both final RX-gain limits through separate fresh RMWs.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE. The index takes the last
/// index, the limit the last index clamped to
/// [`RX_GAIN_TABLE_FINAL_LIMIT_MAXIMUM`], each kept to seven bits.
pub fn configure_rx_gain_limits<P: PhyPlacement>(agc: &mut AgcRegisters<P>, wifi_last_index: u8) {
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_wifi_max_gain_index_low_bits(wifi_last_index);
    });
    let limit = if wifi_last_index < RX_GAIN_TABLE_FINAL_LIMIT_MAXIMUM {
        wifi_last_index
    } else {
        RX_GAIN_TABLE_FINAL_LIMIT_MAXIMUM
    };
    agc.wifi_bb.modify_rx_gain_limit_control(|w| {
        w.set_rx_initial_gain_index_low_bits(limit);
    });
}

/// Publish one saturation-gain word to both recovered destinations.
pub fn set_saturation_gain<P: PhyPlacement>(agc: &mut AgcRegisters<P>, value: u32) {
    agc.wifi_bb.write_saturation_gain_low(|w| {
        w.set_value(value);
    });
    agc.wifi_bb.write_saturation_gain_high(|w| {
        w.set_value(value);
    });
}

/// Apply `phy_reg_update_new` while preserving the independently owned FTM
/// mode.
pub fn update_post_initialization<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bit_26_opaque();
    });
    set_saturation_gain(agc, POST_INITIALIZATION_SATURATION_GAIN);
    // SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_window_control(|w| {
        w.set_bits_0_8_opaque(U32::constant::<0x1c0>());
    });
    // SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_post_init_rx_control(|w| {
        w.set_bits_0_6_opaque(U32::constant::<0x17>());
    });
    // SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_post_init_rx_control(|w| {
        w.set_bits_7_13_opaque(U32::constant::<0x17>());
    });
}

/// Apply the enabling branch of complete rev0 ROM `phy_rx_11b_opt`.
pub fn enable_rx_11b_optimization<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
        w.set_bits_16_21_opaque(U32::constant::<0x3f>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
        w.set_bits_8_13_opaque(U32::constant::<0x21>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
        w.set_bits_10_15_opaque(U32::constant::<0x21>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
        w.set_bits_0_3_opaque(U32::constant::<0x3>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
        w.set_bits_12_15_opaque(U32::constant::<0x9>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_window_control(|w| {
        w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
    });
}

/// Apply the disabling branch of complete rev0 ROM `phy_rx_11b_opt`.
pub fn disable_rx_11b_optimization<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
        w.set_bits_16_21_opaque(U32::constant::<0x3e>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_0(|w| {
        w.set_bits_8_13_opaque(U32::constant::<0x18>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
        w.set_bits_10_15_opaque(U32::constant::<0x18>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_path_control_1(|w| {
        w.set_bits_0_3_opaque(U32::constant::<0x4>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
        w.set_bits_12_15_opaque(U32::constant::<0x6>());
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_11b_window_control(|w| {
        w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
    });
}
