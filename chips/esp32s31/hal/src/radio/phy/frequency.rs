//! Owned ESP32-S31 PHY frequency and channel transitions.
//!
//! The generated radio PAC owns every custom MMIO leaf in this module. This
//! HAL layer retains only semantic sequencing and coordination with the
//! official platform PAC. Register identities and field provenance live in
//! `chips/esp32s31/registers/published/radio.svd`.

use crate::{
    phy_blocks_mut, phy_pac_mut,
    system::owner::{PhyInitializationAccess, SharedPhyAccess},
};

pub mod ops;

#[cfg(any(test, feature = "test-support"))]
pub mod model;

pub use ops::FrequencyMemoryAddress;

/// Software fields modified by a held frequency-memory read transaction.
#[derive(Debug)]
pub struct ReadConfiguration {
    control: oer_chips_esp32s31_pac::fe::frequency_control::R,
    number: oer_chips_esp32s31_pac::fe::i2c_number_control::R,
}

/// Read selection and ownership, without assigning the dual-use high bit a role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadConfigurationFields {
    pub address_low: u16,
    pub high_address_or_reset: bool,
    pub read_mode: u8,
    pub hardware: crate::types::PhyFrequencyControl,
}

impl ReadConfiguration {
    pub fn fields(&self) -> ReadConfigurationFields {
        ReadConfigurationFields {
            address_low: self.control.memory_address_low().get() as u16,
            high_address_or_reset: self.control.memory_address_high(),
            read_mode: self.number.memory_read_mode().get() as u8,
            hardware: self.control.hardware_frequency_disable(),
        }
    }
}

/// Ordered observations; READY is the only sourced completion indication here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub control_image: u32,
    pub parameter_image: u32,
    pub result: u32,
    pub high_address_or_reset: bool,
    pub ready: bool,
}

/// Refuse capture while a read, write or channel-switch pulse is asserted.
pub fn capture_read_configuration(
    registers: &mut impl SharedPhyAccess,
) -> Option<ReadConfiguration> {
    ops::capture_read_configuration(&phy_blocks_mut(registers).phy_frequency_channel_oracle)
}

/// Restore only the changed fields, without a write or channel-switch pulse.
pub fn restore_read_configuration(registers: &mut impl SharedPhyAccess, saved: ReadConfiguration) {
    ops::restore_read_configuration(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        saved,
    );
}

/// Observe control, parameter/status and read-result through the current owner.
pub fn observe(registers: &mut impl SharedPhyAccess) -> Option<Observation> {
    ops::observe(&phy_blocks_mut(registers).phy_frequency_channel_oracle)
}

pub use ops::{FrequencyMemoryPayload, PhyFrequencyI2cNumberAddresses};

/// Clear the shared Wi-Fi control state at the start of common PHY init.
///
/// Pinned `libphy.a[phy_init.o]::register_chipv7_phy`, size `0x1e6`, performs
/// this update before `phy_force_txrx_off`.
pub fn prepare_common_phy_control(registers: &mut impl PhyInitializationAccess) {
    crate::radio::ieee80211::baseband::prepare_cold_start(phy_pac_mut(registers));
}

/// Select the two-bit baseband mode used by the Rust cold-init transition.
pub fn set_baseband_mode(registers: &mut impl SharedPhyAccess, mode: crate::types::BasebandMode) {
    ops::set_baseband_mode(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        mode,
    );
}

/// Apply rev0 ROM `phy_freq_module_resetn`'s two fresh bit18 low/high RMWs.
/// The electrical reset target and effective edge remain unqualified.
pub fn reset_module(registers: &mut impl SharedPhyAccess) {
    ops::reset_module(&mut phy_blocks_mut(registers).phy_frequency_channel_oracle);
}

/// Select whether hardware owns frequency updates.
pub fn set_hardware_control(
    registers: &mut impl SharedPhyAccess,
    control: crate::types::PhyFrequencyControl,
) {
    ops::set_hardware_control(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        control,
    );
}

/// Apply complete rev0 ROM `phy_freq_reg_init(2, 4)`.
pub fn initialize_registers(registers: &mut impl SharedPhyAccess) {
    ops::initialize_registers(&mut phy_blocks_mut(registers).phy_frequency_channel_oracle);
}

/// Apply complete rev0 ROM `phy_freq_i2c_mem_write`.
pub fn write_memory(
    registers: &mut impl SharedPhyAccess,
    address: FrequencyMemoryAddress,
    payload: FrequencyMemoryPayload,
    mode: u8,
) {
    ops::write_memory(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        address,
        payload,
        mode,
    );
}

/// Apply complete rev0 ROM `phy_read_rf_freq_mem`.
pub fn read_memory(
    registers: &mut impl SharedPhyAccess,
    address: FrequencyMemoryAddress,
) -> crate::layouts::PhyFrequencyMemoryRecordCapAndSdm {
    ops::read_memory(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        address,
    )
}

/// Held mode-0 frequency-memory read for the P-FREQ diagnostic sheet
/// (HW19_S31_FREQUENCY_SELECTION_20261027). The empirical reference and
/// high-address/reset ambiguity remain the diagnostic caller's contract.
pub fn read_memory_mode0(
    registers: &mut impl SharedPhyAccess,
    address: FrequencyMemoryAddress,
) -> u32 {
    ops::read_memory_mode0(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        address,
    )
}

/// Restore the frequency-control channel index without starting a switch.
pub fn restore_channel_index(registers: &mut impl SharedPhyAccess, frequency_index: u8) {
    ops::set_channel_index(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        frequency_index,
    );
}

/// Publish complete rev0 ROM `phy_freq_i2c_num_addr`.
pub fn configure_i2c_number_addresses(
    registers: &mut impl SharedPhyAccess,
    addresses: PhyFrequencyI2cNumberAddresses,
) {
    ops::configure_i2c_number_addresses(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        addresses,
    );
}

/// Publish the pre-delay half of complete rev0 ROM `phy_freq_chan_en_sw`.
pub fn start_channel_switch(registers: &mut impl SharedPhyAccess, frequency_index: u8) {
    ops::start_channel_switch(
        &mut phy_blocks_mut(registers).phy_frequency_channel_oracle,
        frequency_index,
    );
}

/// Complete the caller-delayed clear from rev0 ROM `phy_freq_chan_en_sw`.
pub fn clear_channel_switch(registers: &mut impl SharedPhyAccess) {
    ops::clear_channel_switch(&mut phy_blocks_mut(registers).phy_frequency_channel_oracle);
}

/// Sample the channel parent's frequency-ready word exactly once.
pub fn sample_frequency_ready(registers: &mut impl SharedPhyAccess) -> bool {
    ops::frequency_ready(&phy_blocks_mut(registers).phy_frequency_channel_oracle)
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
    crate::radio::ieee80211::baseband::set_baseband_init_control(phy_pac_mut(registers));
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

/// Apply complete rev0 ROM `phy_bb_bss_cbw40` and its finite children.
pub fn configure_bss_cbw(registers: &mut impl SharedPhyAccess, width: PhyChannelWidth) {
    crate::radio::phy::sequence::configure_bss_cbw(phy_blocks_mut(registers), width);
}

/// Publish the TX-cap readback exactly as ROM `phy_i2c_master_mem_txcap`.
pub fn publish_tx_cap(registers: &mut impl SharedPhyAccess, value: u8) {
    ops::publish_tx_cap(
        &mut crate::system::owner::analog_bus_mut(registers).command_memory,
        value,
    );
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
    crate::radio::ieee80211::baseband::enable_wifi(phy_pac_mut(registers));
}

/// Clear the Wi-Fi baseband enable.
pub fn disable_wifi(registers: &mut impl PhyInitializationAccess) {
    crate::radio::ieee80211::baseband::disable_wifi(phy_pac_mut(registers));
}

/// Apply complete rev0 ROM `phy_mac_enable_bb`.
pub fn enable_mac_baseband(registers: &mut impl PhyInitializationAccess) {
    crate::radio::ieee80211::baseband::enable_mac_baseband(phy_pac_mut(registers));
}

/// Apply complete rev0 ROM `phy_bt_filter_reg`.
pub fn configure_bt_filter(registers: &mut impl SharedPhyAccess) {
    ops::configure_bt_filter(&mut phy_blocks_mut(registers).phy_frequency_channel_oracle);
}

/// Complete the observations after the caller's two-microsecond settling edge.
pub fn observe_software_frequency_boundary(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::observe_software_frequency_boundary(phy_pac_mut(registers));
}

#[cfg(test)]
mod tests;
