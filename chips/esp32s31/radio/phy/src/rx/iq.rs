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
//! and answers [`crate::fault::PhyFault::EstimatorReady`].

use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

mod procedure;
pub(crate) use procedure::rx_iq_init;
#[cfg(test)]
pub(crate) use procedure::{
    RX_IQ_ADJUSTED_TX_BOUND, RX_IQ_COVER_BOUND, RX_IQ_DATA_BOUND, RX_IQ_ESTIMATE_BOUND,
    RX_IQ_GAIN_BOUND, RX_IQ_INIT_BOUND, RX_IQ_RF_CALIBRATION_BOUND, rx_iq_adjusted_tx, rx_iq_cover,
    rx_iq_data, rx_iq_gain, rx_iq_mismatch, rx_iq_rf_calibration, rx_iq_total_power,
};

const fn channel_to_frequency(channel: u16) -> u16 {
    if channel > 14 {
        channel
    } else if channel == 14 {
        2484
    } else {
        2407_u16.wrapping_add(channel.wrapping_mul(5))
    }
}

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

    let gain = gain_numerator.wrapping_div(denominator) as i8;
    let phase = phase_numerator.wrapping_div(denominator) as i8;
    [
        ((i16::from(gain) + 1) >> 1) as i8,
        ((i16::from(phase) + 1) >> 1) as i8,
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqAdjustedTxParameters {
    pub coefficient: u16,
    pub current_channel: u16,
    pub current_temperature: u16,
    pub calibration_temperature: u16,
    pub calibration_dcode: [u8; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqAdjustedTxOutcome {
    pub coefficient: [i8; 2],
    pub external_dcode: bool,
    pub observed_dcode: [u8; 2],
}

fn decode_txiq_coefficient(value: u16) -> [i8; 2] {
    let gain = (((value >> 7) & 0x3f) as u8) as i8;
    let gain = if gain & 0x20 != 0 {
        gain.wrapping_sub(0x40)
    } else {
        gain
    };
    let phase = (value as u8 & 0x7f) as i8;
    let phase = if phase & 0x40 != 0 {
        phase.wrapping_sub(0x80_u8 as i8)
    } else {
        phase
    };
    [gain, phase]
}

/// Exact non-I/O arithmetic from `phy_get_txiq_set`.
pub fn adjusted_txiq_coefficient(
    parameters: PhyRxIqAdjustedTxParameters,
    observed_dcode: [u8; 2],
) -> [i8; 2] {
    let mut coefficient = decode_txiq_coefficient(parameters.coefficient);
    let temperature_delta = parameters
        .current_temperature
        .wrapping_sub(parameters.calibration_temperature) as i16;
    let absolute_temperature =
        crate::calibration::math::absolute_temperature(i32::from(temperature_delta)) as i32;
    let temperature_correction = if absolute_temperature < 20 {
        temperature_delta / -3
    } else {
        ((i32::from(temperature_delta) / absolute_temperature) * 3
            - i32::from(temperature_delta) / 2) as i16
    };
    let second_low = i32::from(observed_dcode[1])
        .wrapping_sub(i32::from(parameters.calibration_dcode[1]))
        .wrapping_mul(3);
    let second_high = i32::from(observed_dcode[1] >> 3)
        .wrapping_sub(i32::from(parameters.calibration_dcode[1] >> 3))
        .wrapping_mul(9);
    let first = if absolute_temperature > 19 {
        i32::from(observed_dcode[0] >> 3)
            .wrapping_sub(i32::from(parameters.calibration_dcode[0] >> 3))
            .wrapping_mul(6)
            .wrapping_add(
                i32::from(parameters.calibration_dcode[0])
                    .wrapping_sub(i32::from(observed_dcode[0])),
            )
    } else {
        0
    };
    let frequency =
        (i32::from(0x985_u16) - i32::from(channel_to_frequency(parameters.current_channel))) / 5;
    let phase = i32::from(
        frequency
            .wrapping_add(i32::from(coefficient[1]))
            .wrapping_add(second_low)
            .wrapping_add(second_high)
            .wrapping_add(i32::from(temperature_correction))
            .wrapping_add(first) as i16,
    );
    coefficient[1] = crate::calibration::math::saturate_signed(phase, 60, -60) as i8;
    coefficient
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxIqCoefficientKind {
    Gain,
    Phase,
}

const fn bounded_rxiq_coefficient(value: i8, kind: PhyRxIqCoefficientKind) -> i8 {
    match kind {
        PhyRxIqCoefficientKind::Gain => {
            crate::calibration::math::saturate_signed(value as i32, 31, -31) as i8
        }
        PhyRxIqCoefficientKind::Phase => {
            crate::calibration::math::saturate_signed(value as i32, 63, -63) as i8
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqCoverRequest {
    pub identity: u8,
    pub exponent: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqCoverOutcome {
    pub identity: u8,
    pub gain: i8,
    pub phase: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqRfCalibrationRequest {
    pub identity: u8,
    pub selector: u16,
    pub attenuation: u8,
    pub exponent: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqRfCalibrationOutcome {
    pub request: PhyRxIqRfCalibrationRequest,
    pub coefficient: [i8; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqDataRequest {
    pub selector: u16,
    pub attenuation: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqDataOutcome {
    pub coefficient: u16,
    pub gain: i8,
    pub phase: i8,
    pub attempts: u8,
    pub converged: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqGainParameters {
    pub pbus_rx_path_value: u8,
    pub channel_6_dcode: [u8; 2],
    pub adjusted_tx: PhyRxIqAdjustedTxParameters,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqGainOutcome {
    pub coefficient: u16,
    pub attenuation: u8,
    pub baseband_gain: u8,
    pub dco_configuration: [u32; 2],
    pub rf_attempts: u8,
}

const fn loopback_gain_transaction(
    index: u8,
    pbus_rx_path_value: u8,
    baseband_gain: u8,
) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x83),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1c0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x43),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9),
        _ => ForceTest::new(
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            baseband_gain as u16,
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
    pub crystal_selector: u8,
    pub pbus_rx_path_value: u8,
    pub capacitance: [u8; 6],
    pub channel_6_dcode: [u8; 2],
    pub adjusted_tx: PhyRxIqAdjustedTxParameters,
    pub coefficients: [u16; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxIqInitOutcome {
    pub coefficients: [u16; 4],
    pub current_channel: u16,
    pub gain: PhyRxIqGainOutcome,
}

const fn root_rx_on(index: u8, pbus_rx_path_value: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x40),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

const fn root_tx_off(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
    }
}

const fn convert_rxiq_coefficient(value: u16) -> u16 {
    ((value >> 1) & 0x1f80) | (value & 0x007f)
}

#[cfg(test)]
mod tests;
