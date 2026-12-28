//! The receiver's automatic gain control: the words of the baseband's main block. Those of the receive
//! block are [`crate::receiver_agc`]'s.
//!
//! Each operation keeps the vendor body's order of fresh-read updates and of the words that it stores
//! whole, without a read.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::Agc;

/// An index of a table of the receive gain, as the gain control's fields hold one: seven bits.
pub type GainIndex = Index<128>;

/// The saturation's gain as `phy_reg_init` writes it.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
const INITIAL_SATURATION_GAIN: u32 = 0x0008_1825;

/// The saturation's gain as `phy_reg_update_new` leaves it.
///
/// SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW.
const POST_INITIALIZATION_SATURATION_GAIN: u32 = 0x0818_212d;

/// The last index that `phy_set_rx_gain_table` lets the gain control begin with.
///
/// SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
const LAST_INITIAL_GAIN: GainIndex = Index::constant::<0x4c>();

impl<P: Placement> Agc<P> {
    /// Apply complete rev0 ROM `phy_disable_agc`.
    pub fn disable(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_antenna_control(|w| {
            w.set_agc_disable();
        });
    }

    /// Apply complete rev0 ROM `phy_enable_agc`.
    pub fn enable(&mut self) {
        use crate::registers::agc_shared_control::ForcedGainEnable;
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_antenna_control(|w| {
            w.clear_agc_disable();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(ForcedGainEnable::Enabled);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(ForcedGainEnable::Disabled);
        });
    }

    /// Publish both complete pinned RX-compensation fields in order.
    pub fn configure_rx_compensation(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_rx_compensation(0xed);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_rx_compensation_high_control(|w| {
            w.set_rx_compensation(0xed);
        });
    }

    /// Pulse the DC-memory clear field through two fresh RMWs.
    pub fn clear_dc_memory(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_DC_MEM_CLR, S31_ESP_PACS_SVD.
        self.modify_dc_memory_control(|w| {
            w.set_bit_20_opaque();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_DC_MEM_CLR, S31_ESP_PACS_SVD.
        self.modify_dc_memory_control(|w| {
            w.clear_bit_20_opaque();
        });
    }

    /// Apply the two MMIO edges after the PBus work-mode 1 µs delay.
    pub fn configure_pbus_work_mode_pulse(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_index(0x32);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(
                crate::registers::agc_shared_control::ForcedGainEnable::Enabled,
            );
        });
    }

    /// Clear the PBus work-mode pulse after the caller-owned 2 µs delay.
    pub fn clear_pbus_work_mode_pulse(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_PBUS, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(
                crate::registers::agc_shared_control::ForcedGainEnable::Disabled,
            );
        });
    }

    /// The baseband's first four of the ten fresh-read updates of complete `phy_agc_reg_init`: its
    /// limits. The front end's two parameters follow them.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC. The first two limits take the index before `last`,
    /// the gain index `last` itself, each seven bits; of the first index the one before is the last
    /// that seven bits hold.
    pub fn initialize_limits(&mut self, last: GainIndex) {
        let limit = U32::from(last.retreat());
        self.modify_rx_gain_limit_control(|w| {
            w.set_initial_gain_index(limit);
        });
        self.modify_agc_gain_limit_low(|w| {
            w.set_initial_gain_index(limit);
        });
        self.modify_agc_shared_control(|w| {
            w.set_wifi_max_gain_index(U32::from(last));
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.set_bits_0_18_opaque(U32::constant::<0xbb8>());
        });
    }

    /// The baseband's last four updates of complete `phy_agc_reg_init`, after the front end's two.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
    pub fn initialize_forced_gain(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_index(0x32);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(
                crate::registers::agc_shared_control::ForcedGainEnable::Enabled,
            );
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_shared_control(|w| {
            w.set_forced_gain_enable(
                crate::registers::agc_shared_control::ForcedGainEnable::Disabled,
            );
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_init_high_control(|w| {
            w.set_bits_24_31_opaque(0xd2);
        });
    }

    /// Apply all three fresh-read antenna initialization updates.
    pub fn configure_antenna(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
        self.modify_antenna_control_0(|w| {
            w.set_bits_2_10_opaque(U32::constant::<0x0>())
                .clear_rx_antenna_auto()
                .clear_bit_0_opaque()
                .clear_bit_12_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
        self.modify_agc_antenna_control(|w| {
            w.set_bits_11_17_opaque(U32::constant::<0x34>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_ANT_INIT, S31_ESP_PACS_SVD.
        self.modify_antenna_control_2(|w| {
            w.set_bits_8_15_opaque(0x1e).set_bits_24_31_opaque(0x1e);
        });
    }

    /// Apply the enabling branch of complete rev0 ROM `phy_rfrx_sat_rst`, its
    /// branch for a nonzero argument.
    pub fn enable_rf_rx_saturation(&mut self) {
        self.write_rf_rx_saturation_config(|w| {
            w.set_value(0x0404);
        });

        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.set_bit_19_opaque()
                .set_bit_24_opaque()
                .set_bit_28_opaque()
                .set_bits_30_31_opaque(U32::constant::<0x3>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.set_bits_0_18_opaque(U32::constant::<0x800>());
        });
    }

    /// Set bit 26 of the saturation control, its other bits kept: the baseband
    /// initialization's own write before its saturation check.
    ///
    /// SOURCE(esp32s31): pinned libphy `phy_bb_init` +0xf6..+0x104 (Blobray
    /// `function-records`, pin `esp32s31/libphy`): `lw [0x2010705c]`, `or
    /// 0x4000000`, `sw`, after `phy_rx_table_init` and before
    /// `phy_rfrx_sat_rst(0)`.
    pub fn set_saturation_bit_26(&mut self) {
        self.modify_agc_saturation_control(|w| {
            w.set_bit_26_opaque();
        });
    }

    /// Apply the disabling branch of complete rev0 ROM `phy_rfrx_sat_rst`, its
    /// branch for the argument 0.
    pub fn disable_rf_rx_saturation(&mut self) {
        self.write_rf_rx_saturation_config(|w| {
            w.set_value(0x0404);
        });

        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.clear_bit_19_opaque()
                .clear_bit_24_opaque()
                .clear_bit_28_opaque()
                .set_bits_30_31_opaque(U32::constant::<0x0>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.set_bits_0_18_opaque(U32::constant::<0x400>());
        });
    }

    /// Publish both final limits of complete pinned `phy_set_rx_gain_table`, of a table whose last
    /// index is `last`, by a fresh read-modify-write each: the greatest index is `last`, the initial
    /// one `last` too, but at most [`LAST_INITIAL_GAIN`].
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
    pub fn configure_rx_gain_limits(&mut self, last: GainIndex) {
        self.modify_agc_shared_control(|w| {
            w.set_wifi_max_gain_index(U32::from(last));
        });
        let initial = if last.get() < LAST_INITIAL_GAIN.get() {
            last
        } else {
            LAST_INITIAL_GAIN
        };
        self.modify_rx_gain_limit_control(|w| {
            w.set_initial_gain_index(U32::from(initial));
        });
    }

    /// The saturation's gain as complete rev0 ROM `phy_reg_init` writes it.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
    pub fn initialize_saturation_gain(&mut self) {
        self.set_saturation_gain(INITIAL_SATURATION_GAIN);
    }

    /// Publish one saturation-gain word to both recovered destinations.
    fn set_saturation_gain(&mut self, word: u32) {
        self.write_saturation_gain_low(|w| {
            w.set_value(word);
        });
        self.write_saturation_gain_high(|w| {
            w.set_value(word);
        });
    }

    /// Apply `phy_reg_update_new` while preserving the independently owned FTM
    /// mode.
    pub fn update_post_initialization(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
        self.modify_agc_saturation_control(|w| {
            w.set_bit_26_opaque();
        });
        self.set_saturation_gain(POST_INITIALIZATION_SATURATION_GAIN);
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
        self.modify_rx_11b_window_control(|w| {
            w.set_bits_0_8_opaque(U32::constant::<0x1c0>());
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
        self.modify_post_init_rx_control(|w| {
            w.set_bits_0_6_opaque(U32::constant::<0x17>());
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_REG_UPDATE_NEW, S31_ESP_PACS_SVD.
        self.modify_post_init_rx_control(|w| {
            w.set_bits_7_13_opaque(U32::constant::<0x17>());
        });
    }
}
