#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::Station;
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_datapath::engine::{EngineOfOne, EngineAgreements};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxBlockAckStorage;
use oer_protocols_ieee80211_testing_model::{MODEL_AGREEMENTS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, MODEL_GROUPS, ModelCaps, ModelPort, StationModel};

pub type StationEngine<const WINDOW: usize> = EngineOfOne<
    'static,
    ModelPort<'static, StationModel, MODEL_PLACES, Frame, QueueId<1>>,
    Station,
    1,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    WINDOW,
>;
pub type Agreements<const FRAMES: usize, const WINDOW: usize> =
    RxBlockAckStorage<'static, oer_protocols_ieee80211_contracts_lower_mac::Station, EngineAgreements<'static, oer_protocols_ieee80211_contracts_lower_mac::Station, ModelCaps>, 1, 1, FRAMES, WINDOW>;

// The model port stages into eight places: a window of seven leaves one free.
#[cfg(not(ui_reject))]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<7>::GEOMETRY;
#[cfg(ui_reject)]
pub const FITS: oer_protocols_ieee80211_core_datapath::engine::EngineFits = StationEngine::<8>::GEOMETRY;
// ui-error@outside: E0080: evaluation panicked: the receive window is below the port's staging places: WINDOW < STAGING
