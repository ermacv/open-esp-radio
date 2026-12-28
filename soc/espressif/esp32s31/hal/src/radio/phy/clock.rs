//! Owned ESP32-S31 internal PHY clock-gate leaves.
//!
//! Platform clock/reset and power policy stay in the integration layer. This
//! module only sequences radio-internal registers.

use crate::{phy_blocks_mut, system::owner::SharedPhyAccess};

pub mod ops;

/// Clear the shared Wi-Fi enable bit as RF shutdown does.
///
/// SOURCE\[BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907]. This is one preserving
/// register transaction that keeps every other `WIFI_BB_CFG` bit; it must not
/// be decomposed into role-level toggles.
pub fn clear_rf_baseband_control(registers: &mut impl SharedPhyAccess) {
    phy_blocks_mut(registers)
        .modem_syscon_radio
        .set_wifi(oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Disabled);
}

/// The baseband's part of complete rev0 ROM `phy_open_fe_bb_clk`, after the front end's two writes.
pub fn open_baseband(registers: &mut impl SharedPhyAccess) {
    ops::open_baseband(&mut phy_blocks_mut(registers).phy_clock_oracle);
}

/// The baseband's part of complete pinned `libphy.a[phy_init.o]::phy_close_fe_bb_clk`, after the
/// front end's two writes.
pub fn close_baseband(registers: &mut impl SharedPhyAccess) {
    ops::close_baseband(&mut phy_blocks_mut(registers).phy_clock_oracle);
}

#[cfg(test)]
mod tests;
