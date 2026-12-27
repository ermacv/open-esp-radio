//! The host on the other end of the device's Ethernet wire: a network core of
//! our own that leases the device its address and talks to its echoes, and the
//! cases it is put through.
//!
//! The wire is a [`Device`]: the board over the HIL link in the scenarios'
//! programs ([`board`]), and the image's own composition in memory in the image's tests.
#![forbid(unsafe_code)]

pub mod board;
pub mod cases;
mod host;

pub use host::{ADDRESS, Case, Device, Host, ON_THE_WAY, with_host, with_host_of};
