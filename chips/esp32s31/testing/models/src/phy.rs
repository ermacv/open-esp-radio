//! The PHY's blocks as device models for the journal of register
//! accesses, read by the HAL's tests, the PHY's and the vendor's runs:
//! each model holds what its device holds now and answers the reads of
//! its words; [`devices`] routes a run's accesses to them by region.

pub mod baseband;
pub mod devices;
pub mod frequency;
pub mod iq_estimator;
pub mod memory;
pub mod pbus;
pub mod power_detector;
pub mod temperature;
