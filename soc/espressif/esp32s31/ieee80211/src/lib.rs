#![cfg(target_arch = "riscv32")]
#![no_std]
#![forbid(unsafe_code)]

//! A radio with a Wi-Fi station on the ESP32-S31, put together: what an image's start gives its places, its
//! lines and its tasks.
//!
//! It is written over the interrupt table of the image ([`Table`]), which says which line and which level a
//! source has, so it names no line and no token. See the README.

mod channels;
mod level;
mod memory;
mod network;
mod numbers;
mod parts;
mod station;

pub use channels::{Scan, ScanRefused, Scanning, scanned, wide};
pub use level::{Start, radio_level};
pub use memory::*;
pub use network::Net;
pub use numbers::*;
/// Where the network runs, as the image's [`Table`] says it.
pub use oer_protocols_ieee80211_core_datapath::network::{BelowTheLevel, OnItsOwnHart};
pub use oer_protocols_ieee80211_runtime::secret::Asker;
pub use oer_protocols_ieee80211_runtime::station_alone::chains::Chains;
pub use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::seen;
pub use parts::{Identity, Random, SessionParts, split};
pub use station::*;
