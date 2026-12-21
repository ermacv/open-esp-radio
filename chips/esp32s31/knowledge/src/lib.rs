//! ESP32-S31 chip knowledge: the tables and pure functions the HAL, the
//! drivers and the host tools share, without hardware access.
//!
//! - [`ieee802154`]: the IEEE 802.15.4 receive sensitivity and RSSI
//!   compensation.
//! - [`tx_power`]: the BTBB provider's transmit-power levels.
//! - [`memory`]: the memory map's MMU windows and the MMU's page, rendered
//!   from the chip facts by the build recipe, read by the HAL and the
//!   PSRAM controller's IP block.
//! - [`devices`]: where the chip's layers wire the devices beside the SoC,
//!   rendered from the chip facts, read by the drivers that join a device
//!   to its port.
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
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

/// Hardware-free modem clock profile.
pub mod modem_clock;

pub mod ieee802154;

pub mod tx_power;

/// The flash and PSRAM MMU windows, each its virtual addresses, and the
/// MMU's page, rendered from the chip facts by the build recipe.
pub mod memory {
    include!(concat!(env!("OUT_DIR"), "/memory.rs"));
}

/// Where the chip's part, module and board wire the devices beside the
/// SoC: each device's chip select on its memory controller's command port,
/// rendered from the chip facts by the build recipe.
pub mod devices {
    /// One of a memory controller's command port's two chip selects.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum ChipSelect {
        /// Chip select 0.
        Zero,
        /// Chip select 1.
        One,
    }

    include!(concat!(env!("OUT_DIR"), "/devices.rs"));
}

#[cfg(test)]
extern crate std;
