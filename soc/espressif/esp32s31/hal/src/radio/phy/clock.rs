//! Owned ESP32-S31 internal PHY clock-gate leaves.
//!
//! Platform clock/reset and power policy stay in the integration layer. This
//! module only sequences radio-internal registers.

use crate::{phy_blocks_mut, system::owner::SharedPhyAccess};

pub mod ops;

/// Observe the FE calibration/capture gate without changing it.
pub fn calibration_clock_enabled(
    registers: &mut impl crate::system::owner::SharedPhyAccess,
) -> bool {
    ops::calibration_clock_enabled(&crate::phy_blocks_mut(registers).phy_clock_oracle)
}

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

/// Apply complete pinned `libphy.a[phy_init.o]::phy_close_fe_bb_clk`.
pub fn close_frontend_baseband(registers: &mut impl SharedPhyAccess) {
    ops::close_frontend_baseband_clocks(&mut phy_blocks_mut(registers).phy_clock_oracle);
}

#[cfg(test)]
mod tests;
