#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::EngineOfStation;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type StationEngine<const STAGING: usize> = EngineOfStation<
    'static, 'static,
    ModelPort<'static, StationModel, MODEL_PLACES, Frame, TxList<1>>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    STAGING,
    7,
>;
// The model port stages into eight places, and the engine's tables of units have a row for each.
#[cfg(not(ui_reject))]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<8>::GEOMETRY;
#[cfg(ui_reject)]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<9>::GEOMETRY;
// ui-error@outside: E0080: evaluation panicked: the engine has a row for each of the port's staging places: its STAGING is the port's
