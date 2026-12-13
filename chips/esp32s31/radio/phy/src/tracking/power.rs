//! The decision of ESP32-S31's temperature-driven TX-power tracking.
//!
//! The pinned archive parent `phy_txpwr_cal_track_new` is 104 instructions in
//! 21 finite basic blocks. This module holds its decision arithmetic; the
//! procedure that writes the state and publishes Wi-Fi's gain is
//! `target_port::tracking::tx_power`. The vendor's optional `phy_printf`
//! call is diagnostic-only and has no radio or retained-state effect, so it
//! is deliberately absent.

use crate::{
    calibration::math::{absolute_temperature, saturate_signed},
    tracking::parameters::temperature_to_tracking_power,
};

/// The tracking's threshold, in degrees: the relaxed one, selected by the
/// byte `phy_txpwr_cal_track_new` reads, which is set; the strict pair
/// (4 beyond a reference delta of 7, else 2) is never selected.
///
/// SOURCE: pinned libphy `phy_init.o`, the initial `.data` of
/// `phy_param[0x1ab]` = 1 (oer-notes/research/620-step2-2026-12-07.md,
/// section 2); its one access in libphy and the rev0 ROM is the load in
/// `phy_txpwr_cal_track_new` (+68) that selects the threshold, and nothing
/// writes it (Blobray `field-accesses --offset 427 --width 1`, pins
/// `esp32s31/libphy` and `esp32s31/rom`, `--abi riscv-integer
/// --call-summaries`; oer-notes/research/671-registration-path-table-2026-12-13.md,
/// section 3). The analysis leaves 2 544 accesses with an unknown address,
/// so a write it cannot place is not excluded.
const RELAXED_THRESHOLD: u8 = 10;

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
    pub threshold: u8,
    pub gain_base: i8,
    pub recomputed: bool,
    pub update_required: bool,
}

/// Compute the exact branch decision of `phy_txpwr_cal_track_new`.
pub const fn decide_tx_power_tracking(
    request: PhyTxPowerTrackingRequest,
    parameters: PhyTxPowerTrackingParameters,
) -> PhyTxPowerTrackingDecision {
    let threshold = RELAXED_THRESHOLD;
    // Wi-Fi's upper bound.
    let bounded_temperature =
        saturate_signed(parameters.current_temperature as i32, 80, -60) as i16;
    let tracking_delta =
        (bounded_temperature as i32).wrapping_sub(parameters.previous_tracking_temperature as i32);
    let recomputed = absolute_temperature(tracking_delta) >= threshold as u32;
    let gain_base = if recomputed {
        temperature_to_tracking_power(bounded_temperature, parameters.reference_temperature)
    } else {
        parameters.previous_tracking_gain_base
    };
    let published_gain_base = parameters.wifi_gain_base;

    PhyTxPowerTrackingDecision {
        bounded_temperature,
        threshold,
        gain_base,
        recomputed,
        update_required: request.enabled && gain_base != published_gain_base,
    }
}

#[cfg(test)]
mod tests;
