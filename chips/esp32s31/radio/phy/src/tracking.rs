//! Periodic calibration and power-tracking state machines.

pub(crate) mod calibration;
pub mod decision;
pub mod i2c;
pub(crate) mod parameters;
pub(crate) mod power;
pub(crate) mod rfpll;

pub(crate) mod temperature;

/// Terminal shared-PHY policy and its required hardware postcondition.
pub mod fail_stop;

// Value results of the tracking pass that protocol owners report. The
// pass's procedures stay crate-private.
pub use decision::{
    Branch, CalibrationBranches, Decided, Measured, TrackingDecision, TrackingInputs,
};
pub use parameters::{
    CalibrationProgress, Commit, PhyParamTrackingOutcome, TxPowerProgress, Updated,
};
pub use temperature::{
    Acquisition as TemperatureAcquisition, Observation as TemperatureObservation, Temperature,
    TemperatureShift,
};
