#![no_std]
// A forgotten owner never releases what it holds, such as a modem clock lease,
// so radio ownership must end in `Drop`.

//! ESP32-S31 register transactions and affine radio ownership.
//!
//! [`root`] claims the chip once and splits the PAC's partitions by domain:
//! the bootstrap's owners ([`boot`]), the platform's chip bindings
//! ([`platform`], [`cores`]), the ordinary peripheral blocks
//! ([`peripherals`]) and the protocol-neutral radio root, which composes the
//! radio partitions into exclusive protocol routes. [`domain`] holds the
//! shared radio partitions and PHY state of concurrently running protocols,
//! owned by value by the radio system. [`owner`] holds the running Wi-Fi MAC
//! owner and grants bounded capabilities; [`ieee80211::client`] brings Wi-Fi
//! up as a client of the radio domain.
//! [`phy`], [`ieee80211`], [`bluetooth`] and [`ieee802154`] implement domain
//! operations through those capabilities. [`memory`] holds the DMA memory
//! core. [`types`] exposes value contracts without granting PAC access.
//! Protocol policy and executor waits belong to their respective protocol
//! and runtime crates.

#[cfg(any(test, all(feature = "test-support", not(target_arch = "riscv32"))))]
extern crate std;

#[cfg(any(test, feature = "test-support"))]
extern crate alloc;

use core::future::Future;

use crate::radio::phy::RadioPhyRegisters;

pub mod power;
pub mod radio;
pub mod system;
pub mod types;

#[cfg(test)]
pub(crate) use system::owner::phy_pac_mut;
pub(crate) use system::owner::{phy_blocks, phy_blocks_mut};

/// The memory layouts the radio hardware reads and writes in RAM, from the
/// PAC: the protocol layers above reach them through these types only.
pub use oer_soc_espressif_esp32s31_pac::layouts;

/// The rates of the clock sources that the chip fixes, the crystal's among them, from the PAC: what
/// may not depend on it reads them here.
pub use oer_soc_espressif_esp32s31_pac::clock_sources;

/// The names of the analog registers behind the I2C master, from the PAC: their addresses, their
/// fields and the fields' values, for the drivers that write them over the bus.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c;

#[doc(hidden)]
pub use oer_soc_espressif_family_contracts_layout::section;

pub mod peripherals;
