//! Ownership boundary for bounded complete `hal_he_init` transactions.

use crate::radio::ieee80211::mac::WifiMacColdHal;
use crate::types::{MacTxPowerEntry, MacTxPowerPair, MacTxPowerTable};

pub trait MacColdHeHardware {
    fn initialize_he_prefix(&mut self);
    fn initialize_tx_power(&mut self, table: &MacTxPowerTable);
    fn initialize_he_suffix(&mut self);
}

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

impl MacColdHeHardware for WifiMacColdHal<'_> {
    fn initialize_he_prefix(&mut self) {
        WifiMacColdHal::initialize_he_prefix(self);
    }

    fn initialize_tx_power(&mut self, table: &MacTxPowerTable) {
        WifiMacColdHal::initialize_tx_power(self, table);
    }

    fn initialize_he_suffix(&mut self) {
        WifiMacColdHal::initialize_he_suffix(self);
    }
}
