#![no_std]
// A forgotten owner never releases what it holds, such as a modem clock lease,
// so radio ownership must end in `Drop`.

//! ESP32-S31 register transactions and affine radio ownership.
//!
//! Each first-level module uses those before it in this order alone:
//!
//! - [`types`]: values, without access to a register; [`places`]: where the chip's blocks lie;
//!   [`power`]: the accounting of the modem's clocks, and sleep;
//! - [`peripherals`]: the ordinary blocks;
//! - [`radio`]: the radio's partitions and their root ([`radio::partitions`]), the domain that the
//!   protocols share ([`radio::domain`]), what an operation of the PHY is lent ([`radio::owner`]),
//!   and the MAC's client ([`radio::ieee80211::client`]);
//! - [`system`]: the root ([`system::root`]), which claims the chip once and splits the PAC's
//!   partitions among all of these, the bootstrap's owners, the harts and the platform's port.
//!
//! A protocol's policy and an executor's waits belong to the protocol's and the runtime's crates.

#[cfg(any(test, all(feature = "test-support", not(target_arch = "riscv32"))))]
extern crate std;

#[cfg(any(test, feature = "test-support"))]
extern crate alloc;

pub mod places;
pub mod power;
pub mod radio;
pub mod system;
pub mod types;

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
