//! Owned ESP32-S31 PHY/baseband configuration leaves.
//!
//! The operations in this module preserve every fresh-read update from the
//! complete rev0 ROM and pinned `libphy.a` bodies while delegating register
//! layout and legal field images to the generated PAC.

#![forbid(unsafe_code)]

use crate::{phy_blocks_mut, system::owner::SharedPhyAccess};

pub mod ops;

pub use ops::{
    POWER_DETECTOR_REGISTRATION_CALIBRATION, POWER_DETECTOR_REGISTRATION_TABLE,
    TxIqToneControlFields,
};

/// Read every field of the first tone path's control (fe
/// `TONE_PATH_0_CONTROL`): one read, no write. The TX-IQ calibration's
/// set-up, which [`write_back_txiq_tone_control`] undoes.
///
/// SOURCE: rev0 ROM `phy_rfcal_txiq` (0x2f82_b1de) loads the word at +0x72
/// and stores it back at +0xca.
pub fn read_txiq_tone_control(registers: &impl SharedPhyAccess) -> TxIqToneControlFields {
    TxIqToneControlFields::capture(&crate::phy_blocks(registers).phy_baseband_config_oracle)
}

/// Write back the TX-IQ tone-control image [`read_txiq_tone_control`]
/// read: the TX-IQ calibration's take-down of its tone word.
pub fn write_back_txiq_tone_control(
    registers: &mut impl SharedPhyAccess,
    fields: TxIqToneControlFields,
) {
    fields.restore(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Read the two TX-DC PWDET fields (fe `POWER_DETECTOR_TABLE_1` bits 7:0,
/// then `POWER_DETECTOR_CONTROL` bits 11:4) through the current owner, as
/// the PAC types them: two reads, no write. A probe's reading of what the
/// hardware holds.
pub fn observe_tx_dc_pwdet(registers: &impl SharedPhyAccess) -> (u8, u8) {
    let fe = &crate::phy_blocks(registers).phy_baseband_config_oracle.fe;
    (
        fe.read_power_detector_table_1().bits_0_7_opaque(),
        fe.read_power_detector_control().bits_4_11_opaque(),
    )
}

/// Read the first tone path's control word through the current owner, as
/// the PAC types it: one read, no write. A probe's reading of what the
/// hardware holds.
pub fn observe_tone_path_0_control(
    registers: &impl SharedPhyAccess,
) -> oer_soc_espressif_esp32s31_pac::fe::tone_path_0_control::R {
    crate::phy_blocks(registers)
        .phy_baseband_config_oracle
        .fe
        .read_tone_path_0_control()
}

/// Enable the two IQ-correction modes selected by PHY initialization.
///
/// Complete rev0 ROM `phy_iq_corr_enable` at `0x2f82_7d8c`, size `0x24`,
/// sets RX- and TX-IQ mode fields with two independent fresh-read updates.
pub fn enable_iq_correction(registers: &mut impl SharedPhyAccess) {
    ops::enable_iq_correction_modes(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Preserve the two fresh status publications at RXIQ root entry.
///
/// Complete pinned `libphy.a[phy_rx_gain.o]::phy_rxiq_cal_init`, size
/// `0x198`, sets the shared status/clock word's bits 14 and 15 through two
/// independent reads.
pub fn configure_rxiq_root_status(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::pbus::ops::configure_rxiq_root_status(
        &mut phy_blocks_mut(registers).phy_pbus,
    );
}

/// Enter the RXIQ root correction mode: the complete pinned parent's
/// prefix, its four separately ordered fresh-read field updates.
pub fn begin_rxiq_root_correction(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::begin_rxiq_root_correction(phy_blocks_mut(registers));
}

/// Leave the RXIQ root correction mode: the complete pinned parent's
/// suffix, its four separately ordered fresh-read field updates.
pub fn end_rxiq_root_correction(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::end_rxiq_root_correction(phy_blocks_mut(registers));
}

/// Configure the fourteen-edge baseband TX-power tracking leaf.
///
/// Basis: complete pinned
/// `libphy.a[phy_reg.o]::phy_bb_txpwr_track`, size `0xf4`.
pub fn configure_tx_power_tracking(
    registers: &mut impl SharedPhyAccess,
    tracking: crate::types::PhyTxPowerTracking,
) {
    ops::configure_tx_power_tracking(
        &mut phy_blocks_mut(registers).phy_baseband_config_oracle,
        tracking,
    );
}

/// Apply complete rev0 ROM `phy_fe_reg_init`.
///
/// The finite body performs seventeen ordered MMIO updates with the table
/// memory base-index update retained between its prefix and suffix.
pub fn initialize_front_end(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::initialize_front_end(phy_blocks_mut(registers));
}

/// Apply both fresh-read updates of complete rev0 ROM `phy_fe_txrx_reset`.
pub fn reset_frontend_txrx(registers: &mut impl SharedPhyAccess) {
    ops::reset_frontend_txrx(&mut phy_blocks_mut(registers).phy_fedata_recovered);
}

/// Apply complete pinned `libphy.a[phy_reg.o]::phy_fe_reg_update`.
pub fn update_front_end(registers: &mut impl SharedPhyAccess) {
    ops::update_front_end(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Configure PHY I²C TX-rate fields and TX-gain compensation bytes.
///
/// Complete rev0 ROM `phy_i2c_txrate_init` at `0x2f82_86d0`, size `0x38`,
/// performs two rate updates, then dispatches to complete pinned
/// `phy_txgain_comp_pacfg_new(1)` for four ordered byte updates.
pub fn configure_i2c_tx_rate(registers: &mut impl SharedPhyAccess) {
    ops::configure_i2c_tx_rate(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Apply complete pinned `phy_txgain_comp_pacfg_new(1)` without coupling it
/// to calibration-tone setup.
pub fn restore_tx_gain_compensation(registers: &mut impl SharedPhyAccess) {
    ops::restore_tx_gain_compensation(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Configure the baseband watchdog and enable its hardware BB reset action.
/// The interrupt gate is preserved. Hardware resets BB on timeout; the reset
/// extent is not measured. SOURCE: ROM_REV0_BB_WATCHDOG_LANES_20261026.
///
/// Basis: complete rev0 ROM `phy_bb_wdg_cfg` at `0x2f82_7860`, size `0x2c`.
pub fn configure_watchdog(registers: &mut impl SharedPhyAccess) {
    ops::configure_watchdog(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// The baseband watchdog's status word (`BASEBAND_WATCHDOG_STATUS`): one read,
/// no write. The whole word, for a diagnostic record: what its bits mean is not
/// known. The baseband's clocks are on.
///
/// SOURCE: `BX12_S31_BB_WATCHDOG_API_LANES_20261027`: the rev0 ROM's
/// `phy_bb_wdt_get_status` returns it whole, and no function of the vendor's
/// `libphy`, `libpp` or `libnet80211` calls it (Blobray `callers`). It read 0 in
/// the one run that provoked the watchdog without RF (`HW11_S31_BB_20261027`).
pub fn observe_watchdog_status(registers: &impl SharedPhyAccess) -> u32 {
    crate::phy_blocks(registers)
        .phy_baseband_config_oracle
        .wifi_bb
        .read_baseband_watchdog_status()
        .status()
}

/// Enable the four recovered automatic noise-floor controls.
///
/// Basis: complete rev0 ROM `phy_noise_floor_auto_set` at `0x2f82_7d3c`,
/// size `0x36`.
pub fn configure_noise_floor_auto(registers: &mut impl SharedPhyAccess) {
    ops::configure_noise_floor_auto(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// The image of channel 14's field that `phy_chan14_mic_cfg_new` writes at
/// a channel switch: one for channel 14, another for every other channel.
/// Cited configuration: what the field does is not established.
///
/// SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: for channel 14 it
/// stores `(word & 0xffff9fff) | 0x2000` to `WIFI_BB + 0x400` (bits 14:13 =
/// 1); for any other channel `word | 0x6000` (bits 14:13 = 3). Its caller
/// `phy_chip_set_chan` runs it only with `phy_param[38]` set
/// (BLOB_LIBPHY_CHANNEL_14_BRANCH_20261212).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannel14Field {
    /// Channel 14: bits 14:13 = 1.
    Channel14,
    /// Any other channel: bits 14:13 = 3, as `phy_bb_reg_init` leaves them.
    OtherChannel,
}

/// Write channel 14's field of `WIFI_BB + 0x400` (`phy_chan14_mic_cfg_new`'s
/// word), every other lane kept.
pub fn configure_channel_14_field(registers: &mut impl SharedPhyAccess, field: PhyChannel14Field) {
    ops::configure_channel_14_field(
        &mut phy_blocks_mut(registers).phy_baseband_config_oracle,
        field,
    );
}

/// Apply the complete baseband register initialization leaf.
///
/// Complete rev0 ROM `phy_bb_reg_init` at `0x2f82_79c6`, size `0x140`,
/// supplies all local writes. Calls to the already owned NRX and platform
/// baseband-control leaves remain at their original positions.
pub fn initialize_baseband(registers: &mut impl SharedPhyAccess) {
    crate::radio::phy::sequence::initialize_baseband(phy_blocks_mut(registers));
}

/// Apply the complete six-edge PA-on configuration leaf.
///
/// Basis: complete rev0 ROM `phy_tx_paon_set` at `0x2f82_764c`, size `0x78`.
pub fn configure_tx_pa_on(registers: &mut impl SharedPhyAccess) {
    ops::configure_tx_pa_on(&mut phy_blocks_mut(registers).phy_baseband_config_oracle);
}

/// Publish both signed digital gains through the shared PHY owner.
pub fn configure_forced_digital_gain(
    registers: &mut impl SharedPhyAccess,
    forcing: crate::types::PhyForcedDigitalGain,
    gain_0: i8,
    gain_1: i8,
) {
    ops::configure_forced_digital_gain(
        &mut phy_blocks_mut(registers).phy_clock_oracle,
        forcing,
        gain_0,
        gain_1,
    );
}

#[cfg(test)]
mod tests;
