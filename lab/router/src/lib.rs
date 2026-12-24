//! The stand (README.md): the owner's stand file, the OpenWrt lab router
//! that serves the stand's access point, and the SSH that reaches it.
//!
//! Every value of the stand file that is secret (an SSID, the SSH target, an
//! interface name, a passphrase) and every full MAC address stays out of
//! messages, errors and `Debug`.
#![expect(clippy::string_slice, reason = "the sites are the host line's debt")]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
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

pub mod fixtures;

pub mod channel;
pub mod credentials;
pub mod mac;
pub mod monitor;
pub mod router;
pub mod ssh;
pub mod station;
pub mod station_wpa2;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
