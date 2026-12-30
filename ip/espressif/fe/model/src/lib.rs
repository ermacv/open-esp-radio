//! Host models of the radio's front end over the journal of register accesses: each holds what its
//! device holds now and answers the reads of its words.
//!
//! - [`pbus`]: the parallel bus to the RF circuits, its force test and its results;
//! - [`pbus_memory`]: the memory of the tables that it plays;
//! - [`estimator`]: the estimator of the receiver's I and Q, which reads the levels PBUS forces;
//! - [`frequency`]: the synthesizer's memory and the channel's switch;
//! - [`power_detector`]: the power detector's converter, which reads the codes PBUS forces;
//! - [`readiness`]: when a measurement of the last four reads ready;
//! - [`transmit_dc_offset`]: the measurement of the transmitter's DC offset.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod estimator;
pub mod frequency;
pub mod pbus;
pub mod pbus_memory;
pub mod power_detector;
pub mod readiness;
pub mod transmit_dc_offset;
