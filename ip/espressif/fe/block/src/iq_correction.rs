//! The correction of I and Q: its modes, for each direction, and its coefficients.

use oer_portable_machine_mmio::Placement;

use crate::registers::Baseband;

impl<P: Placement> Baseband<P> {
    /// Enable both RX- and TX-IQ correction modes through two fresh RMWs.
    ///
    /// Complete rev0 ROM `phy_iq_corr_enable` at `0x2f82_7d8c` sets both
    /// recovered mode bits in each word while preserving all coefficients.
    pub fn enable_iq_correction_modes(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_mode_low()
                .set_rx_iq_correction_mode_high();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_mode_low()
                .set_tx_iq_correction_mode_high();
        });
    }

    /// Enter the RXIQ root correction mode: the complete pinned parent's prefix.
    pub fn begin_rxiq_root_correction(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_mode_low();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_mode_low();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.clear_rx_iq_correction_mode_high();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.clear_tx_iq_correction_mode_high();
        });
    }

    /// Leave the RXIQ root correction mode: the complete pinned parent's
    /// suffix, all but its last write, which is PBUS's ([`crate::registers::Pbus`]'s
    /// `clear_rxiq_root_status_second`).
    pub fn end_rxiq_root_correction(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_mode_high();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_mode_high();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.clear_rx_iq_correction_mode_low();
        });
    }

    /// Enter the TX-IQ coefficient calibration register mode: the low bit set,
    /// then the high bit cleared, each by its own fresh RMW.
    pub fn begin_tx_iq_correction(&mut self) {
        // SOURCE(esp32s31): libphy `phy_rfcal_txiq`'s prefix (Blobray `register-accesses
        // --function phy_rfcal_txiq`: a store of bit 13 one, then one of bit 14
        // zero, each after its own load), S31_ESP_PACS_SVD.
        // REDUNDANT: the store of the low bit, which already holds one: the front
        // end's initialization set it (`phy_fe_reg_init`) and nothing between
        // clears it (the vendor run reads 0x0000e000 before and after it). Not
        // known: whether the word's write acts beyond its value; no observable of
        // it was read, so the store stays.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_mode_low();
        });
        // SOURCE(esp32s31): libphy `phy_rfcal_txiq`'s prefix, as above.
        self.modify_iq_correction_aux(|w| {
            w.clear_tx_iq_correction_mode_high();
        });
    }

    /// Leave the TX-IQ coefficient calibration register mode.
    pub fn end_tx_iq_correction(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_RFCAL_TXIQ, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_mode_high();
        });
    }

    /// Select the RX-IQ calibration mode: the low bit set, then the high bit
    /// cleared, each by its own fresh RMW.
    pub fn configure_rx_iq_calibration_mode(&mut self) {
        // SOURCE(esp32s31): libphy `phy_rfcal_rxiq`'s prefix (Blobray `register-accesses
        // --function phy_rfcal_rxiq --address 0x20100438`: a store of bit 29
        // one, then one of bit 30 zero, each after its own load),
        // S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_mode_low();
        });
        // REDUNDANT: the second store, the word's value written again: the RX
        // IQ root's entry (`phy_rxiq_cal_init`) left the low bit one and the
        // high bit zero, so both stores write 0xa0000000 over 0xa0000000. Not
        // known: whether the word's write acts beyond its value; no observable
        // of it was read, so the store stays.
        self.modify_iq_correction_control(|w| {
            w.clear_rx_iq_correction_mode_high();
        });
    }

    /// Publish one signed TX-IQ gain coefficient using the ROM saturation.
    pub fn set_tx_iq_gain_coefficient(&mut self, coefficient: i8) {
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_gain_coefficient_saturated(coefficient);
        });
    }

    /// Publish one signed TX-IQ phase coefficient using the ROM saturation.
    pub fn set_tx_iq_phase_coefficient(&mut self, coefficient: i8) {
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_phase_coefficient_saturated(coefficient);
        });
    }

    /// Publish one signed RX-IQ gain coefficient using the ROM truncation.
    pub fn set_rx_iq_gain_coefficient(&mut self, coefficient: i8) {
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_gain_coefficient_low_bits(coefficient);
        });
    }

    /// Publish one signed RX-IQ phase coefficient using the ROM truncation.
    pub fn set_rx_iq_phase_coefficient(&mut self, coefficient: i8) {
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_phase_coefficient_low_bits(coefficient);
        });
    }
}
