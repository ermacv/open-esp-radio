//! The baseband's configuration over the generated `WIFI_BB` words, and the MAC's word of the
//! analog bus's rate.
//!
//! Each operation keeps the complete ROM/blob body's order of fresh-read
//! updates. A whole-word image that writes undeclared bits stays a
//! generated PAC word operation.

#![forbid(unsafe_code)]

use crate::radio::phy::registers::{BasebandRegisters, PhyPlacement};
use oer_portable_values_bounded::bits::U32;

/// Configure all fourteen ordered TX-power tracking RMW edges.
///
/// SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG.
pub fn configure_tx_power_tracking<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    tracking: crate::types::PhyTxPowerTracking,
) {
    bb.wifi_bb.modify_tx_power_track_control_0(|w| {
        w.set_track_enable(tracking);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_0(|w| {
        w.set_bits_1_4_opaque(U32::constant::<0x0>());
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_0(|w| {
        w.set_bits_5_9_opaque(U32::constant::<0x1f>());
    });

    // The complete body clears the adjacent bits through separate reads.
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_1(|w| {
        w.clear_bit_0_opaque();
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_1(|w| {
        w.clear_bit_1_opaque();
    });

    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_3(|w| {
        w.set_bits_8_15_opaque(0x79);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_3(|w| {
        w.set_bits_0_7_opaque(0x83);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_2(|w| {
        w.set_bits_24_31_opaque(0x8d);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_2(|w| {
        w.set_bits_16_23_opaque(0x96);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_2(|w| {
        w.set_bits_8_15_opaque(0xa0);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_2(|w| {
        w.set_bits_0_7_opaque(0xb1);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_1(|w| {
        w.set_bits_23_30_opaque(0xbe);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_1(|w| {
        w.set_bits_15_22_opaque(0xd2);
    });
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_tx_power_track_control_1(|w| {
        w.set_bits_7_14_opaque(0xe6);
    });
}

/// Configure both I²C TX-rate fields.
pub fn configure_i2c_tx_rate<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
        w.set_bits_18_25_opaque(0x55);
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x2>());
    });
}

/// Configure the baseband watchdog and enable its hardware BB reset action.
/// The interrupt gate is preserved. Hardware resets BB on timeout; the reset
/// extent is not measured. SOURCE: ROM_REV0_BB_WATCHDOG_LANES_20261026.
pub fn configure_watchdog<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_watchdog_control(|w| {
        w.set_search_limit(0xaa).set_search_check_enable();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_watchdog_enable(|w| {
        w.set_watchdog_reset_enable(
            oer_ip_espressif_wifi_bb_block::registers::baseband_watchdog_enable::WatchdogResetEnable::Enabled,
        );
    });
}

/// Enable all four recovered automatic noise-floor controls.
pub fn configure_noise_floor_auto<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_noise_floor_control(|w| {
        w.set_measure_enable();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_noise_floor_control(|w| {
        w.set_measure_repeat();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_noise_floor_enable_0(|w| {
        w.set_bit_0_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_noise_floor_enable_1(|w| {
        w.set_bit_0_opaque();
    });
}

/// The first of the PA-on configuration's operations: the baseband's control. The front end's
/// first write follows it.
pub fn configure_tx_pa_on_control<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_control(|w| {
        w.set_bits_11_20_opaque(U32::constant::<0x14>());
    });
}

/// The PA-on configuration's table and its timing, between the front end's writes.
pub fn configure_tx_pa_on_table<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    bb.wifi_bb.write_word_0c6c_opaque(|w| {
        w.set_bits_0_31_opaque(0x0661_a45f);
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_timing(|w| {
        w.set_bits_0_9_opaque(U32::constant::<0x1e>());
    });
}

/// Channel 14's field of `WIFI_BB + 0x400`, one read-modify-write.
/// SOURCE: [`crate::radio::phy::baseband::PhyChannel14Field`].
pub fn configure_channel_14_field<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    field: crate::radio::phy::baseband::PhyChannel14Field,
) {
    let image = match field {
        crate::radio::phy::baseband::PhyChannel14Field::Channel14 => U32::constant::<0x1>(),
        crate::radio::phy::baseband::PhyChannel14Field::OtherChannel => U32::constant::<0x3>(),
    };
    bb.wifi_bb.modify_word_0400_opaque(|w| {
        w.set_tx_11b_filter_select(image);
    });
}

/// Apply the local prefix of complete rev0 ROM `phy_bb_reg_init`.
pub fn initialize_baseband_prefix<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0400_opaque(|w| {
        w.set_tx_11b_filter_select(U32::constant::<0x3>());
    });
}

/// Apply the twelve local middle edges of complete `phy_bb_reg_init`.
pub fn initialize_baseband_middle<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0808_opaque(|w| {
        w.set_bits_7_13_opaque(U32::constant::<0x60>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_08dc_opaque(|w| {
        w.set_bits_7_13_opaque(U32::constant::<0x2>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_08e4_opaque(|w| {
        w.clear_bit_22_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_timing(|w| {
        w.set_bits_12_19_opaque(0x0);
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_090c_opaque(|w| {
        w.clear_bit_11_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0ca8_opaque(|w| {
        w.set_bit_20_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0980_opaque(|w| {
        w.clear_bit_25_opaque();
    });

    // Complete ROM updates the adjacent mode bits through separate reads.
    // SOURCE: ROM_REV0_PHY_CBW_FEATURE_WATCHDOG, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0890_opaque(|w| {
        w.clear_he_ru26_good_response_disable();
    });
    // SOURCE: ROM_REV0_PHY_CBW_FEATURE_WATCHDOG, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0890_opaque(|w| {
        w.set_he_ru26_good_response_enable();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0a28_opaque(|w| {
        w.clear_bit_22_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0cd0_opaque(|w| {
        w.set_bit_0_opaque()
            .set_bit_1_opaque()
            .set_bit_2_opaque()
            .set_bit_3_opaque()
            .set_bits_16_19_opaque(U32::constant::<0xf>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_control(|w| {
        w.set_bit_9_opaque();
    });
}

/// Apply the five local tail edges of complete `phy_bb_reg_init`.
pub fn initialize_baseband_tail<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // Complete ROM clears bits 7:6 and bit 8 through separate reads.
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_043c_opaque(|w| {
        w.set_bits_6_7_opaque(U32::constant::<0x0>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_043c_opaque(|w| {
        w.clear_bit_8_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0428_opaque(|w| {
        w.set_bit_14_opaque();
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0428_opaque(|w| {
        w.set_bits_8_13_opaque(U32::constant::<0x15>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_word_0cd0_opaque(|w| {
        w.set_bit_0_opaque()
            .set_bit_1_opaque()
            .set_bit_2_opaque()
            .set_bit_3_opaque()
            .set_bits_16_19_opaque(U32::constant::<0xf>());
    });
}

#[cfg(test)]
mod tests;
