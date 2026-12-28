//! Host models of the radio's front end over the journal of register accesses: each holds what its
//! device holds now and answers the reads of its words.
//!
//! - [`pbus`]: the parallel bus to the RF circuits, its force test and its results;
//! - [`pbus_memory`]: the memory of the tables that it plays;
//! - [`estimator`]: the estimator of the receiver's I and Q, which reads the levels PBUS forces.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod estimator;
pub mod pbus;
pub mod pbus_memory;
