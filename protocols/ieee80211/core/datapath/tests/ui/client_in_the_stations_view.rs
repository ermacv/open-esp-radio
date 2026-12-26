#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::engine::{Client, EngineOfBoth};
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelPort,
    StationAccessPointModel,
};

pub type Both<'r, 'id> = EngineOfBoth<
    'r, 'id,
    ModelPort<'id, StationAccessPointModel<2>, MODEL_PLACES, Frame, TxList<4>>,
    OneRate,
    4,
    2,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    7,
>;

// Each interface's view takes its own peers' names: a client's is no name in the station's,
// whose one peer has none.
pub fn a_client_of_the_station(engine: &mut Both<'_, '_>, client: Client<2>) {
    if let Some(mut data) = engine.station() {
        let _ = data.access_point();
        let _ = &client;
        #[cfg(ui_reject)]
        let _ = data.client(client); // ui-error: E0599
    }
}

// Nor is one of another count of clients.
pub fn a_client_of_another_access_point(engine: &mut Both<'_, '_>, client: Client<4>) {
    if let Some(mut data) = engine.access_point() {
        let _ = (data.refusals(), &client);
        #[cfg(ui_reject)]
        let _ = data.client(client); // ui-error: E0308
    }
}
