//! Route-owned MODEM_SYSCON radio clock, reset and baseband control.
//!
//! Register geometry remains in the generated PAC. This module publishes only
//! semantic operations through the affine radio route and preserves every
//! vendor RMW edge and protocol-specific order.

#![forbid(unsafe_code)]

use oer_soc_espressif_esp32s31_pac::modem_syscon::{
    clk_conf::ClkI2cMstSel160m,
    wifi_bb_cfg::{Bit28Opaque, WifiEnable},
};

use crate::radio::phy::RadioPhyRegisters;

/// The Wi-Fi baseband AGC update of `MODEM_SYSCON.WIFI_BB_CFG`: what each
/// of the vendor's two procedures ORs into bits 13:11, the others kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WifiBasebandAgcUpdate {
    /// Complete rev0 ROM `phy_bb_reg_init`: bit 11 alone (`| 0x800`).
    Initialization,
    /// Complete rev0 ROM `phy_bb_agc_reg_update`: bits 11 to 13
    /// (`| 0x3800`).
    RegisterUpdatesEnabled,
}

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    #[doc(hidden)]
    pub fn prepare_modem_syscon_clock_map(&mut self) {
        super::ops::prepare_modem_syscon_clock_map(&mut self.peripherals.modem_syscon_clocks);
    }

    /// Write the analog-I2C master's source select.
    pub(crate) fn set_phy_i2c_master_source(&mut self, source: ClkI2cMstSel160m) {
        super::ops::restore_phy_i2c_160mhz_source(
            &mut self.peripherals.modem_syscon_clocks,
            source,
        );
    }

    #[doc(hidden)]
    pub fn enable_wifi_mac_clocks(&mut self) {
        super::ops::enable_wifi_mac_clocks(&mut self.peripherals.modem_syscon_clocks);
    }

    /// The line that holds the Wi-Fi MAC's block in its reset, lent.
    ///
    /// SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS, S31_MODEM_SYSCON_STRUCT.
    pub(crate) fn wifi_mac_reset_line(
        &mut self,
    ) -> crate::radio::ieee80211::registers::MacResetLine<'_, P::ModemSyscon> {
        self.peripherals.modem_syscon_resets.lend().wifi_mac
    }

    pub fn clear_cold_start_wifi_control(&mut self) {
        super::ops::clear_cold_start_wifi_control(&mut self.peripherals.modem_syscon_radio);
    }

    pub(crate) fn set_wifi_baseband_enabled(&mut self, enable: WifiEnable) {
        super::ops::set_wifi_baseband_enable(&mut self.peripherals.modem_syscon_radio, enable);
    }

    pub fn set_bb_agc_update_mode(&mut self, mode: WifiBasebandAgcUpdate) {
        super::ops::set_wifi_baseband_agc_update_mode(
            &mut self.peripherals.modem_syscon_radio,
            mode,
        );
    }

    pub(crate) fn set_mac_baseband_enabled(&mut self, enable: Bit28Opaque) {
        super::ops::set_mac_baseband_enable(&mut self.peripherals.modem_syscon_radio, enable);
    }

    pub fn enable_mac_baseband(&mut self) {
        self.set_mac_baseband_enabled(Bit28Opaque::Enabled);
        self.set_wifi_baseband_enabled(WifiEnable::Disabled);
        self.set_wifi_baseband_enabled(WifiEnable::Enabled);
    }
}
