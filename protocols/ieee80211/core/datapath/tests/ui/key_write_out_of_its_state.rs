#![no_std]
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    ACCESS_POINT, Aggregating, DataPlace, Engine, NewKey, KeyPlace, PeerPlace,
};
use oer_protocols_ieee80211_core_datapath::numbers::TxKey;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type Station<'id, T> =
    Engine<'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, QueueId<1>>, Aggregating, T, 1, 8, MODEL_GROUPS, MODEL_AGREEMENTS, u32, MODEL_TX_BYTES, MODEL_TX_BUFFERS, 7>;

// A key goes into an empty place alone, a removal is an installed key's, and
// a place whose write waits for the air offers neither.
pub fn writes<T: TxKey>(engine: &mut Station<'_, T>, new: NewKey<T>) {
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
