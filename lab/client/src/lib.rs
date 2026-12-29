//! A client of the LAB service, the one owner of the stand's leases and
//! hardware: the IPC protocol ([`protocol`]), the connection a command
//! holds its lease by ([`client`]), the owner it acts under ([`owner`]) and
//! how long a session's end may take ([`grace`]). The records the protocol carries are
//! `oer-lab-records`'. `cargo fw` and `cargo hil` reach the service
//! through this crate and those records alone; the service's scheduler and
//! drivers stay out of their builds.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod client;
pub mod grace;
pub mod line;
pub mod owner;
pub mod protocol;
pub mod shown;
