//! Value-only hardware contracts exposed above the PAC boundary.
//!
//! The defining register domains remain in the restricted PAC. No peripheral
//! owner, register block, raw accessor, or generic MMIO capability is
//! re-exported.

/// What the MAC's cold start takes of the modem's power block.
pub use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;

/// The generated names the HAL's public functions and fields take, under
/// the HAL's own names where the PAC's are generic.
pub use oer_ip_espressif_fe_block::registers::estimator_control::{
    MeasurementEnable as PhyEstimatorMeasurement, StartEnable as PhyEstimatorStart,
};
pub use oer_ip_espressif_fe_block::registers::frequency_control::HardwareFrequencyDisable as PhyFrequencyControl;
pub use oer_ip_espressif_fe_block::registers::frequency_parameter_1_status::BasebandMode;
pub use oer_ip_espressif_fe_block::registers::rx_gain_dc_control::Bits5_6Opaque as PhyRxGainDcCalibration;
pub use oer_ip_espressif_fe_block::registers::status_clock_force::Bits8_11Opaque as PhyForceTxRxPhase;
pub use oer_ip_espressif_fe_block::registers::table_memory_index_source::ForceDigitalGainEnable as PhyForcedDigitalGain;
pub use oer_ip_espressif_fe_block::registers::tone_path_0_control::ToneEnableOrArm as PhyTone;
pub use oer_soc_espressif_esp32s31_pac::{
    i2c_ana_mst::ana_conf0::BbpllCalMode as PhyBbpllCalibration,
    wifi_bb::tx_power_track_control_0::TrackEnable as PhyTxPowerTracking,
    wifi_bb_brx::dictionaries::LowRate as PhyLowRate,
};

pub use crate::radio::modem::values::{
    CoexTimerClientValue, CoexTimerPtiValue, PhyForcedPowerIndex,
};
pub use crate::radio::phy::{
    baseband::ops::TxIqMismatchPolarity,
    i2c::PhyAdcRate,
    memory::{PbusMemoryGroupBoundary, PhyGainMemoryEntry},
    pbus::PhyClockPair,
};
