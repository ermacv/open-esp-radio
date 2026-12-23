//! The host on the other end of the device's Ethernet wire: a network core of
//! our own that leases the device its address and talks to its echoes, and the
//! cases it is put through.
//!
//! The wire is a [`Device`]: the board over the HIL link in the scenario's
//! program, and the image's own composition in memory in the image's tests.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod cases;
mod host;

pub use host::{ADDRESS, Case, Device, Host, with_host};
