//! Periodic calibration and power-tracking state machines.

pub mod decision;
pub mod i2c;
pub(crate) mod parameters;
pub(crate) mod power;
pub(crate) mod rfpll;

// Value results of the tracking pass that protocol owners report. The
// pass's procedures stay crate-private.
pub use decision::{
    Branch, CalibrationBranches, Decided, Measured, TrackingDecision, TrackingInputs,
};
pub use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Temperature, TemperatureShift,
};
pub use parameters::{
    CalibrationProgress, Commit, PhyParamTrackingOutcome, TxPowerProgress, Updated,
};
