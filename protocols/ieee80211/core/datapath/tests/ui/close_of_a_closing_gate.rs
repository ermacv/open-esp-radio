#![no_std]
use oer_protocols_ieee80211_core_datapath::engine::{Arenas, DataPlace, Engine, GatePlace};
use oer_protocols_ieee80211_core_datapath::numbers::TxKey;
use oer_protocols_ieee80211_testing_model::{MODEL_CHAIN_SLOTS, MODEL_AGREEMENTS, MODEL_GROUPS, ModelPort, StationModel};

pub type Station<'id, T> =
    Engine<'id, ModelPort<'id, StationModel>, Arenas, T, 1, 8, MODEL_GROUPS, MODEL_AGREEMENTS, MODEL_CHAIN_SLOTS, 7>;

// A closing gate offers no second closing: it ends in the port.
pub fn close<T: TxKey>(engine: &mut Station<'_, T>) {
    if let DataPlace::Flowing(mut data) = engine.data()
        && let GatePlace::Closing(gate) = data.gate()
    {
        let _ = &gate;
        #[cfg(ui_reject)]
        gate.close(); // ui-error: E0599
    }
}
