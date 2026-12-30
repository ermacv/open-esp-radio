//! The front end's own settings: its initialization and update, the converter's rate, the power
//! amplifier's times and the reset of its two directions.

use oer_portable_machine_mmio::Placement;

use crate::registers::dictionaries::IqCoefficientSource;
use crate::registers::{
    Baseband, FrontEndData,
    adc_rate_and_front_end_control::{Bit0Opaque, Bit1Opaque},
    rx_gain_dc_control::Bits5_6Opaque,
};

/// One of the two rates of the receiver's converter that the complete ROM selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdcRate {
    Low,
    High,
}

impl<P: Placement> Baseband<P> {
    /// Publish the two-register suffix of complete ROM `phy_adc_rate_set`.
    ///
    /// The ROM body at `0x2f82_a6d2`, size `0x4a`, uses two fresh reads to
    /// publish the selected rate into the two recovered bits: one for the high
    /// rate, zero for the low.
    pub fn configure_adc_rate(&mut self, rate: AdcRate) {
        let high = matches!(rate, AdcRate::High);
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_1_opaque(if high {
                Bit1Opaque::High
            } else {
                Bit1Opaque::Low
            });
        });
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_0_opaque(if high {
                Bit0Opaque::High
            } else {
                Bit0Opaque::Low
            });
        });
    }

    /// Apply the three of the front end's initialization that follow PBUS's own
    /// ([`crate::registers::Pbus`]'s `initialize_front_end`), before table-memory setup.
    ///
    /// This is the exact prefix of complete rev0 ROM `phy_fe_reg_init` at
    /// `0x2f82_7740`, size `0xf6`. The table-memory edge remains between this
    /// operation and [`Self::initialize_front_end_suffix`].
    pub fn initialize_front_end_prefix(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_FE_REG_UPDATE, ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_25_opaque();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_FE_REG_UPDATE, ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_26_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_front_end_clear_control(|w| {
            w.clear_bit_8_opaque();
        });
    }

    /// Apply the twelve front-end initialization edges after table-memory setup.
    ///
    /// Complete rev0 ROM `phy_fe_reg_init` performs every update below using
    /// a fresh read. Repeated sets are retained because intermediate device
    /// states are observable hardware behavior.
    pub fn initialize_front_end_suffix(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bit_2_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_enable()
                .set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_enable()
                .set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_front_end_clear_control(|w| {
            w.clear_bit_11_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_1_opaque(Bit1Opaque::High);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_0_opaque(Bit0Opaque::High);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_tx_pa_control_0(|w| {
            w.set_bits_0_7_opaque(0x4);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_0_opaque(Bit0Opaque::High);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_1_opaque(Bit1Opaque::High);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_bit_31_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_bit_15_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_word_0c20_opaque(|w| {
            w.set_bits_0_7_opaque(0x57);
        });
    }

    /// Measure branch.
    pub fn update_front_end_without_scale(&mut self) -> [u8; 2] {
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_25_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_26_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_0_opaque(Bit0Opaque::High)
                .set_bit_1_opaque(Bit1Opaque::High);
        });
        // As a reset leaves it, whatever the last registration wrote.
        let mut found = [0; 2];
        self.modify_dac_scale_control(|w| {
            found = [w.bits_8_15_opaque(), w.bits_16_23_opaque()];
            w.set_bits_16_23_opaque(0).set_bits_8_15_opaque(0);
        });
        found
    }

    /// The complete ROM `phy_fe_reg_update`, which the vendor's firmware runs in
    /// place of libphy's function of that name: three fresh-read RMW edges, then
    /// `phy_dac_scale_set(1)`, whose two edges the library's has not.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
    pub fn update_front_end(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_25_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_word_0c08_opaque(|w| {
            w.set_bit_26_opaque();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, S31_ESP_PACS_SVD.
        self.modify_adc_rate_and_front_end_control(|w| {
            w.set_bit_0_opaque(Bit0Opaque::High)
                .set_bit_1_opaque(Bit1Opaque::High);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
        self.modify_dac_scale_control(|w| {
            w.set_bits_16_23_opaque(0xff);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_UPDATE, ROM_REV0_PHY_DAC_SCALE_SET.
        self.modify_dac_scale_control(|w| {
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
    pub fn set_rx_gain_dc_calibration(&mut self, calibration: Bits5_6Opaque) {
        self.modify_rx_gain_dc_control(|w| {
            w.set_bits_5_6_opaque(calibration.into());
        });
    }

    /// The first of the front end's three writes in rev0 ROM `phy_tx_paon_set`; the baseband's
    /// table and timing stand before the other two ([`Self::configure_tx_pa_on_delays`]).
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    pub fn configure_tx_pa_on(&mut self) {
        self.modify_tx_pa_control_0(|w| {
            w.set_bits_8_15_opaque(0x78);
        });
    }

    /// The front end's last two writes in rev0 ROM `phy_tx_paon_set`.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION, S31_ESP_PACS_SVD.
    pub fn configure_tx_pa_on_delays(&mut self) {
        self.modify_tx_pa_control_1(|w| {
            w.set_bits_16_31_opaque(0xa0e);
        });
        self.modify_tx_pa_control_1(|w| {
            w.set_pa_on_bt_delay(0xc8);
        });
    }
}

impl<P: Placement> FrontEndData<P> {
    /// Apply both fresh-read edges of complete ROM `phy_fe_txrx_reset`.
    pub fn reset_frontend_txrx(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_BLOBRAY_GAPS.
        self.modify_word_0440_opaque(|w| {
            w.clear_tx_rx_reset_bit_25().clear_tx_rx_reset_bit_26();
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_BLOBRAY_GAPS.
        self.modify_word_0440_opaque(|w| {
            w.set_tx_rx_reset_bit_25().set_tx_rx_reset_bit_26();
        });
    }
}
