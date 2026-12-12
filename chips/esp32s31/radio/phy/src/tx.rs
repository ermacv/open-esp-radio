//! Transmit calibration and power control.

pub mod calibration;
pub mod chain;
pub mod dc_offset;
pub(crate) mod dc_parabola;
pub mod dc_power_detector;
pub mod iq;
pub mod power;
pub mod power_detector;

pub(crate) mod gain;

pub(crate) mod sar;
