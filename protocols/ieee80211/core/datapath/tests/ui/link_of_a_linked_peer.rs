#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineOfAccessPoint, EngineOfStation, PeerPlace,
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

// A linked peer offers no link: its free place does.
pub fn linked(engine: &mut StationEngine<'_, '_>) {
    if let Some(mut data) = engine.interface()
        && let PeerPlace::Linked(peer) = data.access_point()
    {
        let _ = &peer;
        #[cfg(ui_reject)]
        peer.link(); // ui-error: E0599
    }
}
