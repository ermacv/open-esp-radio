//! The PHY's targets as the port's powers take them.

use oer_ip_espressif_wifi_mac_block::{TxPowerEntry, TxPowerPair};
use oer_protocols_radio_regulatory::QuarterDbm;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::powers::PowerTargets;
use oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile;

/// The targets of the PHY's calibration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTargets(pub PhyTxTargetPowerProfile);

impl PowerTargets for PhyTargets {
    fn pair(&self, entry: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair {
        self.0.pair(entry, ceiling)
    }
}
