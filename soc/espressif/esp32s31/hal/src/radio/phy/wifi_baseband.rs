//! The PHY's writes of `MODEM_SYSCON.WIFI_BB_CFG`, each a vendor `phy_*`
//! function's. At the vendor every writer of the word is the PHY's; the
//! Wi-Fi layer reaches it only through the PHY
//! (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214).

use oer_soc_espressif_esp32s31_ip_modem_syscon_block::AgcUpdate;
use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::{Bit28Opaque, WifiEnable};

use crate::radio::phy::RadioPhyRegisters;

/// Clear the shared Wi-Fi control state before the open cold transition.
///
/// SOURCE\[`libphy.a[phy_init.o]::register_chipv7_phy`, size `0x1e6`].
/// Complete ROM `phy_wifi_enable_set` independently identifies the Wi-Fi
/// enable control; the other cleared control remains semantically unknown.
pub fn prepare_cold_start<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers.peripherals.modem_syscon_radio.clear_cold_start();
}

/// Apply the single low update bit used by complete ROM `phy_bb_reg_init`.
pub fn set_baseband_init_control<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers
        .peripherals
        .modem_syscon_radio
        .set_agc_update(AgcUpdate::Initialization);
}

/// Apply complete ROM `phy_wifi_enable_set(1)`.
pub fn enable_wifi<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers
        .peripherals
        .modem_syscon_radio
        .set_wifi(WifiEnable::Enabled);
}

/// Apply complete ROM `phy_wifi_enable_set(0)`.
pub fn disable_wifi<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    registers
        .peripherals
        .modem_syscon_radio
        .set_wifi(WifiEnable::Disabled);
}

/// Apply complete ROM `phy_mac_enable_bb`.
///
/// SOURCE\[rev0 ROM `phy_mac_enable_bb` at `0x2f82_7836`, size `0x2a`].
/// The three separate calls deliberately preserve its three fresh RMW edges.
pub fn enable_mac_baseband<P: crate::radio::phy::registers::RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
) {
    let baseband = &mut registers.peripherals.modem_syscon_radio;
    baseband.set_mac_side(Bit28Opaque::Enabled);
    baseband.set_wifi(WifiEnable::Disabled);
    baseband.set_wifi(WifiEnable::Enabled);
}

#[cfg(test)]
mod tests {
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;

    #[test]
    fn the_wifi_atoms_write_their_enable() {
        for fill in [0, u32::MAX] {
            crate::radio::phy::registers::host::with_registers(fill, |registers| {
                super::enable_wifi(registers);
                let enable = registers
                    .peripherals
                    .modem_syscon_radio
                    .read()
                    .wifi_enable();
                assert_eq!(enable, WifiEnable::Enabled);
                super::disable_wifi(registers);
                let enable = registers
                    .peripherals
                    .modem_syscon_radio
                    .read()
                    .wifi_enable();
                assert_eq!(enable, WifiEnable::Disabled);
            });
        }
    }
}
