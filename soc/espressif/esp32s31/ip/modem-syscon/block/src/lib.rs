#![no_std]
#![forbid(unsafe_code)]

//! `MODEM_SYSCON`: the keeper of the clocks and resets of the modem's blocks, a device a
//! partition of the PAC:
//!
//! - [`ModemGates`]: every block's clock gates, the maps by which the PMU's states gate them, and
//!   the analog-I2C master's source;
//! - [`ModemResets`]: the blocks' reset lines, each lent to its block;
//! - [`BasebandConfig`]: the Wi-Fi baseband's settings, which lie in this block and are the PHY's.
//!
//! An operation is what the block does in one act: which module is held, and so which gate has to
//! stand open, is its caller's. No operation waits: a gate and a line take effect with their write.
//! The words answer only behind the open register bus of the modem
//! (`HP_SYS_CLKRST.MODEM_CTRL0`), which is another block's.

#[cfg(test)]
extern crate std;

mod baseband;
mod gates;
mod resets;
#[cfg(test)]
mod tests;

pub use baseband::{AgcUpdate, BasebandConfig};
pub use gates::{Gates, ModemGates, ShutModemGates};
/// The 40 MHz state that [`BasebandConfig::set_40mhz`] takes.
pub use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital;
/// The states of the baseband and of the MAC's side of it that [`BasebandConfig::set_wifi`] and
/// [`BasebandConfig::set_mac_side`] take.
pub use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::{Bit28Opaque, WifiEnable};
/// What the block's words stand on, the states of a gate and the sources of the analog master that [`ModemGates`] takes.
pub use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    modem_syscon::{clk_conf::ClkI2cMstSel160m, clocks},
};
pub use resets::{ModemResets, WifiMacLine, wifi_mac_line};

use oer_portable_machine_mmio::At;
use oer_soc_espressif_esp32s31_pac::instances;

/// The block's place in the chip: its instance's base.
pub type Placed = At<instances::ModemSyscon>;
