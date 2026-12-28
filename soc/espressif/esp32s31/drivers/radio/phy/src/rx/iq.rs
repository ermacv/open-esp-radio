//! Rust-owned ESP32-S31 receive-IQ calibration.
//!
//! The mandatory archive root is `phy_rxiq_cal_init`, size 408 bytes in the
//! pinned `libphy.a[phy_rx_gain.o]`. Its reachable ROM calibration graph is
//! plain procedures (`procedure`), each run whole in its caller's poll
//! with bounded settles and polls. Diagnostic
//! `ets_printf` branches are intentionally absent: their controlling
//! arguments are zero in the pinned `phy_bb_init` call and they have no radio
//! state effect.
//!
//! An estimate that never reads ready disables the estimator all the same
//! and answers [`crate::fault::PhyFault`].

use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

mod procedure;
pub(crate) use procedure::rx_iq_init;
#[cfg(test)]
pub(crate) use procedure::{
    TotalPower, rx_iq_cover, rx_iq_data, rx_iq_gain, rx_iq_mismatch, rx_iq_rf_calibration,
    rx_iq_total_power,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqMismatchSnapshot {
    pub sum_i: i32,
    pub difference_i: i32,
    pub difference_q: i32,
    pub sum_q: i32,
}

/// Exact signed arithmetic from ROM `phy_rxiq_get_mis`.
pub fn rxiq_mismatch(exponent: u8, snapshot: PhyRxIqMismatchSnapshot) -> [i8; 2] {
    let shift = u32::from(exponent.wrapping_sub(2) & 0x1f);
    let sum_i = snapshot.sum_i >> shift;
    let difference_i = snapshot.difference_i >> shift;
    let difference_q = snapshot.difference_q >> shift;
    let sum_q = snapshot.sum_q >> shift;

    let real = sum_i.wrapping_add(sum_q);
    let imaginary = difference_i.wrapping_sub(difference_q);
    let conjugate_real = sum_i.wrapping_sub(sum_q);
    let conjugate_imaginary = difference_q.wrapping_add(difference_i);

    let mut denominator = i64::from(real)
        .wrapping_mul(i64::from(real))
        .wrapping_add(i64::from(imaginary).wrapping_mul(i64::from(imaginary)));
    if denominator == 0 {
        denominator = 1;
    }
    let gain_numerator = i64::from(real)
        .wrapping_mul(i64::from(conjugate_real))
        .wrapping_sub(i64::from(imaginary).wrapping_mul(i64::from(conjugate_imaginary)))
        .wrapping_mul(0x200);
    let phase_numerator = i64::from(real)
        .wrapping_mul(i64::from(conjugate_imaginary))
        .wrapping_add(i64::from(imaginary).wrapping_mul(i64::from(conjugate_real)))
        .wrapping_mul(0x400);

    // The ROM's byte stores of the two quotients.
    let gain = crate::calibration::math::low_i8(crate::calibration::math::low_i32(
        crate::division::divide_i64(gain_numerator, denominator),
    ));
    let phase = crate::calibration::math::low_i8(crate::calibration::math::low_i32(
        crate::division::divide_i64(phase_numerator, denominator),
    ));
    // A byte plus one cannot wrap in 16 bits.
    [
        crate::calibration::math::low_i8(i32::from(gain).wrapping_add(1) >> 1),
        crate::calibration::math::low_i8(i32::from(phase).wrapping_add(1) >> 1),
    ]
}

/// The loopback TX-IQ word (the vendor's `LB_TXIQ`, `phy_param+230`)
/// decoded as ROM `phy_get_iq_value` decodes it: the gain its six-bit
/// signed field at bit 7, the phase its seven-bit signed field at bit 0.
pub(crate) fn decode_txiq_coefficient(value: u16) -> [i8; 2] {
    let gain = oer_portable_values_bounded::bits::U8::<6>::field_u16::<7>(value)
        .get()
        .cast_signed();
    let gain = if gain & 0x20 != 0 {
        gain.wrapping_sub(0x40)
    } else {
        gain
    };
    let phase = oer_portable_values_bounded::bits::U8::<7>::field_u16::<0>(value)
        .get()
        .cast_signed();
    let phase = if phase & 0x40 != 0 {
        phase.wrapping_sub(0x80_u8.cast_signed())
    } else {
        phase
    };
    [gain, phase]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxIqCoefficientKind {
    Gain,
    Phase,
}

const fn bounded_rxiq_coefficient(value: i8, kind: PhyRxIqCoefficientKind) -> i8 {
    match kind {
        PhyRxIqCoefficientKind::Gain => {
            crate::calibration::math::saturate_i8(value as i32, 31, -31)
        }
        PhyRxIqCoefficientKind::Phase => {
            crate::calibration::math::saturate_i8(value as i32, 63, -63)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqCoverRequest {
    pub exponent: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqCoverOutcome {
    pub gain: i8,
    pub phase: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqRfCalibrationRequest {
    pub selector: crate::hardware::ToneSelector,
    pub attenuation: crate::tx::calibration::ToneAttenuation,
    pub exponent: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqRfCalibrationOutcome {
    pub request: PhyRxIqRfCalibrationRequest,
    pub coefficient: [i8; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqDataRequest {
    pub selector: crate::hardware::ToneSelector,
    pub attenuation: crate::tx::calibration::ToneAttenuation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqDataOutcome {
    pub coefficient: u16,
    pub gain: i8,
    pub phase: i8,
    pub attempts: u8,
    pub converged: crate::rx::gain_calibration::Convergence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqGainParameters {
    pub channel_6_dcode: [u8; 2],
    /// The loopback TX-IQ word the search writes before its first tone:
    /// the vendor's `LB_TXIQ` (`phy_param+230`), what TX-IQ's loopback
    /// calibration stored.
    pub loopback_tx_iq: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqGainOutcome {
    pub coefficient: u16,
    pub attenuation: crate::tx::calibration::ToneAttenuation,
    pub baseband_gain: LoopbackGain,
    pub dco_configuration: [u32; 2],
    pub rf_attempts: u8,
}

/// The baseband's gain of the search's loopback: raised, until a power above the window drops it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoopbackGain {
    Raised,
    Zero,
}

impl LoopbackGain {
    /// The code forced. SOURCE: libphy `phy_set_rx_gain_cal_iq_new`.
    const fn code(self) -> u16 {
        match self {
            Self::Raised => 0x20,
            Self::Zero => 0,
        }
    }
}

const fn loopback_gain_transaction(index: u8, baseband_gain: LoopbackGain) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x83),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1c0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x43),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9),
        _ => ForceTest::new(
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            baseband_gain.code(),
        ),
    }
}

const fn tone_pbus_transaction(index: u8) -> ForceTest {
    if index == 0 {
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0)
    } else {
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqInitParameters {
    pub capacitance: [u8; 6],
    pub channel_6_dcode: [u8; 2],
    /// As [`PhyRxIqGainParameters::loopback_tx_iq`].
    pub loopback_tx_iq: u16,
}

/// The five PBUS paths `phy_rxiq_cal_init`'s end forces off, in order.
const ROOT_TX_OFF: [ForceTest; 5] = [
    ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
    ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
];

const fn convert_rxiq_coefficient(value: u16) -> u16 {
    ((value >> 1) & 0x1f80) | (value & 0x007f)
}

#[cfg(test)]
mod tests;
