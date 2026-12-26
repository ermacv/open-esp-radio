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

// The proof is this installation's run: another one's radio may run while this one is stopped.
// ui-error@+1: one or more lifetime errors were found in this item
pub fn flows<'a, 'b>(
    engine: &mut StationEngine<'_, 'a>,
    own: &Running<'a>,
    foreign: &Running<'b>,
) {
    let _ = (own, foreign);
    // Neither brand outlives the other: rustc says one at the engine and one at the proof.
    if let EngineData::Rested(data) = engine.data() { // ui-error: lifetime may not live long enough
        #[cfg(ui_reject)]
        let _ = data.flows(foreign); // ui-error: lifetime may not live long enough
        #[cfg(not(ui_reject))]
        let _ = data.flows(own);
    }
}
