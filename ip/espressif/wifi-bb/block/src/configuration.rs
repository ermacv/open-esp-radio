//! The baseband's configuration: the tracking of the transmitter's power, the watchdog, the automatic
//! noise floor, the power amplifier's switching on and the initialization.
//!
//! Each operation keeps the complete ROM's or library's order of fresh-read updates.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::{Configuration, tx_power_track_control_0::TrackEnable};

/// The image of channel 14's field that `phy_chan14_mic_cfg_new` writes at
/// a channel switch: one for channel 14, another for every other channel.
/// Cited configuration: what the field does is not established.
///
/// SOURCE(esp32s31): pinned `libphy.a`, `phy_chan14_mic_cfg_new`: for channel 14 it
/// stores `(word & 0xffff9fff) | 0x2000` to `+0x400` (bits 14:13 =
/// 1); for any other channel `word | 0x6000` (bits 14:13 = 3). Its caller
/// `phy_chip_set_chan` runs it only with `phy_param[38]` set
/// (BLOB_LIBPHY_CHANNEL_14_BRANCH_20261212).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel14Field {
    /// Channel 14: bits 14:13 = 1.
    Channel14,
    /// Any other channel: bits 14:13 = 3, as `phy_bb_reg_init` leaves them.
    OtherChannel,
}

impl<P: Placement> Configuration<P> {
    /// Configure all fourteen ordered TX-power tracking RMW edges.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG.
    pub fn configure_tx_power_tracking(&mut self, tracking: TrackEnable) {
        self.modify_tx_power_track_control_0(|w| {
            w.set_track_enable(tracking);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_0(|w| {
            w.set_bits_1_4_opaque(U32::constant::<0x0>());
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_0(|w| {
            w.set_bits_5_9_opaque(U32::constant::<0x1f>());
        });

        // The complete body clears the adjacent bits through separate reads.
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_1(|w| {
            w.clear_bit_0_opaque();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_1(|w| {
            w.clear_bit_1_opaque();
        });

        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_3(|w| {
            w.set_bits_8_15_opaque(0x79);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_3(|w| {
            w.set_bits_0_7_opaque(0x83);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_2(|w| {
            w.set_bits_24_31_opaque(0x8d);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_2(|w| {
            w.set_bits_16_23_opaque(0x96);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_2(|w| {
            w.set_bits_8_15_opaque(0xa0);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_2(|w| {
            w.set_bits_0_7_opaque(0xb1);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_1(|w| {
            w.set_bits_23_30_opaque(0xbe);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_1(|w| {
            w.set_bits_15_22_opaque(0xd2);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG, S31_ESP_PACS_SVD.
        self.modify_tx_power_track_control_1(|w| {
            w.set_bits_7_14_opaque(0xe6);
        });
    }

    /// Configure the baseband watchdog and enable its hardware BB reset action.
    /// The interrupt gate is preserved. Hardware resets BB on timeout; the reset
    /// extent is not measured. SOURCE(esp32s31): ROM_REV0_BB_WATCHDOG_LANES_20261026.
    pub fn configure_watchdog(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_watchdog_control(|w| {
            w.set_search_limit(0xaa).set_search_check_enable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_watchdog_enable(|w| {
            w.set_watchdog_reset_enable(
                crate::registers::baseband_watchdog_enable::WatchdogResetEnable::Enabled,
            );
        });
    }

    /// Take back what [`Self::configure_watchdog`] sets: no timeout resets the baseband any more, and no
    /// search is watched. The limit stays, a setting that nothing compares with.
    ///
    /// The vendor's libraries have no caller for either: the ROM's `phy_bb_wdt_rst_enable` is the first
    /// (SOURCE(esp32s31): ROM_REV0_BB_WATCHDOG_LANES_20261026).
    pub fn disarm_watchdog(&mut self) {
        self.modify_baseband_watchdog_enable(|w| {
            w.set_watchdog_reset_enable(
                crate::registers::baseband_watchdog_enable::WatchdogResetEnable::Disabled,
            );
        });
        self.modify_baseband_watchdog_control(|w| {
            w.clear_search_check_enable();
        });
    }

    /// Enable all four recovered automatic noise-floor controls.
    pub fn configure_noise_floor_auto(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_noise_floor_control(|w| {
            w.set_measure_enable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_noise_floor_control(|w| {
            w.set_measure_repeat();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_noise_floor_enable_0(|w| {
            w.set_bit_0_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_noise_floor_enable_1(|w| {
            w.set_bit_0_opaque();
        });
    }

    /// The first of the PA-on configuration's operations: the baseband's control. The front end's
    /// first write follows it.
    pub fn configure_tx_pa_on_control(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_tx_pa_control(|w| {
            w.set_bits_11_20_opaque(U32::constant::<0x14>());
        });
    }

    /// The PA-on configuration's table and its timing, between the front end's writes.
    pub fn configure_tx_pa_on_table(&mut self) {
        self.write_word_0c6c_opaque(|w| {
            w.set_bits_0_31_opaque(0x0661_a45f);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_tx_pa_timing(|w| {
            w.set_bits_0_9_opaque(U32::constant::<0x1e>());
        });
    }

    /// Channel 14's field of `+0x400` (`phy_chan14_mic_cfg_new`'s word), one read-modify-write.
    ///
    /// SOURCE(esp32s31): [`Channel14Field`].
    pub fn configure_channel_14_field(&mut self, field: Channel14Field) {
        let image = match field {
            Channel14Field::Channel14 => U32::constant::<0x1>(),
            Channel14Field::OtherChannel => U32::constant::<0x3>(),
        };
        self.modify_word_0400_opaque(|w| {
            w.set_tx_11b_filter_select(image);
        });
    }

    /// Apply the local prefix of complete rev0 ROM `phy_bb_reg_init`.
    pub fn initialize_baseband_prefix(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0400_opaque(|w| {
            w.set_tx_11b_filter_select(U32::constant::<0x3>());
        });
    }

    /// Apply the twelve local middle edges of complete `phy_bb_reg_init`.
    pub fn initialize_baseband_middle(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0808_opaque(|w| {
            w.set_bits_7_13_opaque(U32::constant::<0x60>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_08dc_opaque(|w| {
            w.set_bits_7_13_opaque(U32::constant::<0x2>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_08e4_opaque(|w| {
            w.clear_bit_22_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_tx_pa_timing(|w| {
            w.set_bits_12_19_opaque(0x0);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_090c_opaque(|w| {
            w.clear_bit_11_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0ca8_opaque(|w| {
            w.set_bit_20_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0980_opaque(|w| {
            w.clear_bit_25_opaque();
        });

        // Complete ROM updates the adjacent mode bits through separate reads.
        // SOURCE(esp32s31): ROM_REV0_PHY_CBW_FEATURE_WATCHDOG, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0890_opaque(|w| {
            w.clear_he_ru26_good_response_disable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_CBW_FEATURE_WATCHDOG, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0890_opaque(|w| {
            w.set_he_ru26_good_response_enable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0a28_opaque(|w| {
            w.clear_bit_22_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0cd0_opaque(|w| {
            w.set_bit_0_opaque()
                .set_bit_1_opaque()
                .set_bit_2_opaque()
                .set_bit_3_opaque()
                .set_bits_16_19_opaque(U32::constant::<0xf>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_baseband_tx_pa_control(|w| {
            w.set_bit_9_opaque();
        });
    }

    /// Apply the five local tail edges of complete `phy_bb_reg_init`.
    pub fn initialize_baseband_tail(&mut self) {
        // Complete ROM clears bits 7:6 and bit 8 through separate reads.
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_043c_opaque(|w| {
            w.set_bits_6_7_opaque(U32::constant::<0x0>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_043c_opaque(|w| {
            w.clear_bit_8_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0428_opaque(|w| {
            w.set_bit_14_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0428_opaque(|w| {
            w.set_bits_8_13_opaque(U32::constant::<0x15>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_word_0cd0_opaque(|w| {
            w.set_bit_0_opaque()
                .set_bit_1_opaque()
                .set_bit_2_opaque()
                .set_bit_3_opaque()
                .set_bits_16_19_opaque(U32::constant::<0xf>());
        });
    }
}
