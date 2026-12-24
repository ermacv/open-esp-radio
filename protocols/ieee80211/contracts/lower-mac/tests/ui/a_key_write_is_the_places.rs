#![no_std]
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    KeyPlace, LinkCommands, NewPairwise, PairwiseSlot, Station, data::Sealed,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
// A key is written through its place, which writes the successor of the
// slot it lends: the port's write is sealed, no holder calls it.
pub fn install<'id, P: LinkCommands<'id>>(
    port: &mut P,
    slot: PairwiseSlot<'id, Station>,
    peer: IndividualAddress,
    key: Ccmp128Key,
) {
    #[cfg(ui_reject)]
    port.install_pairwise(Sealed(()), &slot, peer, &key); // ui-error: E0423
    let mut place = KeyPlace::<'id, Station, (), _>::new(slot, key);
    let _ = place.write(
        port,
        |key| {
            Some(NewPairwise {
                peer,
                key,
                live: || (),
            })
        },
        |_| {},
        |()| None,
    );
}
