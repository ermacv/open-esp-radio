#![no_std]
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_core_datapath::engine::{EngineOfBoth, Member, Whose};
use oer_protocols_ieee80211_core_datapath::queues::{TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelPort,
    StationAccessPointModel,
};

pub type Both<'r, 'id> = EngineOfBoth<
    'r, 'id,
    ModelPort<'id, StationAccessPointModel<2>, MODEL_PLACES, Frame, TxList<4>>,
    OneRate,
    4,
    2,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    1500,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    7,
>;

// The group is a peer of the radio and no client: what the engine calls it by is no client's
// name, so it has no agreement, no pairwise key and no poll.
pub fn the_group_as_a_client(engine: &mut Both<'_, '_>, whose: Whose<2>) {
    if let Some(mut data) = engine.access_point()
        && let Whose::AccessPoint(group @ Member::Group) = whose
    {
        let _ = (data.refusals(), &group);
        #[cfg(ui_reject)]
        let _ = data.client(group); // ui-error: E0308
    }
}

// Nor has a station a group to send to: its access point does that.
pub fn the_group_of_a_station(engine: &mut Both<'_, '_>) {
    if let Some(mut data) = engine.station() {
        let _ = data.access_point();
        #[cfg(ui_reject)]
        let _ = data.group(); // ui-error: E0599
    }
}
