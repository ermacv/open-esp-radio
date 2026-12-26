#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineData, EngineOfAccessPoint, EngineOfStation,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, AccessPointModel, ModelPort, StationModel};

pub type StationEngine<'r, 'id> =
    EngineOfStation<'r, 'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>, OneRate, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, MODEL_PLACES, 7>;
pub type AccessPointEngine<'r, 'id> = EngineOfAccessPoint<
    'r, 'id,
    ModelPort<'id, AccessPointModel<2>, MODEL_PLACES, Frame, TxList<3>>,
    OneRate,
    3,
    2,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    7,
>;

// A stopped engine's data offers no peer: a request needs the flowing data.
pub fn stopped(engine: &mut StationEngine<'_, '_>) {
    if let EngineData::Stopped(data) = engine.data() {
        let _ = &data;
        #[cfg(ui_reject)]
        let _ = data.access_point(); // ui-error: E0599
    }
}
