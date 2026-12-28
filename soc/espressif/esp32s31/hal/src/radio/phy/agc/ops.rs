//! AGC register operations over the generated PHY AGC block.
//!
//! Each operation keeps the vendor body's order of fresh-read updates and of
//! the words he stores whole, without a read.

#![forbid(unsafe_code)]

use crate::radio::phy::registers::{AgcRegisters, PhyPlacement};
use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;
use oer_portable_values_bounded::bits::U32;

/// Complete rev0 ROM `phy_reg_update_new` saturation-gain image.
///
/// SOURCE: BLOB_LIBPHY_PHY_REG_UPDATE_NEW.
const POST_INITIALIZATION_SATURATION_GAIN: u32 = 0x0818_212d;

/// Complete `phy_set_rx_gain_table` clamps the final limit to this index.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
const RX_GAIN_TABLE_FINAL_LIMIT_MAXIMUM: u8 = 0x4c;

/// Apply all fourteen internal MMIO edges of `phy_bb_agc_reg_update`: twelve words stored whole
/// and two fields.
///
/// SOURCE: ROM_REV0_PHY_AGC; of the window's word BLOB_BX16_ROM_11B_WINDOW_IMAGE_20261027 too.
pub fn update_baseband_registers<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb_brx.write_word_1070_opaque(|w| {
        w.set_bits_0_31_opaque(0x0000_08c7);
    });
    agc.wifi_bb.write_word_08a4_opaque(|w| {
        w.set_bits_0_31_opaque(0x0001_721f);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_rx_11b_mode_control(|w| {
        w.clear_bit_26_opaque();
    });
    agc.wifi_bb_brx.write_word_1010_opaque(|w| {
        w.set_bits_0_31_opaque(0x0008_52a1);
    });
    agc.wifi_bb_brx.write_word_1018_opaque(|w| {
        w.set_bits_0_31_opaque(0x0060_0030);
    });
    agc.wifi_bb_brx.write_word_101c_opaque(|w| {
        w.set_bits_0_31_opaque(0x0100_00a0);
    });
    agc.wifi_bb_brx.write_word_1020_opaque(|w| {
        w.set_bits_0_31_opaque(0x0000_0180);
    });
    agc.wifi_bb_brx.write_word_1028_opaque(|w| {
        w.set_bits_0_31_opaque(0xc040_3020);
    });
    agc.wifi_bb_brx.write_word_102c_opaque(|w| {
        w.set_bits_0_31_opaque(0x0100_0080);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb_brx.modify_agc_update_8078_control(|w| {
        w.set_bits_20_22_opaque(U32::constant::<0x7>());
    });
    // SOURCE: ROM_REV0_PHY_AGC: the whole word `0xfe3fe1fe`, stored
    // without a read.
    agc.wifi_bb
        .store_rx_11b_path_control_0(wifi_bb::rx_11b_path_control_0::Whole {
            rx_sense: 0xfe,
            bits_8_13_opaque: U32::constant::<0x21>(),
            bits_14_15_opaque: U32::constant::<0x3>(),
            bits_16_21_opaque: U32::constant::<0x3f>(),
            bits_22_31_opaque: U32::constant::<0x3f8>(),
        });
    agc.wifi_bb.write_word_0048_opaque(|w| {
        w.set_bits_0_31_opaque(0xff7d_a4f3);
    });
    agc.wifi_bb
        .store_rx_11b_window_control(wifi_bb::rx_11b_window_control::Whole {
            bits_0_8_opaque: U32::constant::<0x1c8>(),
            bits_9_31_opaque: U32::constant::<0x35663>(),
        });
    // SOURCE: ROM_REV0_PHY_AGC: the whole word `0xb2208553`, stored
    // without a read.
    agc.wifi_bb
        .store_rx_11b_path_control_1(wifi_bb::rx_11b_path_control_1::Whole {
            bits_0_3_opaque: U32::constant::<0x3>(),
            bits_4_9_opaque: U32::constant::<0x15>(),
            bits_10_15_opaque: U32::constant::<0x21>(),
            rx_sense: 0x20,
            bits_24_31_opaque: 0xb2,
        });
}

/// Apply complete rev0 ROM `phy_disable_agc`.
pub fn disable<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_antenna_control(|w| {
        w.set_agc_disable();
    });
}

/// Apply complete rev0 ROM `phy_enable_agc`.
pub fn enable<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    use oer_ip_espressif_wifi_bb_block::registers::agc_shared_control::ForcedGainEnable;
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_antenna_control(|w| {
        w.clear_agc_disable();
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
        w.set_rx_compensation(0xed);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_rx_compensation_high_control(|w| {
        w.set_rx_compensation(0xed);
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
            oer_ip_espressif_wifi_bb_block::registers::agc_shared_control::ForcedGainEnable::Enabled,
        );
    });
}

/// Clear the PBus work-mode pulse after the caller-owned 2 µs delay.
pub fn clear_pbus_work_mode_pulse<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_ip_espressif_wifi_bb_block::registers::agc_shared_control::ForcedGainEnable::Disabled,
        );
    });
}

/// The baseband's first four of the ten fresh-read updates of complete `phy_agc_reg_init`: its
/// limits. The front end's two parameters follow them.
///
/// SOURCE: ROM_REV0_PHY_AGC. The first two limits take parameter 121 less
/// one, the gain index parameter 121 itself, each kept to seven bits.
pub fn initialize_limits<P: PhyPlacement>(agc: &mut AgcRegisters<P>, parameter_121: u8) {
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
}

/// The baseband's last four updates of complete `phy_agc_reg_init`, after the front end's two.
///
/// SOURCE: ROM_REV0_PHY_AGC.
pub fn initialize_forced_gain<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_index(0x32);
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_ip_espressif_wifi_bb_block::registers::agc_shared_control::ForcedGainEnable::Enabled,
        );
    });
    // SOURCE: ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
    agc.wifi_bb.modify_agc_shared_control(|w| {
        w.set_forced_gain_enable(
            oer_ip_espressif_wifi_bb_block::registers::agc_shared_control::ForcedGainEnable::Disabled,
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
        w.set_bits_2_10_opaque(U32::constant::<0x0>())
            .clear_rx_antenna_auto()
            .clear_bit_0_opaque()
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
    agc.wifi_bb.write_rf_rx_saturation_config(|w| {
        w.set_value(0x0404);
    });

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
/// `function-records`, pin `esp32s31/libphy`): `lw [0x2010705c]`, `or
/// 0x4000000`, `sw`, after `phy_rx_table_init` and before
/// `phy_rfrx_sat_rst(0)`.
pub fn set_saturation_bit_26<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb.modify_agc_saturation_control(|w| {
        w.set_bit_26_opaque();
    });
}

/// Apply the disabling branch of complete rev0 ROM `phy_rfrx_sat_rst`, its
/// branch for the argument 0.
pub fn disable_rf_rx_saturation<P: PhyPlacement>(agc: &mut AgcRegisters<P>) {
    agc.wifi_bb.write_rf_rx_saturation_config(|w| {
        w.set_value(0x0404);
    });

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
