//! PHY baseband register operations over the generated baseband
//! configuration, front-end, PBus and clock blocks.
//!
//! Each operation keeps the complete ROM/blob body's order of fresh-read
//! updates. A whole-word image that writes undeclared bits stays a
//! generated PAC word operation.

#![forbid(unsafe_code)]

use crate::radio::phy::registers::{BasebandRegisters, ClockRegisters, PhyPlacement};
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_fe_block::registers::Pbus;
use oer_portable_values_bounded::bits::U32;
use {oer_ip_espressif_fe_block::registers::FrontEndData, oer_portable_machine_mmio::Placement};

use crate::radio::phy::i2c::PhyAdcRate;

/// The power detector's table byte (`POWER_DETECTOR_TABLE_1` bits 7:0)
/// as the registration leaves it: the low byte of the word `0x00ff0f64`, which
/// [`initialize_power_detector_registers`] stores and nothing but the TX DC
/// calibration's level writes after it.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`),
/// BLOB_BX16_ROM_PWDET_IMAGE_20261027;
/// BLOB_LIBPHY_CALIBRATION_LEVEL_FIELDS_20261214: the field's only writers
/// are `phy_pwdet_reg_init` and `phy_txdc_cal_pwdet_init`.
pub const POWER_DETECTOR_REGISTRATION_TABLE: u8 = 0x64;

/// The other bits of that word, whose meaning is unknown.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR, BLOB_BX16_ROM_PWDET_IMAGE_20261027.
const POWER_DETECTOR_REGISTRATION_TABLE_1_HIGH: U32<24> = U32::constant::<0xff0f>();

/// The word before it, whose meaning is unknown.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`).
const POWER_DETECTOR_REGISTRATION_TABLE_0: u32 = 0x0f0f_0fff;

/// The power detector's calibration field (`POWER_DETECTOR_CONTROL` bits
/// 11:4) as the registration leaves it.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init` writes
/// 0x50), the same Blobray reading as [`POWER_DETECTOR_REGISTRATION_TABLE`].
pub const POWER_DETECTOR_REGISTRATION_CALIBRATION: u8 = 0x50;

/// Opaque capture of the TX-IQ tone-control field state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxIqToneControlFields {
    selector_high: u8,
    low_reserved_clear_opaque: U32<2>,
    negated_step_or_attenuation: u8,
    tone: crate::types::PhyTone,
    txiq_mismatch_mode_opaque: U32<3>,
    middle_reserved_clear_opaque: U32<2>,
    txiq_polarity_image: U32<4>,
    high_nibble_opaque: U32<4>,
}

impl TxIqToneControlFields {
    /// Every field of the first tone path's control, from one read.
    pub fn capture<P: PhyPlacement>(bb: &BasebandRegisters<P>) -> Self {
        let control = bb.fe.read_tone_path_0_control();
        Self {
            selector_high: control.selector_high(),
            low_reserved_clear_opaque: control.bits_8_9_opaque(),
            negated_step_or_attenuation: control.negated_step_or_attenuation(),
            tone: control.tone_enable_or_arm(),
            txiq_mismatch_mode_opaque: control.bits_19_21_opaque(),
            middle_reserved_clear_opaque: control.bits_22_23_opaque(),
            txiq_polarity_image: control.txiq_polarity_image(),
            high_nibble_opaque: control.bits_28_31_opaque(),
        }
    }

    /// Store every captured field of the first tone path's control, as
    /// `phy_txiq_get_mis_pwr` restores the word.
    ///
    /// The fields cover the whole word, so the stored word is the capture.
    /// The vendor stores it without reading; this update reads the word
    /// first, a side-effect-free read of a control register.
    pub fn restore<P: PhyPlacement>(self, bb: &mut BasebandRegisters<P>) {
        bb.fe.modify_tone_path_0_control(|w| {
            w.set_selector_high(self.selector_high)
                .set_bits_8_9_opaque(self.low_reserved_clear_opaque)
                .set_negated_step_or_attenuation(self.negated_step_or_attenuation)
                .set_tone_enable_or_arm(self.tone)
                .set_bits_19_21_opaque(self.txiq_mismatch_mode_opaque)
                .set_bits_22_23_opaque(self.middle_reserved_clear_opaque)
                .set_txiq_polarity_image(self.txiq_polarity_image)
                .set_bits_28_31_opaque(self.high_nibble_opaque);
        });
    }
}

/// A ten-bit tone selector's upper eight bits.
const fn tone_selector_high(selector: u16) -> u8 {
    U32::<8>::field::<2>(selector as u32).to_u8()
}

/// The first tone path's control fields of one vendor edge.
pub(crate) struct TonePath0 {
    pub(crate) selector_high: u8,
    pub(crate) negated_step: u8,
    pub(crate) tone: crate::types::PhyTone,
    pub(crate) mismatch_mode: U32<3>,
    pub(crate) polarity: U32<4>,
}

/// One fresh-read RMW of the first tone path's control: the selector's
/// upper byte, the negated step, the enable, the mismatch mode and the
/// polarity, with both reserved lanes written zero; the high nibble keeps
/// the value read.
pub(crate) fn configure_tone_path_0<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    path: TonePath0,
) {
    bb.fe.modify_tone_path_0_control(|w| {
        w.set_selector_high(path.selector_high)
            .set_bits_8_9_opaque(U32::constant::<0>())
            .set_negated_step_or_attenuation(path.negated_step)
            .set_tone_enable_or_arm(path.tone)
            .set_bits_19_21_opaque(path.mismatch_mode)
            .set_bits_22_23_opaque(U32::constant::<0>())
            .set_txiq_polarity_image(path.polarity);
    });
}

/// Apply both fresh-read edges of complete ROM `phy_fe_txrx_reset`.
pub(crate) fn reset_frontend_txrx<P: Placement>(fedata: &mut FrontEndData<P>) {
    // SOURCE: ROM_REV0_PHY_BLOBRAY_GAPS.
    fedata.modify_word_0440_opaque(|w| {
        w.clear_tx_rx_reset_bit_25().clear_tx_rx_reset_bit_26();
    });
    // SOURCE: ROM_REV0_PHY_BLOBRAY_GAPS.
    fedata.modify_word_0440_opaque(|w| {
        w.set_tx_rx_reset_bit_25().set_tx_rx_reset_bit_26();
    });
}

/// Enable both RX- and TX-IQ correction modes through two fresh RMWs.
///
/// Complete rev0 ROM `phy_iq_corr_enable` at `0x2f82_7d8c` sets both
/// recovered mode bits in each word while preserving all coefficients.
pub fn enable_iq_correction_modes<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_correction_mode_low()
            .set_rx_iq_correction_mode_high();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_low()
            .set_tx_iq_correction_mode_high();
    });
}

/// Enter the RXIQ root correction mode: the complete pinned parent's prefix.
pub(crate) fn begin_rxiq_root_correction<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_correction_mode_low();
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_low();
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.clear_rx_iq_correction_mode_high();
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.clear_tx_iq_correction_mode_high();
    });
}

/// Leave the RXIQ root correction mode: the complete pinned parent's suffix.
pub(crate) fn end_rxiq_root_correction<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    pbus: &mut Pbus<P::Fe>,
) {
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_correction_mode_high();
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_high();
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.clear_rx_iq_correction_mode_low();
    });
    crate::radio::phy::pbus::ops::clear_rxiq_root_status_second(pbus);
}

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

/// Configure both I²C TX-rate fields and the four gain-compensation bytes.
pub fn configure_i2c_tx_rate<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
        w.set_bits_18_25_opaque(0x55);
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x2>());
    });
    restore_tx_gain_compensation(bb);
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
            oer_soc_espressif_esp32s31_pac::wifi_bb::baseband_watchdog_enable::WatchdogResetEnable::Enabled,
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

/// Apply all six ordered PA-on configuration operations.
pub fn configure_tx_pa_on<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_control(|w| {
        w.set_bits_11_20_opaque(U32::constant::<0x14>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_pa_control_0(|w| {
        w.set_bits_8_15_opaque(0x78);
    });
    bb.wifi_bb.initialize_tx_pa_table();
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.wifi_bb.modify_baseband_tx_pa_timing(|w| {
        w.set_bits_0_9_opaque(U32::constant::<0x1e>());
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_pa_control_1(|w| {
        w.set_bits_16_31_opaque(0xa0e);
    });
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_pa_control_1(|w| {
        w.set_pa_on_bt_delay(0xc8);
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

/// Complete ROM `phy_pwdet_reg_init`'s power-detector reference.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR.
const POWER_DETECTOR_INITIAL_REFERENCE: u16 = 0xaaaa;

/// Complete ROM `phy_en_pwdet`'s power-detector reference.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR.
const POWER_DETECTOR_ENABLED_REFERENCE: u16 = 0x016a;

/// Apply the five internal-MMIO stores of complete ROM `phy_pwdet_reg_init`.
pub fn initialize_power_detector_registers<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    bb.fe.write_word_0810_opaque(|w| {
        w.set_bits_0_31_opaque(POWER_DETECTOR_REGISTRATION_TABLE_0);
    });
    bb.fe
        .store_power_detector_table_1(fe::power_detector_table_1::Whole {
            bits_0_7_opaque: POWER_DETECTOR_REGISTRATION_TABLE,
            bits_8_31_opaque: POWER_DETECTOR_REGISTRATION_TABLE_1_HIGH,
        });
    bb.fe.modify_power_detector_control(|w| {
        w.set_bits_4_11_opaque(POWER_DETECTOR_REGISTRATION_CALIBRATION);
    });
    write_power_detector_reference(bb, POWER_DETECTOR_INITIAL_REFERENCE);
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.set_bits_20_22_opaque(U32::constant::<0x2>());
    });
}

/// Apply the internal-MMIO portion of complete ROM `phy_en_pwdet`.
pub fn configure_power_detector_enabled<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.clear_bit_2_opaque();
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.clear_bit_1_opaque();
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.clear_bit_3_opaque();
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_sar_control_status(|w| {
        w.set_bits_12_13_opaque(U32::constant::<0x3>());
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_sar_control_status(|w| {
        w.clear_bit_9_opaque();
    });
    write_power_detector_reference(bb, POWER_DETECTOR_ENABLED_REFERENCE);
}

/// Set the final background-control bit after PWDET enable.
pub fn enable_power_detector_background_control<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.set_bit_16_opaque();
    });
}

/// Publish the two temporary TX-DC PWDET calibration fields.
pub fn apply_txdc_power_detector_calibration<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_table_1(|w| {
        w.set_bits_0_7_opaque(0xf0);
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.set_bits_4_11_opaque(0x78);
    });
}

/// Select TX-DC SAR mode one after the initial PBus setup.
pub fn configure_txdc_power_detector_sar<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_sar_control_status(|w| {
        w.set_bits_12_13_opaque(U32::constant::<0x1>());
    });
}

/// Write the two TX-DC PWDET fields back to the registration's values
/// ([`POWER_DETECTOR_REGISTRATION_TABLE`],
/// [`POWER_DETECTOR_REGISTRATION_CALIBRATION`]) and select the final SAR
/// mode: the TX DC calibration level's take-down. Known values: nothing is
/// read first.
pub fn restore_txdc_power_detector<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    bb.fe.modify_power_detector_table_1(|w| {
        w.set_bits_0_7_opaque(POWER_DETECTOR_REGISTRATION_TABLE);
    });
    bb.fe.modify_power_detector_control(|w| {
        w.set_bits_4_11_opaque(POWER_DETECTOR_REGISTRATION_CALIBRATION);
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_sar_control_status(|w| {
        w.set_bits_12_13_opaque(U32::constant::<0x3>());
    });
}

/// Publish one zero-extended power-detector reference word.
pub fn write_power_detector_reference<P: PhyPlacement>(bb: &mut BasebandRegisters<P>, value: u16) {
    bb.fe.write_power_detector_reference(|w| {
        w.set_reference_code(value);
    });
}

/// Pulse the power-detector SAR trigger through two fresh RMW edges.
pub fn trigger_power_detector_sar<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.clear_sar_trigger();
    });
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR, S31_ESP_PACS_SVD.
    bb.fe.modify_power_detector_control(|w| {
        w.set_sar_trigger();
    });
}

/// Read the SVD-described power-detector readiness field.
pub fn power_detector_ready<P: PhyPlacement>(bb: &BasebandRegisters<P>) -> bool {
    bb.fe.read_power_detector_sar_control_status().sar_ready() == U32::constant::<0b111>()
}

/// Read the SVD-described power-detector SAR sample field: the first
/// result word's upper sample, then the three result words after it, as
/// rev0 ROM `phy_read_sar_dout` reads all four.
pub fn power_detector_sar_sample<P: PhyPlacement>(bb: &BasebandRegisters<P>) -> u16 {
    let [low, high, _, _] = bb
        .fe
        .read_power_detector_sar_result()
        .sar_sample()
        .get()
        .to_le_bytes();
    // REDUNDANT: the reads of the three result words after the first. Rev0
    // ROM `phy_read_sar_dout` (+0x10, a loop over FE +0x81c..+0x82c) reads
    // all four and stores their eight samples; its caller
    // `phy_get_tone_sar_dout_` (+0x32) consumes only the first word's upper
    // sample (Blobray `function-records`; ROM_REV0_PHY_SAR_LANE_CONSUMERS).
    // A build without them (HW_S31_REGISTRATION_MARKS_20261218) registered
    // done, and its 109 words and 63 analog registers at channel 13 lay
    // within the three runs' spread. Not known: whether reading a result
    // word clears or shifts anything (no read-clear or retention semantics
    // is recorded), other boards and temperatures, and how a pass after the
    // registration reads; so the reads stay.
    let _ = bb.fe.read_power_detector_sar_result_1();
    let _ = bb.fe.read_power_detector_sar_result_2();
    let _ = bb.fe.read_power_detector_sar_result_3();
    u16::from_le_bytes([low, high])
}

fn clear_tx_gain_compensation<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // The vendor stores zero in the whole word without reading it.
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG.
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
}

/// Apply complete pinned `phy_txgain_comp_pacfg_new(1)` as four ordered
/// fresh-read byte updates.
pub fn restore_tx_gain_compensation<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_0_7_opaque(0x0);
    });
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_8_15_opaque(0xfb);
    });
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_16_23_opaque(0x3);
    });
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_24_31_opaque(0x0);
    });
}

fn configure_tone_selectors<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    path_0: u16,
    path_1: u16,
) {
    bb.fe.modify_tone_selector_control(|w| {
        w.set_path_0_selector_low(crate::radio::phy::residue_of_four(path_0));
    });
    bb.fe.modify_tone_selector_control(|w| {
        w.set_path_1_selector_low(crate::radio::phy::residue_of_four(path_1));
    });
}

fn configure_tone_paths<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    tone: crate::types::PhyTone,
    path_0_selector: u16,
    path_0_step: u8,
) {
    configure_tone_path_0(
        bb,
        TonePath0 {
            selector_high: tone_selector_high(path_0_selector),
            negated_step: path_0_step.wrapping_neg(),
            tone,
            mismatch_mode: U32::constant::<0>(),
            polarity: U32::constant::<0>(),
        },
    );
    // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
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

/// Set digital-gain forcing before publishing both signed gain bytes.
/// Disabling retains the supplied gain values for the next calibration.
pub fn configure_forced_digital_gain<P: PhyPlacement>(
    clock: &mut ClockRegisters<P>,
    forcing: crate::types::PhyForcedDigitalGain,
    gain_0: i8,
    gain_1: i8,
) {
    clock.fe.modify_table_memory_index_source(|w| {
        w.set_force_digital_gain_enable(forcing);
    });
    clock.fe.modify_table_memory_index_source(|w| {
        w.set_forced_digital_gain_0(gain_0.cast_unsigned());
    });
    clock.fe.modify_table_memory_index_source(|w| {
        w.set_forced_digital_gain_1(gain_1.cast_unsigned());
    });
}

/// Start the calibration tone.
///
/// This preserves every fresh-read/write edge in
/// `libphy.a[phy_reg.o]::phy_start_tx_tone_step_new` and its
/// `phy_txgain_comp_pacfg_new` child.
pub fn start_calibration_tone<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    selector: u16,
    step: u8,
) {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x0>());
    });
    clear_tx_gain_compensation(bb);
    configure_tone_selectors(bb, selector, 0);
    configure_tone_paths(bb, crate::types::PhyTone::Armed, selector, step);
}

/// Stop the calibration tone, restoring TX gain.
pub fn stop_calibration_tone<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    selector: u16,
    step: u8,
) {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x0>());
    });
    clear_tx_gain_compensation(bb);
    configure_tone_selectors(bb, selector, 0);
    configure_tone_paths(bb, crate::types::PhyTone::Disarmed, selector, step);
    // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x3>());
    });
    restore_tx_gain_compensation(bb);
}

/// Program the ROM power-control tone with DAC scale and TX gain disabled.
pub fn configure_power_control_tone<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    selector: u16,
    step: u8,
) {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x0>());
    });
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_16_23_opaque(0x0);
    });
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_8_15_opaque(0x0);
    });
    clear_tx_gain_compensation(bb);
    configure_tone_selectors(bb, selector, 0);
    configure_tone_paths(bb, crate::types::PhyTone::Armed, selector, step);
}

/// The ROM power-control tone's stop up to its wait: both selectors and
/// both paths, the first path disarmed at its selector and step.
///
/// SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE: `phy_start_tx_tone_step(0, …)`
/// skips the start's prefix and writes `0x428` twice, `0x41c` and `0x420`;
/// it then waits 5 µs before [`release_power_control_tone`].
pub fn disarm_power_control_tone<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    selector: u16,
    step: u8,
) {
    configure_tone_selectors(bb, selector, 0);
    configure_tone_paths(bb, crate::types::PhyTone::Disarmed, selector, step);
}

/// The ROM power-control tone's stop after its wait: the stop control's
/// low bits set, the TX gain compensation restored, the DAC scale set.
///
/// SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE: `0x40c |= 3`, then
/// `g_phyFuns[12](1)` (the library's `phy_txgain_comp_pacfg_new(1)`), then
/// the tail jump to `phy_dac_scale_set(1)`.
pub fn release_power_control_tone<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x3>());
    });
    restore_tx_gain_compensation(bb);
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_16_23_opaque(0xff);
    });
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_8_15_opaque(0xff);
    });
}

/// The first TX-IQ mismatch-power edge.
///
/// SOURCE: ROM_REV0_PHY_TXIQ_GET_MIS_PWR. The first edge selects mismatch
/// mode five and polarity four or zero; the second writes the second-path
/// polarity eight or one.
pub fn configure_txiq_mismatch_power_first<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    polarity: TxIqMismatchPolarity,
    attenuation: u8,
    selector: u16,
) {
    configure_tone_path_0(
        bb,
        TonePath0 {
            selector_high: tone_selector_high(selector),
            negated_step: attenuation.wrapping_neg(),
            tone: crate::types::PhyTone::Armed,
            mismatch_mode: U32::constant::<5>(),
            polarity: match polarity {
                TxIqMismatchPolarity::Inverted => U32::constant::<4>(),
                TxIqMismatchPolarity::Normal => U32::constant::<0>(),
            },
        },
    );
    bb.fe.modify_tone_selector_control(|w| {
        w.set_path_0_selector_low(crate::radio::phy::residue_of_four(selector));
    });
}

/// The second TX-IQ mismatch-power edge: the second path's polarity image.
pub fn configure_txiq_mismatch_power_second<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    polarity: TxIqMismatchPolarity,
) {
    let second: U32<4> = match polarity {
        TxIqMismatchPolarity::Inverted => U32::constant::<8>(),
        TxIqMismatchPolarity::Normal => U32::constant::<1>(),
    };
    bb.fe.modify_tone_path_0_control(|w| {
        w.set_txiq_polarity_image(second);
    });
}

/// The polarity argument of ROM `phy_txiq_get_mis_pwr`: one image of each
/// edge for the vendor's zero (`Normal`) and its one (`Inverted`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxIqMismatchPolarity {
    Normal,
    Inverted,
}

/// Set or clear the shared first-path arm bit for one PWDET sample.
pub fn set_power_detector_tone<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    tone: crate::types::PhyTone,
) {
    bb.fe.modify_tone_path_0_control(|w| {
        w.set_tone_enable_or_arm(tone);
    });
}

/// Stop both tone paths and restore the two DAC-scale fields.
pub fn stop_power_detector_tone<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    stop_calibration_tone_paths(bb);
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_16_23_opaque(0xff);
    });
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_8_15_opaque(0xff);
    });
}

/// Stop both tone paths without changing their DAC-scale fields.
///
/// This is the complete pinned `libphy.a` `phy_stop_tx_tone_new` leaf.
/// The longer ROM `phy_stop_tx_tone(1)` composes this exact prefix with
/// two additional DAC-scale restores in [`stop_power_detector_tone`].
pub fn stop_calibration_tone_paths<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_tone_path_0_control(|w| {
        w.set_tone_enable_or_arm(
            oer_ip_espressif_fe_block::registers::tone_path_0_control::ToneEnableOrArm::Disarmed,
        );
    });
    // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_tone_path_1_control(|w| {
        w.clear_tone_enable_or_arm();
    });
    // SOURCE: BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bits_0_1_opaque(U32::constant::<0x3>());
    });
}

/// Enter the TX-IQ coefficient calibration register mode: the low bit set,
/// then the high bit cleared, each by its own fresh RMW.
pub fn begin_tx_iq_correction<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: libphy `phy_rfcal_txiq`'s prefix (Blobray `register-accesses
    // --function phy_rfcal_txiq`: a store of bit 13 one, then one of bit 14
    // zero, each after its own load), S31_ESP_PACS_SVD.
    // REDUNDANT: the store of the low bit, which already holds one: the front
    // end's initialization set it (`phy_fe_reg_init`) and nothing between
    // clears it (the vendor run reads 0x0000e000 before and after it). Not
    // known: whether the word's write acts beyond its value; no observable of
    // it was read, so the store stays.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_low();
    });
    // SOURCE: libphy `phy_rfcal_txiq`'s prefix, as above.
    bb.fe.modify_iq_correction_aux(|w| {
        w.clear_tx_iq_correction_mode_high();
    });
}

/// Leave the TX-IQ coefficient calibration register mode.
pub fn end_tx_iq_correction<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_RFCAL_TXIQ, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_high();
    });
}

/// Select the RX-IQ calibration mode: the low bit set, then the high bit
/// cleared, each by its own fresh RMW.
pub fn configure_rx_iq_calibration_mode<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: libphy `phy_rfcal_rxiq`'s prefix (Blobray `register-accesses
    // --function phy_rfcal_rxiq --address 0x20100438`: a store of bit 29
    // one, then one of bit 30 zero, each after its own load),
    // S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_correction_mode_low();
    });
    // REDUNDANT: the second store, the word's value written again: the RX
    // IQ root's entry (`phy_rxiq_cal_init`) left the low bit one and the
    // high bit zero, so both stores write 0xa0000000 over 0xa0000000. Not
    // known: whether the word's write acts beyond its value; no observable
    // of it was read, so the store stays.
    bb.fe.modify_iq_correction_control(|w| {
        w.clear_rx_iq_correction_mode_high();
    });
}

/// Publish one signed TX-IQ gain coefficient using the ROM saturation.
pub fn set_tx_iq_gain_coefficient<P: PhyPlacement>(bb: &mut BasebandRegisters<P>, coefficient: i8) {
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_gain_coefficient_saturated(coefficient);
    });
}

/// Publish one signed TX-IQ phase coefficient using the ROM saturation.
pub fn set_tx_iq_phase_coefficient<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    coefficient: i8,
) {
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_phase_coefficient_saturated(coefficient);
    });
}

/// Publish one signed RX-IQ gain coefficient using the ROM truncation.
pub fn set_rx_iq_gain_coefficient<P: PhyPlacement>(bb: &mut BasebandRegisters<P>, coefficient: i8) {
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_gain_coefficient_low_bits(coefficient);
    });
}

/// Publish one signed RX-IQ phase coefficient using the ROM truncation.
pub fn set_rx_iq_phase_coefficient<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    coefficient: i8,
) {
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_phase_coefficient_low_bits(coefficient);
    });
}

/// Trigger one TX-DC comparator measurement using three fresh RMW edges.
pub fn trigger_tx_dc_measurement<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_dc_measurement_control_status(|w| {
        w.set_measurement_enable();
    });
    // SOURCE: ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_dc_measurement_control_status(|w| {
        w.clear_measurement_start();
    });
    // SOURCE: ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_dc_measurement_control_status(|w| {
        w.set_measurement_start();
    });
}

/// Sample the TX-DC ready bit exactly once.
pub fn tx_dc_measurement_is_ready<P: PhyPlacement>(bb: &BasebandRegisters<P>) -> bool {
    bb.fe
        .read_tx_dc_measurement_control_status()
        .measurement_ready()
}

/// Preserve the complete ROM's independent I and Q comparator reads.
pub fn sample_tx_dc_comparators<P: PhyPlacement>(bb: &BasebandRegisters<P>) -> [bool; 2] {
    [
        bb.fe
            .read_tx_dc_measurement_control_status()
            .i_comparator_high(),
        bb.fe
            .read_tx_dc_measurement_control_status()
            .q_comparator_high(),
    ]
}

/// Clear TX-DC enable and start through two fresh RMW edges.
pub fn clear_tx_dc_measurement<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_dc_measurement_control_status(|w| {
        w.clear_measurement_enable();
    });
    // SOURCE: ROM_REV0_PHY_TXDC_CAL, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_dc_measurement_control_status(|w| {
        w.clear_measurement_start();
    });
}

/// Publish the two-register suffix of complete ROM `phy_adc_rate_set`.
///
/// The ROM body at `0x2f82_a6d2`, size `0x4a`, uses two fresh reads to
/// publish the selected rate into the two recovered bits: one for the high
/// rate, zero for the low.
pub fn configure_adc_rate<P: PhyPlacement>(bb: &mut BasebandRegisters<P>, rate: PhyAdcRate) {
    let high = matches!(rate, PhyAdcRate::High);
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_1_opaque(if high {
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit1Opaque::High
        } else {
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit1Opaque::Low
        });
    });
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_0_opaque(if high {
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit0Opaque::High
        } else {
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit0Opaque::Low
        });
    });
}

/// Apply the four front-end initialization edges before table-memory setup.
///
/// This is the exact prefix of complete rev0 ROM `phy_fe_reg_init` at
/// `0x2f82_7740`, size `0xf6`. The table-memory edge remains between this
/// operation and [`initialize_front_end_suffix`].
pub(crate) fn initialize_front_end_prefix<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    pbus: &mut Pbus<P::Fe>,
) {
    crate::radio::phy::pbus::ops::initialize_front_end(pbus);
    // SOURCE: BLOB_LIBPHY_PHY_FE_REG_UPDATE, ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_word_0c08_opaque(|w| {
        w.set_bit_25_opaque();
    });
    // SOURCE: BLOB_LIBPHY_PHY_FE_REG_UPDATE, ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_word_0c08_opaque(|w| {
        w.set_bit_26_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_clear_control(|w| {
        w.clear_bit_8_opaque();
    });
}

/// Apply the twelve front-end initialization edges after table-memory setup.
///
/// Complete rev0 ROM `phy_fe_reg_init` performs every update below using
/// a fresh read. Repeated sets are retained because intermediate device
/// states are observable hardware behavior.
pub fn initialize_front_end_suffix<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_and_tone_stop_control(|w| {
        w.set_bit_2_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_rx_iq_correction_mode_low()
            .set_rx_iq_correction_mode_high();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_tx_iq_correction_mode_low()
            .set_tx_iq_correction_mode_high();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_front_end_clear_control(|w| {
        w.clear_bit_11_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_1_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit1Opaque::High,
        );
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_0_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit0Opaque::High,
        );
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_tx_pa_control_0(|w| {
        w.set_bits_0_7_opaque(0x4);
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_0_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit0Opaque::High,
        );
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_1_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit1Opaque::High,
        );
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_control(|w| {
        w.set_bit_31_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_iq_correction_aux(|w| {
        w.set_bit_15_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    bb.fe.modify_word_0c20_opaque(|w| {
        w.set_bits_0_7_opaque(0x57);
    });
}

/// The complete ROM `phy_fe_reg_update`, which the vendor's firmware runs in
/// place of libphy's function of that name: three fresh-read RMW edges, then
/// `phy_dac_scale_set(1)`, whose two edges the library's has not.
///
/// SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
pub fn update_front_end<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    // SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
    bb.fe.modify_word_0c08_opaque(|w| {
        w.set_bit_25_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
    bb.fe.modify_word_0c08_opaque(|w| {
        w.set_bit_26_opaque();
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
    bb.fe.modify_adc_rate_and_front_end_control(|w| {
        w.set_bit_0_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit0Opaque::High,
        )
        .set_bit_1_opaque(
            oer_ip_espressif_fe_block::registers::adc_rate_and_front_end_control::Bit1Opaque::High,
        );
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_16_23_opaque(0xff);
    });
    // SOURCE: ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
    bb.fe.modify_dac_scale_control(|w| {
        w.set_bits_8_15_opaque(0xff);
    });
}

/// Select the direct-register prefix or cleanup state of RX-gain DC
/// calibration.
///
/// Complete rev0 ROM `phy_set_rx_gain_cal_dc` at `0x2f82_9858`, size
/// `0x206`, sets bits 6:5 to `0b11` before entering the bounded
/// calibration graph and clears them to `0b00` in its common cleanup.
/// The field's narrower electrical meaning is not independently proved.
pub fn set_rx_gain_dc_calibration<P: PhyPlacement>(
    bb: &mut BasebandRegisters<P>,
    calibration: crate::types::PhyRxGainDcCalibration,
) {
    bb.fe.modify_rx_gain_dc_control(|w| {
        w.set_bits_5_6_opaque(calibration.into());
    });
}

#[cfg(test)]
mod tests;
