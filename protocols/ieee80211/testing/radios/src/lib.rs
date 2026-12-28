#![expect(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "the levels are a test's, and what they check is an assertion"
)]
#![no_std]
#![forbid(unsafe_code)]

//! Whole radios of ours for a host test: the controller with its roles over the real lanes, and at their other
//! end the radio's level, over the reference model of a port.
//!
//! The level is one of two ([`stand::Radio`]): the test's own ([`scripted`]), which does one thing at a time, or
//! the data engine with the installation's machine over the model ([`engine`]), a pass at a time. A radio has a
//! station ([`stand`]), an access point ([`own`]) or both ([`mod@both`]). What it hears is the test's network
//! ([`network`]), or another radio over one air ([`ether`]); what stands behind its engine is the caller's
//! ([`engine::Behind`]). The curve engine of a radio with an access point is another task's ([`curve`]).

extern crate std;

#[macro_use]
mod passes;
pub mod both;
pub mod curve;
pub mod engine;
pub mod ether;
pub mod network;
pub mod own;
pub mod rules;
pub mod scripted;
pub mod stand;
