#![no_std]
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    KeyNow, KeyPlace, LinkCommands, PairwiseSlot, Station, data::Sealed,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::security::Spp;
// A key is written through its place, which writes the successor of the
// slot it lends: the port's write is sealed, no holder calls it.
pub fn install<'id, P: LinkCommands<'id>>(
    port: &mut P,
    slot: PairwiseSlot<'id, Station>,
    peer: IndividualAddress,
    key: Ccmp128Key,
    spp: Spp,
) {
    #[cfg(ui_reject)]
    port.install_pairwise(Sealed(()), &slot, peer, &key, spp); // ui-error: E0423
    let mut place = KeyPlace::<'id, Station>::new(slot);
    if let KeyNow::Empty(empty) = place.now() {
        let _ = empty.install(port, peer, &key, spp, ());
    }
}
