#![no_std]
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{
    Aggregating, DataPlace, Engine, GatePlace, Singles,
};
use oer_protocols_ieee80211_core_datapath::numbers::TxKey;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, AccessPointModel, ModelPort, StationModel};

pub type Station<'id, T> =
    Engine<'id, ModelPort<'id, StationModel, MODEL_PLACES, Frame<1>>, Aggregating, T, 1, 8, MODEL_GROUPS, MODEL_AGREEMENTS, u32, MODEL_TX_BYTES, MODEL_TX_BUFFERS, 7>;
pub type AccessPoint<'id, T> = Engine<
    'id,
    ModelPort<'id, AccessPointModel<2>, MODEL_PLACES, Frame<2>>,
    Singles,
    T,
    2,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    u32,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    7,
>;

// An open gate offers no opening: a shut gate does.
pub fn open<T: TxKey>(engine: &mut Station<'_, T>) {
    if let DataPlace::Flowing(mut data) = engine.data()
        && let GatePlace::Open(gate) = data.gate()
    {
        let _ = &gate;
        #[cfg(ui_reject)]
        gate.open(); // ui-error: E0599
    }
}
