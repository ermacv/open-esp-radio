//! The LAB service: one process per host owns the stand's queue, its leases
//! and every access to the leased hardware; `cargo fw`, `cargo hil` and
//! `cargo stand` are its clients over one Unix socket (`oer_lab_client`).
//!
//! The service keeps the scheduler of `oer-lab-arbiter`: who is granted
//! what, and which resources must be recovered first. Its drivers
//! ([`service::Drivers`]) run the operations and the recoveries.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

mod laptop;
mod observer;
mod phone;
pub mod router;
pub mod run;
mod second;
pub mod service;
pub mod stand;
