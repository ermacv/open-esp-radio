#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_contracts_lower_mac::life::Running;
use oer_protocols_ieee80211_core_datapath::engine::{
    Arrival, EngineGate, EngineOfStation, Leaves,
};
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelPort, StationModel};

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
pub type StationEngine<'r, 'id> =
    EngineOfStation<'r, 'id, Port<'id>, OneRate, 8, MODEL_GROUPS, MODEL_AGREEMENTS, 1500, MODEL_TX_BYTES, MODEL_TX_BUFFERS, MODEL_PLACES, 7>;

// The radio leaves over an open gate and arrives under a shut one; the engine itself offers
// neither, and a closing gate nothing.
pub fn moves<'id>(
    engine: &mut StationEngine<'_, 'id>,
    live: &Running<'id>,
    port: &mut Port<'id>,
    now: oer_portable_time_values::Instant,
) {
    #[cfg(ui_reject)]
    engine.arrives(&Arrival::Home, live, port, now); // ui-error: E0599
    match engine.gate_now() {
        EngineGate::Open(open) => {
            #[cfg(ui_reject)]
            open.arrives(&Arrival::Home, live, port, now); // ui-error: E0599
            #[cfg(not(ui_reject))]
            let _ = open.leaves(&Leaves::Station, port, now);
        }
        EngineGate::Shut(shut) => {
            #[cfg(ui_reject)]
            shut.leaves(&Leaves::Station, port, now); // ui-error: E0599
            #[cfg(not(ui_reject))]
            let _ = shut.arrives(&Arrival::Home, live, port, now);
        }
        EngineGate::Closing => {}
    }
}
