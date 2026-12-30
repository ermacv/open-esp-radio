//! The PHY's own fields that hold power, an enable or a reset: the
//! registration sets them, and the PHY's take-down writes each to its
//! named off value. What the registration writes as configuration (the
//! AGC update mode, the 40 MHz state, the tick's target) is left for the
//! next take, which writes it.
//!
//! SOURCE: the writers are `BasebandConfig`'s `set_wifi` and
//! `set_mac_side` (`enable_mac_baseband`,
//! ROM_REV0_PHY_FREQUENCY_CHANNEL) and `enable_frontend_baseband_power`
//! (`phy_open_fe_bb_clk`, BLOB_ROM_S31_PMU_ACTIVE_CK_LOW4: bit 22 of
//! `HP_ACTIVE_HP_CK_POWER`); the vendor never takes them down.
//! `RF_PWC.XPD_RF_CIRCUIT` is the close's (`power_off_rf_circuits`).

#![forbid(unsafe_code)]

use oer_portable_machine_mmio::RegisterOwner as _;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{BasebandConfig, Bit28Opaque, WifiEnable};
use oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower;

use crate::registers::access::{SharedPhyAccess, clocked_blocks_mut};
use oer_soc_espressif_esp32s31_hal::radio::clocks::WithPhy;
use oer_soc_espressif_esp32s31_hal::radio::partitions::RadioPhyPeripherals;
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;

/// Write the PHY's own power, enable and reset fields off: the Wi-Fi
/// baseband and the MAC's baseband interface disabled
/// (`MODEM_SYSCON.WIFI_BB_CFG.WIFI_ENABLE`, `BIT_28_OPAQUE`), the baseband's
/// analog-I2C power off (`PMU.HP_ACTIVE_HP_CK_POWER.HP_ACTIVE_XPD_BB_I2C`). The take-down's
/// writes after the close's edges, while the modem's bus is clocked.
pub fn switch_off(registers: &mut impl SharedPhyAccess) {
    let (blocks, phy) = clocked_blocks_mut(registers);
    switch_off_parts(blocks, phy);
}

fn switch_off_parts<P: RadioPlaces>(blocks: &mut RadioPhyPeripherals<P>, phy: &WithPhy) {
    let mut baseband = BasebandConfig::new(blocks.modem_syscon_radio.opened(phy));
    baseband.set_wifi(WifiEnable::Disabled);
    baseband.set_mac_side(Bit28Opaque::Disabled);
    ActivePower::new(blocks.pmu_active_ck_power.lent()).disable_frontend_baseband_i2c_power();
}

#[cfg(test)]
mod tests;
