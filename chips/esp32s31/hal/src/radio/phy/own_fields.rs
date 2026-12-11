//! The PHY's own fields that hold power, an enable or a reset: the
//! registration sets them, and the PHY's take-down writes each to its
//! named off value. What the registration writes as configuration (the
//! AGC update mode, the 40 MHz state, the tick's target) is left for the
//! next take, which writes it.
//!
//! SOURCE: the writers are this HAL's `power_on_analog_i2c` and
//! `release_analog_i2c_reset` (TSENS's SAR-I2C acquire,
//! BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW), `set_wifi_baseband_enable` and
//! `set_mac_baseband_enable` (`enable_mac_baseband`,
//! ROM_REV0_PHY_FREQUENCY_CHANNEL) and `enable_frontend_baseband_power`
//! (`phy_open_fe_bb_clk`, BLOB_ROM_S31_PMU_ACTIVE_CK_LOW4: bit 22 of
//! `HP_ACTIVE_HP_CK_POWER`); the vendor never takes them down.
//! `RF_PWC.XPD_RF_CIRCUIT` is the close's (`power_off_rf_circuits`).

#![forbid(unsafe_code)]

use oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::{Bit28Opaque, WifiEnable};

use crate::radio::modem::ops;
use crate::radio::phy::registers::{RadioPhyParts, RadioPlacement};
use crate::system::owner::{SharedPhyAccess, phy_blocks_mut};

/// Write the PHY's own power, enable and reset fields off: the analog-I2C
/// peripheral's reset asserted and its power off
/// (`PMU.ANA_PERI_PWR_CTRL.RSTB_PERIF_I2C`, `XPD_PERIF_I2C`), the Wi-Fi
/// baseband and the MAC's baseband interface disabled
/// (`MODEM_SYSCON.WIFI_BB_CFG.WIFI_ENABLE`, `BIT_28_OPAQUE`), the baseband's
/// analog-I2C power off (`PMU.HP_ACTIVE_HP_CK_POWER.HP_ACTIVE_XPD_BB_I2C`). The take-down's
/// writes after TSENS's release, while the modem's bus is clocked.
pub fn switch_off(registers: &mut impl SharedPhyAccess) {
    switch_off_parts(phy_blocks_mut(registers));
}

fn switch_off_parts<P: RadioPlacement>(blocks: &mut RadioPhyParts<P>) {
    ops::assert_analog_i2c_reset(&mut blocks.pmu_radio);
    ops::power_off_analog_i2c(&mut blocks.pmu_radio);
    ops::set_wifi_baseband_enable(&mut blocks.modem_syscon_radio, WifiEnable::Disabled);
    ops::set_mac_baseband_enable(&mut blocks.modem_syscon_radio, Bit28Opaque::Disabled);
    blocks.active_power.disable_frontend_baseband_i2c_power();
}

#[cfg(test)]
mod tests;
