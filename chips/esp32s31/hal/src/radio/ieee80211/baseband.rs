//! ESP32-S31 system Wi-Fi/baseband control used by the open PHY.
//!
//! `MODEM_SYSCON` is owned by the custom affine radio route. This module owns
//! the instruction-evidenced operation order over that closed PAC capability.

use crate::{radio::modem::WifiBasebandAgcUpdate, radio::phy::RadioPhyRegisters};

/// Clear the shared Wi-Fi control state before the open cold transition.
///
/// SOURCE\[`libphy.a[phy_init.o]::register_chipv7_phy`, size `0x1e6`].
/// Complete ROM `phy_wifi_enable_set` independently identifies the Wi-Fi
/// enable control; the other cleared control remains semantically unknown.
pub fn prepare_cold_start<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.clear_cold_start_wifi_control();
}

/// Apply the single low update bit used by complete ROM `phy_bb_reg_init`.
pub fn set_baseband_init_control<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.set_bb_agc_update_mode(WifiBasebandAgcUpdate::Initialization);
}

/// Apply complete ROM `phy_wifi_enable_set(1)`.
pub fn enable_wifi<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.set_wifi_baseband_enabled(
        oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Enabled,
    );
}

/// Apply complete ROM `phy_wifi_enable_set(0)`.
pub fn disable_wifi<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.set_wifi_baseband_enabled(
        oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Disabled,
    );
}

/// Apply the final system-register update from ROM `phy_bb_agc_reg_update`.
pub fn enable_agc_register_update<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.set_bb_agc_update_mode(WifiBasebandAgcUpdate::RegisterUpdatesEnabled);
}

/// Apply complete ROM `phy_mac_enable_bb`.
///
/// SOURCE\[rev0 ROM `phy_mac_enable_bb` at `0x2f82_7836`, size `0x2a`].
/// The three separate calls deliberately preserve its three fresh RMW edges.
pub fn enable_mac_baseband<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.enable_mac_baseband();
}

#[cfg(test)]
mod tests {
    use oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;

    #[test]
    fn the_wifi_atoms_write_their_enable() {
        for fill in [0, u32::MAX] {
            crate::radio::phy::registers::host::with_registers(fill, |registers| {
                super::enable_wifi(registers);
                let enable = registers
                    .peripherals
                    .modem_syscon_radio
                    .read_wifi_bb_cfg()
                    .wifi_enable();
                assert_eq!(enable, WifiEnable::Enabled);
                super::disable_wifi(registers);
                let enable = registers
                    .peripherals
                    .modem_syscon_radio
                    .read_wifi_bb_cfg()
                    .wifi_enable();
                assert_eq!(enable, WifiEnable::Disabled);
            });
        }
    }
}
