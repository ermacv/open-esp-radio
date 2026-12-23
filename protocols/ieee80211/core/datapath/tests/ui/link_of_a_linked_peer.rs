#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{AccessPoint, Station};
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    ACCESS_POINT, DataPlace, EngineOfOne, PeerPlace,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, AccessPointModel, ModelPort, StationModel};

pub type StationEngine<'id> =
    EngineOfOne<'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, QueueId<1>>, Station, 1, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, 7>;
pub type AccessPointEngine<'id> = EngineOfOne<
    'id,
    ModelPort<'id, AccessPointModel<2>, MODEL_PLACES, Frame, QueueId<2>>,
    AccessPoint,
    2,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    7,
>;

// A linked peer offers no link: its free place does.
pub fn linked(engine: &mut StationEngine<'_>) {
    if let DataPlace::Flowing(mut data) = engine.data()
        && let PeerPlace::Linked(peer) = data.peer(ACCESS_POINT)
    {
        let _ = &peer;
        #[cfg(ui_reject)]
        peer.link(); // ui-error: E0599
    }
}
