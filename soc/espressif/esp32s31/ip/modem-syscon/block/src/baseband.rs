//! The Wi-Fi baseband's settings in `WIFI_BB_CFG`. Every writer of the word at the vendor is the
//! PHY's (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214), and so is every caller here.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::modem_syscon::{
    ModemSysconRadio, wifi_bb_cfg,
    wifi_bb_cfg::{Bit28Opaque, BssCbw40Digital, WifiEnable},
};

use crate::Placed;

/// What each of the vendor's two procedures ORs into bits 13:11 for the baseband's gain control,
/// the others kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgcUpdate {
    /// Complete rev0 ROM `phy_bb_reg_init`: bit 11 alone (`| 0x800`).
    Initialization,
    /// Complete rev0 ROM `phy_bb_agc_reg_update`: bits 11 to 13 (`| 0x3800`).
    RegisterUpdatesEnabled,
}

/// The Wi-Fi baseband's settings.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BasebandConfig<P: Placement = Placed>(ModemSysconRadio<P>);

impl<P: Placement> BasebandConfig<P> {
    /// Own the settings' word. No MMIO.
    pub const fn new(part: ModemSysconRadio<P>) -> Self {
        Self(part)
    }

    /// Clear the enable and the unnamed bit beside it, as a registration begins.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_ESP_PACS_SVD.
    pub fn clear_cold_start(&mut self) {
        self.0.modify_wifi_bb_cfg(|w| {
            w.clear_bit_0_opaque();
            w.set_wifi_enable(WifiEnable::Disabled);
        });
    }

    /// Switch the baseband on or off.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_ESP_PACS_SVD.
    pub fn set_wifi(&mut self, state: WifiEnable) {
        self.0.modify_wifi_bb_cfg(|w| {
            w.set_wifi_enable(state);
        });
    }

    /// Switch the digital 40 MHz state on or off; both clear the bit beside it.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_ESP_PACS_SVD, ROM_REV0_RADIO_ACCESSOR_FIELDS.
    pub fn set_40mhz(&mut self, state: BssCbw40Digital) {
        self.0.modify_wifi_bb_cfg(|w| {
            w.set_bss_cbw_40_digital(state);
            w.clear_bit_3_opaque();
        });
    }

    /// Set the bits of `update`.
    ///
    /// SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init` ORs 0x800),
    /// ROM_REV0_PHY_AGC (`phy_bb_agc_reg_update` ORs 0x3800); each one fresh read that keeps the
    /// bits it does not set.
    pub fn set_agc_update(&mut self, update: AgcUpdate) {
        self.0.modify_wifi_bb_cfg(|w| {
            w.set_bit_11_opaque();
            match update {
                AgcUpdate::Initialization => {}
                AgcUpdate::RegisterUpdatesEnabled => {
                    w.set_bits_12_13_opaque(U32::constant::<0x3>());
                }
            }
        });
    }

    /// Switch the MAC's side of the baseband on or off.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_ESP_PACS_SVD.
    pub fn set_mac_side(&mut self, state: Bit28Opaque) {
        self.0.modify_wifi_bb_cfg(|w| {
            w.set_bit_28_opaque(state);
        });
    }

    /// Complete rev0 ROM `phy_mac_enable_bb` (`0x2f82_7836`, size `0x2a`): the MAC's side on, then the
    /// enable off and on again, three fresh reads and their writes.
    pub fn enable_mac_side(&mut self) {
        self.set_mac_side(Bit28Opaque::Enabled);
        self.set_wifi(WifiEnable::Disabled);
        self.set_wifi(WifiEnable::Enabled);
    }

    /// The settings as they stand. The PHY's PBUS force asks the enable, as the vendor does.
    pub fn read(&self) -> wifi_bb_cfg::R {
        self.0.read_wifi_bb_cfg()
    }
}
