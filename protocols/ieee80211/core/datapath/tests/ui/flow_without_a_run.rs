#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_contracts_lower_mac::life::Running;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineData, EngineOfStation,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type StationEngine<'r, 'id> =
    EngineOfStation<'r, 'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>, OneRate, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, MODEL_PLACES, 7>;

// The data flows in a radio that runs: its writes would be lost in a stopped one.
pub fn flows<'id>(engine: &mut StationEngine<'_, 'id>, live: &Running<'id>) {
    let _ = live;
    if let EngineData::Rested(data) = engine.data() {
        #[cfg(ui_reject)]
        let _ = data.flows(); // ui-error: E0061
        #[cfg(not(ui_reject))]
        let _ = data.flows(live);
    }
}
