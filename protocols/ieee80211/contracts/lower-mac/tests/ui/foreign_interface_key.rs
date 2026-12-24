#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, GroupKeyId, GroupPlace, GroupSlot, KeyStays, LinkCommands, NewGroup, Station,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
// A key slot names its interface by its type: a station's slot is not an
// access point's key place's.
pub fn install<'id, P: LinkCommands<'id>>(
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
    let new = NewGroup {
        key_id,
        key: &key,
        live: || (),
    };
    let _ = place.write(port, || Some(new), |()| KeyStays::Stays);
    let _ = station;
}
