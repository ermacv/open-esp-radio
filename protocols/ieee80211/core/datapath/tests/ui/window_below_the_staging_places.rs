#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{EngineOfStation, EngineAgreements};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxBlockAckStorage;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelCaps, ModelHeld, ModelPort, StationModel};

pub type StationEngine<const WINDOW: usize> = EngineOfStation<
    'static, 'static,
    ModelPort<'static, StationModel, MODEL_PLACES, Frame, TxList<1>>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
>;
pub type Agreements<const FRAMES: usize, const WINDOW: usize> =
    RxBlockAckStorage<'static, 'static, oer_protocols_ieee80211_contracts_lower_mac::Station, EngineAgreements<'static, oer_protocols_ieee80211_contracts_lower_mac::Station, ModelCaps, ModelHeld>, 1, 1, FRAMES, WINDOW>;

// The model port stages into eight places: a window of seven leaves one free.
#[cfg(not(ui_reject))]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<7>::GEOMETRY;
#[cfg(ui_reject)]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<8>::GEOMETRY;
// ui-error@outside: E0080: evaluation panicked: the receive window is below the port's staging places: WINDOW < STAGING
