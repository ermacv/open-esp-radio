#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::Station;
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    ACCESS_POINT, DataPlace, EngineOfOne, NewKey, KeyPlace, PeerPlace,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type StationEngine<'id> =
    EngineOfOne<'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, QueueId<1>>, Station, 1, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, 7>;

// A key goes into an empty place alone, a removal is an installed key's, and
// a place whose write waits for the air offers neither.
pub fn writes(engine: &mut StationEngine<'_>, new: NewKey) {
    if let DataPlace::Flowing(mut data) = engine.data()
        && let PeerPlace::Linked(mut peer) = data.peer(ACCESS_POINT)
    {
        match peer.key() {
            KeyPlace::Empty(key) => {
                let _ = &key;
                #[cfg(ui_reject)]
                key.remove(); // ui-error: E0599
            }
            KeyPlace::Installed(key) => {
                let _ = &key;
                #[cfg(ui_reject)]
                key.install(&new); // ui-error: E0599
            }
            KeyPlace::Writing(key) => {
                let _ = (&key, &new);
                #[cfg(ui_reject)]
                key.install(&new); // ui-error: E0599
            }
        }
    }
}
