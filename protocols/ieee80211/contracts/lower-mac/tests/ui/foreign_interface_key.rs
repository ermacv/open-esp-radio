#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, ControlCommands, GroupKeyId, GroupNow, GroupPlace, GroupSlot, Station,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
// A key slot names its interface by its type: a station's slot is not an
// access point's key place's.
pub fn install<'id, P: ControlCommands<'id>>(
    port: &mut P,
    station: GroupSlot<'id, Station>,
    access_point: GroupSlot<'id, AccessPoint>,
    key_id: GroupKeyId,
    key: Ccmp128Key,
) {
    #[cfg(ui_reject)]
    let mut place = GroupPlace::<'id, AccessPoint>::new(station); // ui-error: E0308
    #[cfg(not(ui_reject))]
    let mut place = GroupPlace::<'id, AccessPoint>::new(access_point);
    if let GroupNow::Empty(empty) = place.now() {
        let _ = empty.install(port, key_id, &key, ());
    }
    let _ = station;
}
