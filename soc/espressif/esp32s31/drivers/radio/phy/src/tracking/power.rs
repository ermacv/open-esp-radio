//! The decision of ESP32-S31's temperature-driven TX-power tracking.
//!
//! The pinned archive parent `phy_txpwr_cal_track_new` is 104 instructions in
//! 21 finite basic blocks. This module holds its decision arithmetic; the
//! procedure that writes the state and publishes Wi-Fi's gain is
//! `target_port::tracking::tx_power`. The vendor's optional `phy_printf`
//! call is diagnostic-only and has no radio or retained-state effect, so it
//! is deliberately absent.

use crate::tx::gain::GainBase;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Temperature, TemperatureShift,
};

/// The temperature the tracking computes from: the read one, held to -60 and 80. The policy's
/// shift for the TX power is this one's from the temperature the gain base was last computed
/// at ([`crate::PhyState::tracking_inputs`]), which is kept as it was read.
///
/// SOURCE: libphy `phy_txpwr_cal_track_new`: +0x4c..+0x7c bounds `phy_param[0]` and compares it
/// with `phy_param[4]`, +0xae..+0xb6 stores `phy_param[0]` there unbounded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoundedTemperature(Temperature);

impl BoundedTemperature {
    pub(crate) const fn of(temperature: Temperature) -> Self {
        Self(Temperature::from_celsius(
            crate::calibration::math::saturate_i16(temperature.celsius() as i32, 80, -60),
        ))
    }

    /// How far it lies from `reference`, warmer or cooler.
    pub(crate) const fn shift_from(self, reference: Temperature) -> TemperatureShift {
        self.0.shift_from(reference)
    }

    /// `phy_temp_to_power_new`: the gain base for its distance from `reference`.
    ///
    /// The subtraction is truncated to a signed 16-bit delta. Wi-Fi's positive deltas use divisor
    /// eight, its zero and negative deltas divisor three. The quotient becomes the gain-base byte
    /// and is finally truncated and sign-extended from eight bits.
    const fn gain_base(self, reference: Temperature) -> GainBase {
        let delta = self.0.celsius().wrapping_sub(reference.celsius());
        let power = if delta > 0 { delta / 8 } else { delta / 3 };
        GainBase::new(crate::calibration::math::low_i8(power as i32))
    }
}

/// Caller-owned inputs that the vendor reads from the shared `phy_param` image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerTrackingParameters {
    pub current_temperature: Temperature,
    pub reference_temperature: Temperature,
    pub previous_tracking_temperature: Temperature,
    pub previous_tracking_gain_base: GainBase,
    pub wifi_gain_base: GainBase,
}

/// Pure decision result before any retained state or hardware is changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerTrackingDecision {
    pub bounded_temperature: BoundedTemperature,
    pub gain_base: GainBase,
    /// Whether the gain base was recomputed: the policy's branch.
    pub recomputed: crate::tracking::decision::Branch,
    /// Whether the base is published: it differs from the published one.
    pub publish: crate::tracking::decision::Branch,
}

/// What `phy_txpwr_cal_track_new` does, its recomputation told by
/// `recompute` (the policy's choice; the vendor's is its relaxed threshold
/// of 10 on the bounded temperature's shift from the last tracking): the
/// gain base recomputed from the bounded temperature, or kept, and whether
/// it differs from the published one.
pub const fn decide_tx_power_tracking(
    parameters: PhyTxPowerTrackingParameters,
    recompute: crate::tracking::decision::Branch,
) -> PhyTxPowerTrackingDecision {
    let bounded_temperature = BoundedTemperature::of(parameters.current_temperature);
    let gain_base = if matches!(recompute, crate::tracking::decision::Branch::Run) {
        bounded_temperature.gain_base(parameters.reference_temperature)
    } else {
        parameters.previous_tracking_gain_base
    };
    let published_gain_base = parameters.wifi_gain_base;

    PhyTxPowerTrackingDecision {
        bounded_temperature,
        gain_base,
        recomputed: recompute,
        publish: if gain_base.get() == published_gain_base.get() {
            crate::tracking::decision::Branch::Keep
        } else {
            crate::tracking::decision::Branch::Run
        },
    }
}

#[cfg(test)]
mod tests;
