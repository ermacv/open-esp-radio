//! The power table `hal_he_init` asks the PHY for.

use crate::types::{MacTxPowerEntry, MacTxPowerPair, MacTxPowerTable};

/// Calibrated two-byte target-power producer owned by the PHY/platform layer.
///
/// This replaces the direct MAC dependency on ROM `phy_get_max_pwr` and on the
/// vendor global `s_phy_get_max_pwr`. The PHY supplies an owned Rust profile;
/// the MAC owns the resulting fixed table and never borrows PHY calibration
/// state.
pub trait MacTxPowerSource {
    fn mac_tx_power_pair(&mut self, entry: MacTxPowerEntry) -> MacTxPowerPair;
}

pub fn query_tx_power_table(source: &mut impl MacTxPowerSource) -> MacTxPowerTable {
    MacTxPowerTable::new(MacTxPowerEntry::every().map(|entry| source.mac_tx_power_pair(entry)))
}
