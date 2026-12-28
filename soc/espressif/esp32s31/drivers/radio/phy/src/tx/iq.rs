//! Rust-owned ESP32-S31 transmit-IQ calibration.
//!
//! The mandatory archive root is `phy_txiq_cal_init`, size 332 bytes. Its
//! algorithmic ROM graph is `phy_rfcal_txiq`, `phy_txiq_cover`,
//! `phy_txiq_get_mis_pwr`, `phy_txtone_linear_pwr`, and the finite register,
//! PBus and I2C leaves. Formatting-only branches
//! are deliberately absent.
//!
//! The procedures are plain functions (`procedure`): each is lent the
//! registers, the settle counter and the diagnostic record, runs whole in
//! its caller's poll with bounded settles and polls, and ends in its outcome
//! or in one [`crate::fault::PhyFault`]. This module holds their requests,
//! outcomes and tables.

use crate::{
    analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector},
    tx::calibration::{PhyTxCalibrationParameters, ToneAttenuation},
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::{Range, Temperature},
    types::TxIqMismatchPolarity,
};

const TXIQ_COVER_ITERATIONS: u8 = 7;

mod procedure;
#[cfg(test)]
pub(crate) use procedure::{Dcodes, read_dcodes};
pub(crate) use procedure::{TX_CAP_BYTE, tx_iq_init, tx_iq_loopback, write_external_dcodes};
#[cfg(test)]
pub(crate) use procedure::{tx_iq_calibration, tx_iq_cover, tx_iq_linear_power, tx_iq_mis_power};

const fn txiq_coefficient(value: i16, kind: PhyTxIqCoefficientKind) -> i8 {
    match kind {
        PhyTxIqCoefficientKind::Gain => {
            crate::calibration::math::saturate_i8(value as i32, 31, -31)
        }
        PhyTxIqCoefficientKind::Phase => {
            crate::calibration::math::saturate_i8(value as i32, 63, -63)
        }
    }
}

/// The TX-IQ word: the gain's six bits over the phase's seven, each the
/// low bits of its signed byte.
/// SOURCE: libphy `phy_rfcal_txiq`.
pub(crate) const fn txiq_word(gain: i8, phase: i8) -> u16 {
    ((gain.cast_unsigned() as u16 & 0x3f) << 7) | (phase.cast_unsigned() as u16 & 0x7f)
}

/// The linear power of a polarity's tone over the reference's, shifted left by ten: the sum of
/// `phy_txtone_linear_pwr`'s passes, the vendor's halfword.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct MismatchRatio(i16);

impl MismatchRatio {
    pub const fn new(shifted: i16) -> Self {
        Self(shifted)
    }

    pub const fn get(self) -> i16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqMisPowerRequest {
    pub polarity: TxIqMismatchPolarity,
    pub attenuation: ToneAttenuation,
    pub selector: crate::hardware::ToneSelector,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqMisPowerOutcome {
    pub power: [MismatchRatio; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxIqCoefficientKind {
    Gain,
    Phase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverRequest {
    pub attenuation: ToneAttenuation,
    pub selector: crate::hardware::ToneSelector,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverOutcome {
    pub gain: i8,
    pub phase: i8,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxIqCalibrationVariant {
    Initial,
    Loopback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCalibrationRequest {
    pub variant: PhyTxIqCalibrationVariant,
    pub environment: PhyTxCalibrationParameters,
    pub attenuation: ToneAttenuation,
    pub selector: crate::hardware::ToneSelector,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCalibrationOutcome {
    pub coefficient: u16,
    pub gain: i8,
    pub phase: i8,
    pub attenuation: ToneAttenuation,
}

const fn loopback_gain_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x83),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1df),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitParameters {
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: [u8; 6],
    pub channel_6_dcode: [u8; 2],
    pub initial_attenuation: ToneAttenuation,
    pub reference_codes: [i16; 2],
}

/// The TX IQ's place, twelve bytes: written whole by
/// [`procedure::tx_iq_init`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitOutcome {
    pub coefficient: [u16; 2],
    pub external_dcode: [u8; 2],
    pub temperature: crate::PhyTemperatureOutcome,
}

impl PhyTxIqInitOutcome {
    /// The place before its calibration: zero, the temperature unread.
    pub const UNMEASURED: Self = Self {
        coefficient: [0; 2],
        external_dcode: [0; 2],
        temperature: crate::PhyTemperatureOutcome {
            temperature: Temperature::from_celsius(0),
            sensor_range: Range::To125,
            next_range: Range::To125,
        },
    };
}

/// The proof that the TX IQ wrote its place: the chain's last, from which
/// its end is made ([`crate::tx::chain::TxChainDone`]).
#[derive(Debug)]
pub struct TxIqWritten<'a> {
    _place: &'a PhyTxIqInitOutcome,
}

impl<'a> TxIqWritten<'a> {
    /// Made by the TX IQ alone, once it wrote `place`.
    const fn written(place: &'a PhyTxIqInitOutcome) -> Self {
        Self { _place: place }
    }
}

#[cfg(test)]
mod tests {
    use super::{PhyTxIqCoefficientKind, txiq_coefficient, txiq_word};

    /// Every coefficient pair the cover keeps reads back from its word as
    /// ROM `phy_get_iq_value` decodes it: neither field spills into the
    /// other.
    #[test]
    fn the_word_holds_each_coefficient_in_its_own_field() {
        for gain in -31..=31 {
            for phase in -63..=63 {
                assert_eq!(
                    crate::rx::iq::decode_txiq_coefficient(txiq_word(gain, phase)),
                    [gain, phase],
                    "{gain} {phase}"
                );
            }
        }
    }

    /// The TX-IQ coefficients are held to ±31 (the gain) and ±63 (the
    /// phase), each bound kept and the next value past it brought back.
    /// SOURCE: libphy `phy_txiq_cover`.
    #[test]
    fn the_coefficients_stop_at_their_limits() {
        for (value, gain, phase) in [
            (31, 31, 31),
            (32, 31, 32),
            (-31, -31, -31),
            (-32, -31, -32),
            (63, 31, 63),
            (64, 31, 63),
            (-63, -31, -63),
            (-64, -31, -63),
        ] {
            assert_eq!(
                (
                    txiq_coefficient(value, PhyTxIqCoefficientKind::Gain),
                    txiq_coefficient(value, PhyTxIqCoefficientKind::Phase)
                ),
                (gain, phase),
                "{value}"
            );
        }
    }
}
