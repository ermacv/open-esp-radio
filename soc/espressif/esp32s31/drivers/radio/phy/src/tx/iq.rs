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

use crate::analog::dcode::DcodePair;
use crate::tx::calibration::TxCapacitances;
use crate::tx::{
    calibration::{PhyTxCalibrationParameters, ToneAttenuation},
    power_detector::ReferenceCodes,
};
use oer_ip_espressif_fe_block::iq_correction::IqCorrection;
use oer_ip_espressif_fe_block::tones::TxIqMismatchPolarity;
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{Range, Temperature};

const TXIQ_COVER_ITERATIONS: u8 = 7;

mod procedure;
#[cfg(test)]
pub(crate) use procedure::read_dcodes;
pub use procedure::tx_iq_calibration;
pub(crate) use procedure::{TX_CAP_BYTE, tx_iq_init, tx_iq_loopback, write_external_dcodes};
#[cfg(test)]
pub(crate) use procedure::{tx_iq_cover, tx_iq_linear_power, tx_iq_mis_power};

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
    pub reference_codes: ReferenceCodes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqMisPowerOutcome {
    pub power: [MismatchRatio; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverRequest {
    pub attenuation: ToneAttenuation,
    pub selector: crate::hardware::ToneSelector,
    pub reference_codes: ReferenceCodes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverOutcome {
    pub correction: IqCorrection,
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
    pub reference_codes: ReferenceCodes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCalibrationOutcome {
    pub correction: IqCorrection,
    pub attenuation: ToneAttenuation,
}

/// The loopback's seven gain forces. SOURCE: libphy `phy_set_loopback_gain`.
const LOOPBACK_GAIN_FORCES: [ForceTest; 7] = [
    ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
    ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x83),
    ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1df),
    ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
    ForceTest::new(
        PbusPoint::new(Selector::Rfrx, PbusPath::Second),
        crate::analog::pbus::RX_PATH.forced(),
    ),
    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9),
    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitParameters {
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: TxCapacitances,
    pub channel_6_dcode: DcodePair,
    pub initial_attenuation: ToneAttenuation,
    pub reference_codes: ReferenceCodes,
}

/// The TX IQ's place, twelve bytes: written whole by
/// [`procedure::tx_iq_init`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitOutcome {
    /// The Initial phase's: the gain tables' (`phy_param+208`).
    pub correction: IqCorrection,
    /// The Loopback phase's: the receive calibration's (`LB_TXIQ`, `phy_param+230`).
    pub loopback: IqCorrection,
    /// The codes of the source the RFPLL's select named as the phases began; none until read.
    pub external_dcode: Option<DcodePair>,
    pub temperature: crate::PhyTemperatureOutcome,
}

impl PhyTxIqInitOutcome {
    /// The place before its calibration: zero, the temperature unread.
    pub const UNMEASURED: Self = Self {
        correction: IqCorrection::NONE,
        loopback: IqCorrection::NONE,
        external_dcode: None,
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
