//! Owned ESP32-S31 PHY frequency and channel transitions.
//!
//! The generated radio PAC owns every custom MMIO leaf in this module. This
//! HAL layer retains only semantic sequencing and coordination with the
//! official platform PAC. Register identities and field provenance live in
//! the chip's register model (`soc/espressif/esp32s31/registers/`).

use crate::{
    phy_blocks_mut, phy_pac_mut,
    system::owner::{PhyInitializationAccess, SharedPhyAccess},
};

pub mod ops;

/// Clear the shared Wi-Fi control state at the start of common PHY init.
///
/// Pinned `libphy.a[phy_init.o]::register_chipv7_phy`, size `0x1e6`, performs
/// this update before `phy_force_txrx_off`.
pub fn prepare_common_phy_control(registers: &mut impl PhyInitializationAccess) {
    super::wifi_baseband::prepare_cold_start(phy_pac_mut(registers));
}

/// Apply complete rev0 ROM `phy_nrx_freq_set`.
pub fn configure_nrx_frequency(registers: &mut impl SharedPhyAccess, frequency: u32) {
    ops::configure_nrx_frequency(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        frequency,
    );
}

/// Apply the two NRX writes inside complete rev0 ROM `phy_bb_reg_init`.
pub fn initialize_nrx_baseband(registers: &mut impl SharedPhyAccess) {
    ops::initialize_nrx_baseband(&mut phy_blocks_mut(registers).phy_frequency_channel_oracle);
}

/// Set the shared Wi-Fi baseband bit used by `phy_bb_reg_init`.
pub fn set_baseband_init_control(registers: &mut impl SharedPhyAccess) {
    super::wifi_baseband::set_baseband_init_control(phy_pac_mut(registers));
}

/// A channel's width as the vendor's channel procedures take it: the
/// argument `cbw` of `phy_chip_set_chan`, `phy_bb_bss_cbw40` and
/// `phy_bb_cbw_chan_cfg`, of which each variant names one code. The channel
/// tuned at 40 MHz is its centre, the primary's frequency moved 10 MHz
/// toward the secondary.
///
/// SOURCE: pinned `libnet80211.a`, `chm_set_current_channel`: a secondary
/// channel above (its second byte 1) with a primary of 1 to 9 passes the
/// primary's frequency plus 10 MHz and code 2; below (2) with a primary of
/// 5 to 13, minus 10 MHz and code 3; any other, the primary's frequency and
/// code 0 when `g_osi_funcs_p`'s second entry (`_env_is_chip`) answers
/// true, 1 when it answers false (an FPGA, which has no width here). Its
/// call reaches `phy_chip_set_chan` through `chm_phy_change_channel`,
/// `phy_change_channel` and `phy_set_chanfreq`. Codes of 16 and above,
/// which `phy_bb_cbw_chan_cfg` reads too, no 2.4-GHz caller passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelWidth {
    /// 20 MHz: code 0.
    Mhz20,
    /// 40 MHz, the secondary channel above the primary: code 2.
    Mhz40SecondaryAbove,
    /// 40 MHz, the secondary channel below the primary: code 3.
    Mhz40SecondaryBelow,
}

impl PhyChannelWidth {
    /// The vendor's `cbw` argument this width names: the value a call of
    /// the vendor's own code passes for it (the vendor run's arguments).
    pub const fn vendor_code(self) -> u8 {
        match self {
            Self::Mhz20 => 0,
            Self::Mhz40SecondaryAbove => 2,
            Self::Mhz40SecondaryBelow => 3,
        }
    }
}

/// Apply complete rev0 ROM `phy_bb_bss_cbw40` up to its last three writes, which are the front
/// end's: the MAC's channel offset, then the modem's 40 MHz state.
pub fn configure_bss_cbw(registers: &mut impl SharedPhyAccess, width: PhyChannelWidth) {
    crate::radio::phy::sequence::configure_bss_cbw(phy_blocks_mut(registers), width);
}

/// Publish the TX-cap readback exactly as ROM `phy_i2c_master_mem_txcap`.
pub fn publish_tx_cap(registers: &mut impl SharedPhyAccess, value: u8) {
    ops::publish_tx_cap(crate::system::owner::analog_bus_mut(registers), value);
}

/// Apply complete rev0 ROM `phy_bb_cbw_chan_cfg`.
pub fn configure_channel_cbw(registers: &mut impl SharedPhyAccess, width: PhyChannelWidth) {
    ops::configure_channel_cbw(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        width,
    );
}

/// Apply complete rev0 ROM `phy_wifi_enable_set`.
pub fn enable_wifi(registers: &mut impl PhyInitializationAccess) {
    super::wifi_baseband::enable_wifi(phy_pac_mut(registers));
}

/// Clear the Wi-Fi baseband enable.
pub fn disable_wifi(registers: &mut impl PhyInitializationAccess) {
    super::wifi_baseband::disable_wifi(phy_pac_mut(registers));
}

/// Apply complete rev0 ROM `phy_mac_enable_bb`.
pub fn enable_mac_baseband(registers: &mut impl PhyInitializationAccess) {
    super::wifi_baseband::enable_mac_baseband(phy_pac_mut(registers));
}

#[cfg(test)]
mod tests;
