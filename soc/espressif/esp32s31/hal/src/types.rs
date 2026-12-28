//! Value-only hardware contracts exposed above the PAC boundary.
//!
//! The defining register domains remain in the restricted PAC. No peripheral
//! owner, register block, raw accessor, or generic MMIO capability is
//! re-exported.

/// What the MAC's cold start takes of the modem's power block.
pub use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;

/// The generated names the HAL's public functions and fields take, under
/// the HAL's own names where the PAC's are generic.
pub use oer_ip_espressif_wifi_bb_block::registers::{
    dictionaries::LowRate as PhyLowRate,
    tx_power_track_control_0::TrackEnable as PhyTxPowerTracking,
};
pub use oer_soc_espressif_esp32s31_pac::i2c_ana_mst::ana_conf0::BbpllCalMode as PhyBbpllCalibration;

pub use crate::radio::modem::values::{
    CoexTimerClientValue, CoexTimerPtiValue, PhyForcedPowerIndex,
};

/// The Wi-Fi baseband's enable, which the PHY reads beside its bus's modes.
pub use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable as PhyWifiEnable;
