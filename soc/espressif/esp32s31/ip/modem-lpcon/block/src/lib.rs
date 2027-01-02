#![no_std]
#![forbid(unsafe_code)]

//! `MODEM_LPCON`: the keeper of the clocks of the modem's low-power side, a device a partition of
//! the PAC:
//!
//! - [`LowPowerGates`]: the gates of the analog-I2C master, of the coexistence and of Wi-Fi's
//!   power domain, one word;
//! - [`LowPowerSources`]: the source of Wi-Fi's low-power clock, and the maps by which the PMU's
//!   states gate the side's clocks;
//! - [`PhyTick`]: the tick that the modem's power side counts by the crystal.
//!
//! An operation is what the block does in one act: when a gate has to stand open is its caller's.
//! No operation waits. The words answer only behind the open register bus of the modem
//! (`HP_SYS_CLKRST.MODEM_CTRL0`), which is another block's.

#[cfg(test)]
extern crate std;

mod gates;
mod sources;
#[cfg(test)]
mod tests;
mod tick;

pub use gates::{LowPowerGates, ShutLowPowerGates};
/// What the block's words stand on, and the states of a gate that [`LowPowerGates`] takes.
pub use oer_soc_espressif_esp32s31_pac::{dictionaries::ClockGate, modem_lpcon::clocks};
pub use sources::{LowPowerSources, WifiSource};
pub use tick::PhyTick;

use oer_portable_machine_mmio::At;
use oer_soc_espressif_esp32s31_pac::instances;

/// The block's place in the chip: its instance's base.
pub type Placed = At<instances::ModemLpcon>;
