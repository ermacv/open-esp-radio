//! The correction of I and Q: its modes, for each direction, and its coefficients.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::{U8, U16};

use crate::registers::Baseband;
use crate::registers::dictionaries::IqCoefficientSource;

/// A correction of the I and Q paths' difference: a gain of -31 to 31 and a phase of -63 to 63,
/// bounded once, where it is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IqCorrection {
    gain: i8,
    phase: i8,
}

impl IqCorrection {
    /// No correction, what stands before a calibration: its word is zero.
    pub const NONE: Self = Self { gain: 0, phase: 0 };

    /// The correction of `gain` and `phase`, each held to its bounds.
    ///
    /// SOURCE(esp32s31): libphy `phy_rfcal_txiq`, rev0 ROM `phy_rxiq_cover_mg_mp`.
    pub const fn new(gain: i8, phase: i8) -> Self {
        Self {
            gain: held::<31>(gain),
            phase: held::<63>(phase),
        }
    }

    /// The gain, -31 to 31.
    pub const fn gain(self) -> i8 {
        self.gain
    }

    /// The phase, -63 to 63.
    pub const fn phase(self) -> i8 {
        self.phase
    }

    /// The word that the gain memory takes: the gain's six bits over the phase's seven, each the
    /// low bits of its signed byte. It is the one packing here. The vendor has the receive
    /// correction in another first, the gain's byte over the phase's, and converts it to this one
    /// at the end of `phy_rxiq_cal_init`.
    ///
    /// SOURCE(esp32s31): libphy `phy_rfcal_txiq`.
    pub const fn word(self) -> u16 {
        let (gain, phase) = self.fields();
        U16::<6>::field::<0>(gain.get() as u16).place::<7>(phase.get() as u16)
    }

    /// The gain's six bits and the phase's seven, each the low bits of its signed byte.
    pub(crate) const fn fields(self) -> (U8<6>, U8<7>) {
        (
            U8::<6>::field::<0>(self.gain.cast_unsigned()),
            U8::<7>::field::<0>(self.phase.cast_unsigned()),
        )
    }
}

/// `value`, or the nearer of the two bounds that lie `MOST` from zero.
const fn held<const MOST: i8>(value: i8) -> i8 {
    let least = const { MOST.wrapping_neg() };
    if value > MOST {
        MOST
    } else if value < least {
        least
    } else {
        value
    }
}

impl<P: Placement> Baseband<P> {
    /// Enable the receive and the transmit side's IQ correction, each with the gain memory's
    /// coefficients, through two fresh RMWs.
    ///
    /// Complete rev0 ROM `phy_iq_corr_enable` at `0x2f82_7d8c` sets both bits
    /// in each word while preserving all coefficients.
    pub fn enable_iq_corrections(&mut self) {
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
    }

    /// Take both corrections' coefficients from their registers for the RXIQ root: the complete
    /// pinned parent's prefix.
    pub fn begin_rxiq_root_correction(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_enable();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_enable();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_coefficient_source(IqCoefficientSource::Register);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_coefficient_source(IqCoefficientSource::Register);
        });
    }

    /// Give both corrections the gain memory's coefficients again and turn the receive side's
    /// off: the complete pinned parent's suffix, all but its last write, which is PBUS's ([`crate::registers::Pbus`]'s
    /// `clear_rxiq_root_status_second`).
    pub fn end_rxiq_root_correction(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.clear_rx_iq_correction_enable();
        });
    }

    /// Take the transmit side's IQ coefficients from the register for their calibration: the
    /// correction enabled, then the source selected, each by its own fresh RMW.
    pub fn begin_tx_iq_correction(&mut self) {
        // SOURCE(esp32s31): libphy `phy_rfcal_txiq`'s prefix (Blobray `register-accesses
        // --function phy_rfcal_txiq`: a store of bit 13 one, then one of bit 14
        // zero, each after its own load), S31_ESP_PACS_SVD.
        // REDUNDANT: the store of the enable, which already holds one: the front
        // end's initialization set it (`phy_fe_reg_init`) and nothing between
        // clears it (the vendor run reads 0x0000e000 before and after it). Not
        // known: whether the word's write acts beyond its value; no observable of
        // it was read, so the store stays.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_correction_enable();
        });
        // SOURCE(esp32s31): libphy `phy_rfcal_txiq`'s prefix, as above.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_coefficient_source(IqCoefficientSource::Register);
        });
    }

    /// Give the transmit side's correction the gain memory's coefficients again.
    pub fn end_tx_iq_correction(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_RFCAL_TXIQ, S31_ESP_PACS_SVD.
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
        });
    }

    /// Take the receive side's IQ coefficients from the register for their calibration: the
    /// correction enabled, then the source selected, each by its own fresh RMW.
    pub fn configure_rx_iq_calibration_mode(&mut self) {
        // SOURCE(esp32s31): libphy `phy_rfcal_rxiq`'s prefix (Blobray `register-accesses
        // --function phy_rfcal_rxiq --address 0x20100438`: a store of bit 29
        // one, then one of bit 30 zero, each after its own load),
        // S31_ESP_PACS_SVD.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_correction_enable();
        });
        // REDUNDANT: the second store, the word's value written again: the RX
        // IQ root's entry (`phy_rxiq_cal_init`) left the enable one and the
        // source zero, so both stores write 0xa0000000 over 0xa0000000. Not
        // known: whether the word's write acts beyond its value; no observable
        // of it was read, so the store stays.
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_coefficient_source(IqCoefficientSource::Register);
        });
    }

    /// Publish the transmitter's correction, its gain and then its phase, each by a store of its own
    /// with the ROM's saturation.
    pub fn set_tx_iq_correction(&mut self, correction: IqCorrection) {
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_gain_coefficient_saturated(correction.gain);
        });
        self.modify_iq_correction_aux(|w| {
            w.set_tx_iq_phase_coefficient_saturated(correction.phase);
        });
    }

    /// Publish the receiver's correction, its gain and then its phase, each by a store of its own
    /// with the ROM's truncation.
    pub fn set_rx_iq_correction(&mut self, correction: IqCorrection) {
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_gain_coefficient_low_bits(correction.gain);
        });
        self.modify_iq_correction_control(|w| {
            w.set_rx_iq_phase_coefficient_low_bits(correction.phase);
        });
    }
}

#[cfg(test)]
mod tests;
