#![cfg(target_arch = "riscv32")]
#![no_std]
#![forbid(unsafe_code)]

//! A radio with a Wi-Fi station on the ESP32-S31, put together: what an image's start gives its places, its
//! lines and its tasks.
//!
//! It is written over the interrupt table of the image ([`Table`]), which says which line and which level a
//! source has, so it names no line and no token. See the README.

#[cfg(feature = "access-point")]
pub mod access_point;
mod draws;
mod memory;
mod numbers;
pub mod own_stops;
mod parts;
mod port;
mod session;
pub mod station;
#[cfg(feature = "station-and-access-point")]
pub mod station_and_access_point;

pub use memory::*;
pub use numbers::*;
/// Where the network runs, as the image's [`Table`] says it.
pub use oer_protocols_ieee80211_core_datapath::network::{BelowTheLevel, OnItsOwnHart};
pub use oer_protocols_ieee80211_runtime::handles::Radio;
pub use oer_protocols_ieee80211_runtime::secret::Asker;
pub use oer_protocols_ieee80211_runtime::station_alone::chains::Chains;
pub use parts::{Identity, Random, SessionParts, split};
pub use port::{CountedAsks, checks_the_network_s_place};
pub use session::*;
