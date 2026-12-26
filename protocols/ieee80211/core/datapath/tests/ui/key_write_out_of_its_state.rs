#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineOfStation, NewKey, KeyPlace, PeerPlace,
};
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

pub type StationEngine<'r, 'id> =
    EngineOfStation<'r, 'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>, OneRate, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, MODEL_PLACES, 7>;

// A key goes into an empty place alone, a removal is an installed key's, and
// a place whose write waits for the air offers neither.
pub fn writes(engine: &mut StationEngine<'_, '_>, new: NewKey) {
    if let Some(mut data) = engine.interface()
        && let PeerPlace::Linked(mut peer) = data.access_point()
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
