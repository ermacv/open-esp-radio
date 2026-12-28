//! Owned ESP32-S31 PHY/baseband configuration leaves.
//!
//! The operations in this module preserve every fresh-read update from the
//! complete rev0 ROM and pinned `libphy.a` bodies while delegating register
//! layout and legal field images to the generated PAC.

#![forbid(unsafe_code)]

use crate::{phy_blocks_mut, system::owner::SharedPhyAccess};

pub mod ops;

/// Configure the fourteen-edge baseband TX-power tracking leaf.
///
/// Basis: complete pinned
/// `libphy.a[phy_reg.o]::phy_bb_txpwr_track`, size `0xf4`.
pub fn configure_tx_power_tracking(
    registers: &mut impl SharedPhyAccess,
    tracking: crate::types::PhyTxPowerTracking,
) {
    ops::configure_tx_power_tracking(
        &mut phy_blocks_mut(registers).phy_baseband_config_oracle,
        tracking,
    );
}

/// Configure the PHY I²C TX-rate fields.
///
/// Complete rev0 ROM `phy_i2c_txrate_init` at `0x2f82_86d0`, size `0x38`,
/// performs these two rate updates, then dispatches to complete pinned
/// `phy_txgain_comp_pacfg_new(1)`, which is the front end's.
pub fn configure_i2c_tx_rate(registers: &mut impl SharedPhyAccess) {
    ops::configure_i2c_tx_rate(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Configure the baseband watchdog and enable its hardware BB reset action.
/// The interrupt gate is preserved. Hardware resets BB on timeout; the reset
/// extent is not measured. SOURCE: ROM_REV0_BB_WATCHDOG_LANES_20261026.
///
/// Basis: complete rev0 ROM `phy_bb_wdg_cfg` at `0x2f82_7860`, size `0x2c`.
pub fn configure_watchdog(registers: &mut impl SharedPhyAccess) {
    ops::configure_watchdog(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Enable the four recovered automatic noise-floor controls.
///
/// Basis: complete rev0 ROM `phy_noise_floor_auto_set` at `0x2f82_7d3c`,
/// size `0x36`.
pub fn configure_noise_floor_auto(registers: &mut impl SharedPhyAccess) {
    ops::configure_noise_floor_auto(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// The image of channel 14's field that `phy_chan14_mic_cfg_new` writes at
/// a channel switch: one for channel 14, another for every other channel.
/// Cited configuration: what the field does is not established.
///
/// SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: for channel 14 it
/// stores `(word & 0xffff9fff) | 0x2000` to `WIFI_BB + 0x400` (bits 14:13 =
/// 1); for any other channel `word | 0x6000` (bits 14:13 = 3). Its caller
/// `phy_chip_set_chan` runs it only with `phy_param[38]` set
/// (BLOB_LIBPHY_CHANNEL_14_BRANCH_20261212).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannel14Field {
    /// Channel 14: bits 14:13 = 1.
    Channel14,
    /// Any other channel: bits 14:13 = 3, as `phy_bb_reg_init` leaves them.
    OtherChannel,
}

/// Write channel 14's field of `WIFI_BB + 0x400` (`phy_chan14_mic_cfg_new`'s
/// word), every other lane kept.
pub fn configure_channel_14_field(registers: &mut impl SharedPhyAccess, field: PhyChannel14Field) {
    ops::configure_channel_14_field(
        &mut phy_blocks_mut(registers).phy_baseband_config_oracle,
        field,
    );
}

/// Apply the complete baseband register initialization leaf.
///
/// Complete rev0 ROM `phy_bb_reg_init` at `0x2f82_79c6`, size `0x140`,
/// supplies all local writes. Calls to the already owned NRX and platform
/// baseband-control leaves remain at their original positions.
pub fn initialize_baseband(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::initialize_baseband(phy_blocks_mut(registers));
}

/// The baseband's first write of complete rev0 ROM `phy_tx_paon_set` at `0x2f82_764c`, size `0x78`:
/// its control. The front end's first follows it.
pub fn configure_tx_pa_on_control(registers: &mut impl SharedPhyAccess) {
    ops::configure_tx_pa_on_control(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// The baseband's table and timing of complete rev0 ROM `phy_tx_paon_set`, between the front end's
/// first write and its last two.
pub fn configure_tx_pa_on_table(registers: &mut impl SharedPhyAccess) {
    ops::configure_tx_pa_on_table(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

#[cfg(test)]
mod tests;
