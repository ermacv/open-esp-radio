//! Owned ESP32-S31 cold-PHY prelude register leaves.
//!
//! This module contains only semantic operations used before and around the
//! RF initializer. Numeric MMIO identities stay in the generated PAC.

use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::PhyTick;

use crate::registers::access::{SharedPhyAccess, clocked_blocks_mut};

/// Configure the fixed ESP32-S31 40 MHz crystal-derived tick value.
///
/// Complete pinned `libphy.a[phy_init.o]::phy_get_xtal_freq`, size `0x40`,
/// replaces the six-bit target with `frequency_mhz - 1`. ESP32-S31's public
/// chip contract fixes the crystal at 40 MHz. The shared route-owned PAC
/// performs one preserving generated transaction with no platform side door.
pub fn configure_fixed_xtal_40mhz(registers: &mut impl SharedPhyAccess) {
    let (blocks, phy) = clocked_blocks_mut(registers);
    PhyTick::new(blocks.modem_lpcon_phy_tick.opened(phy)).count_40mhz_crystal();
}
