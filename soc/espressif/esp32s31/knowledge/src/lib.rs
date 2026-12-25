//! ESP32-S31 chip knowledge: the tables and pure functions the HAL, the
//! drivers and the host tools share, without hardware access.
//!
//! - [`ieee802154`]: the IEEE 802.15.4 receive sensitivity and RSSI
//!   compensation.
//! - [`tx_power`]: the BTBB provider's transmit-power levels.
//! - [`supply`]: a voltage, and the voltages a device runs at.
//! - [`memory`]: the memory map's MMU windows and the MMU's page, rendered
//!   from the chip facts by the build recipe, read by the HAL and the
//!   PSRAM controller's IP block.
//! - [`devices`]: where the chip's layers wire the devices beside the SoC,
//!   the voltages they run at and the mode the boot reads the flash in,
//!   rendered from the chip facts, read by the drivers that join a device to
//!   its port and by the bootstrap's profile.
//! - [`modem_clock`]: the hardware-free modem clock profile.
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// Hardware-free modem clock profile.
pub mod modem_clock;

pub mod ieee802154;

pub mod tx_power;

pub mod bias;
pub mod supply;

/// The flash and PSRAM MMU windows, each its virtual addresses, and the
/// MMU's page, rendered from the chip facts by the build recipe.
pub mod memory {
    include!(concat!(env!("OUT_DIR"), "/memory.rs"));
}

/// Where the chip's part, module and board wire the devices beside the
/// SoC: each device's chip select on its memory controller's command port,
/// the voltages the PSRAM runs at, and the mode the boot reads the flash in,
/// rendered from the chip facts by the build recipe.
pub mod devices {
    use oer_portable_bus_contracts_command_port::{ChipSelectLine, SpiMode};

    use crate::supply::{Microvolts, SupplyRange};

    include!(concat!(env!("OUT_DIR"), "/devices.rs"));
}

#[cfg(test)]
extern crate std;
