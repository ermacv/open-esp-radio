#![no_std]
#![forbid(unsafe_code)]

//! Trace records of observed events: caller-owned record buffers and their
//! description on the host.
//!
//! [`Record`] keeps an event's kind, time and words, and [`oldest_first`]
//! orders a caller's slice of them. The events and the observer an owner
//! reports them to are `oer-portable-records-contracts-observer`'s. This crate
//! has no global recorder, placement, persistence or boot policy.

mod decode;
mod store;
pub mod tune;

pub use decode::{Described, Describer, EventSet};
pub use store::{Record, oldest_first};

#[cfg(test)]
mod tests;
