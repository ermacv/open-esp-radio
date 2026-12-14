//! The decision of ESP32-S31's temperature-driven TX-power tracking.
//!
//! The pinned archive parent `phy_txpwr_cal_track_new` is 104 instructions in
//! 21 finite basic blocks. This module holds its decision arithmetic; the
//! procedure that writes the state and publishes Wi-Fi's gain is
//! `target_port::tracking::tx_power`. The vendor's optional `phy_printf`
//! call is diagnostic-only and has no radio or retained-state effect, so it
//! is deliberately absent.

use crate::{
    calibration::math::saturate_signed, tracking::parameters::temperature_to_tracking_power,
};

/// The temperature the tracking computes from: Wi-Fi's, bounded to
/// [−60, 80]. The policy's shift for the TX power is this one's from the
/// temperature the gain base was last computed at
/// ([`crate::PhyState::tracking_inputs`]).
pub(crate) const fn bounded_temperature(temperature: i16) -> i16 {
    saturate_signed(temperature as i32, 80, -60) as i16
}

/// Caller-owned inputs that the vendor reads from the shared `phy_param` image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerTrackingParameters {
    pub current_temperature: i16,
    pub reference_temperature: i16,
    pub previous_tracking_temperature: i16,
    pub previous_tracking_gain_base: i8,
    pub wifi_gain_base: i8,
}

/// One invocation of Wi-Fi's transmit-power tracking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerTrackingRequest {
    pub enabled: bool,
}

/// Pure decision result before any retained state or hardware is changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerTrackingDecision {
    pub bounded_temperature: i16,
    pub gain_base: i8,
    pub recomputed: bool,
    pub update_required: bool,
}

/// What `phy_txpwr_cal_track_new` does, its recomputation told by
/// `recompute` (the policy's choice; the vendor's is its relaxed threshold
/// of 10 on the bounded temperature's shift from the last tracking): the
/// gain base recomputed from the bounded temperature, or kept, and whether
/// it differs from the published one.
pub const fn decide_tx_power_tracking(
    request: PhyTxPowerTrackingRequest,
    parameters: PhyTxPowerTrackingParameters,
    recompute: crate::tracking::decision::Branch,
) -> PhyTxPowerTrackingDecision {
    let bounded_temperature = bounded_temperature(parameters.current_temperature);
    let recomputed = matches!(recompute, crate::tracking::decision::Branch::Run);
    let gain_base = if recomputed {
        temperature_to_tracking_power(bounded_temperature, parameters.reference_temperature)
    } else {
        parameters.previous_tracking_gain_base
    };
    let published_gain_base = parameters.wifi_gain_base;

    PhyTxPowerTrackingDecision {
        bounded_temperature,
        gain_base,
        recomputed,
        update_required: request.enabled && gain_base != published_gain_base,
    }
}

#[cfg(test)]
mod tests;
