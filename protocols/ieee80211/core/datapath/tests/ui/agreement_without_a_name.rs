#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineOfStation, NamePlace, PeerPlace,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type StationEngine<'r, 'id> =
    EngineOfStation<'r, 'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>, OneRate, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, MODEL_PLACES, 7>;

// A transmit agreement begins on the TID whose named number was told: a
// linked peer, a TID not named and a TID whose number is not told yet offer
// none.
pub fn agreement(engine: &mut StationEngine<'_, '_>) {
    if let Some(mut data) = engine.interface()
        && let PeerPlace::Linked(mut peer) = data.access_point()
    {
        #[cfg(ui_reject)]
        peer.tx_agreement(); // ui-error: E0599
        match peer.naming() {
            NamePlace::Unnamed(unnamed) => {
                let _ = &unnamed;
                #[cfg(ui_reject)]
                unnamed.tx_agreement(); // ui-error: E0599
            }
            NamePlace::Draining(draining) => {
                let _ = &draining;
                #[cfg(ui_reject)]
                draining.tx_agreement(); // ui-error: E0599
            }
            NamePlace::Named(_) => {}
        }
    }
}
