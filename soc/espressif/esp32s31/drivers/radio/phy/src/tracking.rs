//! Periodic calibration and power-tracking state machines.

pub mod decision;
pub mod i2c;
pub(crate) mod parameters;
pub(crate) mod power;
pub(crate) mod rfpll;

// Value results of the tracking pass that protocol owners report. The
// pass's procedures stay crate-private.
pub use decision::{
    Branch, Busy, CalibrationBranches, Common, Decided, Measured, TrackingDecision, TrackingInputs,
};
pub use parameters::{
    CalibrationProgress, Commit, CommonProgress, PhyParamTrackingOutcome, TxPowerProgress, Updated,
};
