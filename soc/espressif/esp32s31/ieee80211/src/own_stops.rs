//! The stops that the radio's port asked for itself: what each that watches the hardware saw at the last, apart from the
//! others. A record, by which nothing is decided; an application reads it with what the radio counts
//! ([`Counted::own_stops`](oer_protocols_ieee80211_runtime::station_alone::chains::Counted::own_stops)).

/// A chain's end, which the transmit device read.
pub use oer_ip_espressif_wifi_mac_block::MacTxCompletionStatus;
/// What the MAC's handler saw, by its causes.
pub use oer_ip_espressif_wifi_mac_block::events::{MacInterruptSeen, MacInterruptSeenSet};
/// What each of them saw: the handler, the walk of the receive ring and the transmit device.
pub use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    life::{Anomaly, HandlerSaw, LastLost, Observed, Stray},
    transmit::{TxAnomaly, TxAnomalyRecord},
};
/// The wait that ran out in a tracking pass.
pub use oer_soc_espressif_esp32s31_drivers_radio_phy::record::{
    ExhaustedWait, Transaction, WaitSite,
};
pub use oer_soc_espressif_esp32s31_drivers_radio_session::PassFailed;

use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::StopRecord;
use oer_soc_espressif_esp32s31_root::layouts::WifiRxDmaDescriptorControl;

/// How many, and what was seen at the last.
pub type OwnStops = StopRecord<WifiRxDmaDescriptorControl, PassFailed>;
