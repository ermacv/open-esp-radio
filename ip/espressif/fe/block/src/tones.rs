//! The tones that the transmitter's calibrations send: their two paths, the digital scale beside
//! them and the transmitter's gain compensation.
//!
//! A tone's start and stop are the caller's to bracket, and the wait inside the ROM's stop is the
//! caller's too.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::{
    Baseband, tone_path_0_control::ToneEnableOrArm as ToneArm, tone_path_1_control,
    tx_gain_compensation,
};

/// A tone's selector: ten bits, of which a path's control holds the upper eight and the selectors'
/// word the lower two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selector(U32<10>);

impl Selector {
    /// The second path's in every start and stop.
    const ZERO: Self = Self(U32::constant::<0>());

    pub const fn new(selector: U32<10>) -> Self {
        Self(selector)
    }

    /// Its lower two bits and its upper eight.
    const fn fields(self) -> (U32<2>, U32<8>) {
        self.0.split::<2, 8>()
    }
}

/// The attenuation of a tone, in quarters of a decibel; its path takes it negated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attenuation(i8);

impl Attenuation {
    pub const fn from_quarters(quarters: i8) -> Self {
        Self(quarters)
    }

    /// The byte that the path's field holds.
    const fn negated(self) -> u8 {
        self.0.wrapping_neg().cast_unsigned()
    }
}

/// The first tone path's control word as it was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToneControl {
    selector_high: u8,
    selector_top: U32<2>,
    negated_step_or_attenuation: u8,
    tone: ToneArm,
    txiq_mismatch_mode_opaque: U32<3>,
    middle_reserved_clear_opaque: U32<2>,
    txiq_polarity_image: U32<4>,
    high_nibble_opaque: U32<4>,
}

/// The polarity argument of ROM `phy_txiq_get_mis_pwr`: one image of each
/// edge for the vendor's zero (`Normal`) and its one (`Inverted`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxIqMismatchPolarity {
    Normal,
    Inverted,
}

/// The first tone path's control fields of one vendor edge.
struct FirstPath {
    selector: Selector,
    attenuation: Attenuation,
    tone: ToneArm,
    mismatch_mode: U32<3>,
    polarity: U32<4>,
}

impl<P: Placement> Baseband<P> {
    /// Every field of the first tone path's control, from one read: what the calibration of the
    /// transmitter's I and Q sets out from, which [`Self::write_back_tone_control`] undoes.
    ///
    /// SOURCE(esp32s31): rev0 ROM `phy_rfcal_txiq` (0x2f82_b1de) loads the word at +0x72
    /// and stores it back at +0xca.
    pub fn read_tone_control(&self) -> ToneControl {
        let control = self.read_tone_path_0_control();
        ToneControl {
            selector_high: control.selector_high(),
            selector_top: control.selector_top(),
            negated_step_or_attenuation: control.negated_step_or_attenuation(),
            tone: control.tone_enable_or_arm(),
            txiq_mismatch_mode_opaque: control.bits_19_21_opaque(),
            middle_reserved_clear_opaque: control.bits_22_23_opaque(),
            txiq_polarity_image: control.txiq_polarity_image(),
            high_nibble_opaque: control.bits_28_31_opaque(),
        }
    }

    /// Stores every field of the first tone path's control, as `phy_txiq_get_mis_pwr` restores the
    /// word.
    ///
    /// The fields cover the whole word, so the stored word is the one that was read.
    /// The vendor stores it without reading; this update reads the word
    /// first, a side-effect-free read of a control register.
    pub fn write_back_tone_control(&mut self, control: ToneControl) {
        self.modify_tone_path_0_control(|w| {
            w.set_selector_high(control.selector_high)
                .set_selector_top(control.selector_top)
                .set_negated_step_or_attenuation(control.negated_step_or_attenuation)
                .set_tone_enable_or_arm(control.tone)
                .set_bits_19_21_opaque(control.txiq_mismatch_mode_opaque)
                .set_bits_22_23_opaque(control.middle_reserved_clear_opaque)
                .set_txiq_polarity_image(control.txiq_polarity_image)
                .set_bits_28_31_opaque(control.high_nibble_opaque);
        });
    }

    /// One fresh-read RMW of the first tone path's control: the selector's
    /// upper byte, the negated step, the enable, the mismatch mode and the
    /// polarity, with both reserved lanes written zero; the high nibble keeps
    /// the value read.
    fn configure_tone_path_0(&mut self, path: FirstPath) {
        self.modify_tone_path_0_control(|w| {
            w.set_selector_high(path.selector.fields().1.to_u8())
                .set_selector_top(U32::constant::<0>())
                .set_negated_step_or_attenuation(path.attenuation.negated())
                .set_tone_enable_or_arm(path.tone)
                .set_bits_19_21_opaque(path.mismatch_mode)
                .set_bits_22_23_opaque(U32::constant::<0>())
                .set_txiq_polarity_image(path.polarity);
        });
    }

    fn configure_tone_selectors(&mut self, path_0: Selector, path_1: Selector) {
        self.modify_tone_selector_control(|w| {
            w.set_path_0_selector_low(path_0.fields().0);
        });
        self.modify_tone_selector_control(|w| {
            w.set_path_1_selector_low(path_1.fields().0);
        });
    }

    fn configure_tone_paths(
        &mut self,
        tone: ToneArm,
        selector: Selector,
        attenuation: Attenuation,
    ) {
        self.configure_tone_path_0(FirstPath {
            selector,
            attenuation,
            tone,
            mismatch_mode: U32::constant::<0>(),
            polarity: U32::constant::<0>(),
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_tone_path_1_control(|w| {
            w.set_selector_high(tone_path_1_control::SelectorHigh::Cleared)
                .set_selector_top(tone_path_1_control::SelectorTop::Cleared)
                .set_negated_step_or_attenuation(
                    tone_path_1_control::NegatedStepOrAttenuation::Cleared,
                )
                .clear_tone_enable_or_arm()
                .set_bits_19_27_opaque(tone_path_1_control::Bits19_27Opaque::Cleared);
        });
    }

    fn clear_tx_gain_compensation(&mut self) {
        // The vendor stores zero in the whole word without reading it.
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG.
        self.store_tx_gain_compensation(tx_gain_compensation::Whole {
            bits_0_7_opaque: 0,
            bits_8_15_opaque: 0,
            bits_16_23_opaque: 0,
            bits_24_31_opaque: 0,
        });
        self.write_tx_gain_compensation_aux(|w| {
            w.set_value(0);
        });
    }

    /// Apply complete pinned `phy_txgain_comp_pacfg_new(1)` as four ordered
    /// fresh-read byte updates.
    pub fn restore_tx_gain_compensation(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
        self.modify_tx_gain_compensation(|w| {
            w.set_bits_0_7_opaque(0x0);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
        self.modify_tx_gain_compensation(|w| {
            w.set_bits_8_15_opaque(0xfb);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
        self.modify_tx_gain_compensation(|w| {
            w.set_bits_16_23_opaque(0x3);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_CALIBRATION_20260907, S31_ESP_PACS_SVD.
        self.modify_tx_gain_compensation(|w| {
            w.set_bits_24_31_opaque(0x0);
        });
    }

    /// Start the calibration tone.
    ///
    /// This preserves every fresh-read/write edge in
    /// `libphy.a[phy_reg.o]::phy_start_tx_tone_step_new` and its
    /// `phy_txgain_comp_pacfg_new` child.
    pub fn start_calibration_tone(&mut self, selector: Selector, attenuation: Attenuation) {
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x0>());
        });
        self.clear_tx_gain_compensation();
        self.configure_tone_selectors(selector, Selector::ZERO);
        self.configure_tone_paths(ToneArm::Armed, selector, attenuation);
    }

    /// Stop the calibration tone, restoring TX gain.
    pub fn stop_calibration_tone(&mut self, selector: Selector, attenuation: Attenuation) {
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x0>());
        });
        self.clear_tx_gain_compensation();
        self.configure_tone_selectors(selector, Selector::ZERO);
        self.configure_tone_paths(ToneArm::Disarmed, selector, attenuation);
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x3>());
        });
        self.restore_tx_gain_compensation();
    }

    /// Program the ROM power-control tone with DAC scale and TX gain disabled.
    pub fn configure_power_control_tone(&mut self, selector: Selector, attenuation: Attenuation) {
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x0>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_16_23_opaque(0x0);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_8_15_opaque(0x0);
        });
        self.clear_tx_gain_compensation();
        self.configure_tone_selectors(selector, Selector::ZERO);
        self.configure_tone_paths(ToneArm::Armed, selector, attenuation);
    }

    /// The ROM power-control tone's stop up to its wait: both selectors and
    /// both paths, the first path disarmed at its selector and attenuation.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE: `phy_start_tx_tone_step(0, …)`
    /// skips the start's prefix and writes `0x428` twice, `0x41c` and `0x420`;
    /// it then waits 5 µs before [`Self::release_power_control_tone`].
    pub fn disarm_power_control_tone(&mut self, selector: Selector, attenuation: Attenuation) {
        self.configure_tone_selectors(selector, Selector::ZERO);
        self.configure_tone_paths(ToneArm::Disarmed, selector, attenuation);
    }

    /// The ROM power-control tone's stop after its wait: the stop control's
    /// low bits set, the TX gain compensation restored, the DAC scale set.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE: `0x40c |= 3`, then
    /// `g_phyFuns[12](1)` (the library's `phy_txgain_comp_pacfg_new(1)`), then
    /// the tail jump to `phy_dac_scale_set(1)`.
    pub fn release_power_control_tone(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x3>());
        });
        self.restore_tx_gain_compensation();
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_16_23_opaque(0xff);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_8_15_opaque(0xff);
        });
    }

    /// The first TX-IQ mismatch-power edge.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_TXIQ_GET_MIS_PWR. The first edge selects mismatch
    /// mode five and polarity four or zero; the second writes the second-path
    /// polarity eight or one.
    pub fn configure_txiq_mismatch_power_first(
        &mut self,
        polarity: TxIqMismatchPolarity,
        attenuation: Attenuation,
        selector: Selector,
    ) {
        self.configure_tone_path_0(FirstPath {
            selector,
            attenuation,
            tone: ToneArm::Armed,
            mismatch_mode: U32::constant::<5>(),
            polarity: match polarity {
                TxIqMismatchPolarity::Inverted => U32::constant::<4>(),
                TxIqMismatchPolarity::Normal => U32::constant::<0>(),
            },
        });
        self.modify_tone_selector_control(|w| {
            w.set_path_0_selector_low(selector.fields().0);
        });
    }

    /// The second TX-IQ mismatch-power edge: the second path's polarity image.
    pub fn configure_txiq_mismatch_power_second(&mut self, polarity: TxIqMismatchPolarity) {
        let second: U32<4> = match polarity {
            TxIqMismatchPolarity::Inverted => U32::constant::<8>(),
            TxIqMismatchPolarity::Normal => U32::constant::<1>(),
        };
        self.modify_tone_path_0_control(|w| {
            w.set_txiq_polarity_image(second);
        });
    }

    /// Set or clear the shared first-path arm bit for one PWDET sample.
    pub fn set_power_detector_tone(&mut self, tone: ToneArm) {
        self.modify_tone_path_0_control(|w| {
            w.set_tone_enable_or_arm(tone);
        });
    }

    /// Stop both tone paths and restore the two DAC-scale fields.
    pub fn stop_power_detector_tone(&mut self) {
        self.stop_calibration_tone_paths();
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_16_23_opaque(0xff);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_dac_scale_control(|w| {
            w.set_bits_8_15_opaque(0xff);
        });
    }

    /// Stop both tone paths without changing their DAC-scale fields.
    ///
    /// This is the complete pinned `libphy.a` `phy_stop_tx_tone_new` leaf.
    /// The longer ROM `phy_stop_tx_tone(1)` composes this exact prefix with
    /// two additional DAC-scale restores in [`Self::stop_power_detector_tone`].
    pub fn stop_calibration_tone_paths(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_tone_path_0_control(|w| {
            w.set_tone_enable_or_arm(ToneArm::Disarmed);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_tone_path_1_control(|w| {
            w.clear_tone_enable_or_arm();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_START_TX_TONE_STEP_NEW, ROM_REV0_PHY_START_STOP_TX_TONE, S31_ESP_PACS_SVD.
        self.modify_front_end_and_tone_stop_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x3>());
        });
    }
}
