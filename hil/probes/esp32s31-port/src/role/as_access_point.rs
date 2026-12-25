//! The access point's interface: its clients are told of it, for it has no beacon and no group.

use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{Carrying, FlowingData, FreePeer},
    names::Client,
};
use oer_protocols_ieee80211_wire::{
    data::{DataHeaderTemplate, PeerQos},
    security::LinkProtection,
};

use super::{CLIENTS, Engine, PlaceOf, WINDOW, new_link};
use crate::ends::Lent;
use crate::memory::{Caps, ProbePort, STAGING};

pub(super) const AGREEMENTS: usize = 1;
/// The peers of the interface.
const COUNT: usize = CLIENTS;
/// Its group key's place is its group's.
pub(crate) type Part<'r, 'e, 'p, 'id> = oer_protocols_ieee80211_core_datapath::engine::Part<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    AccessPoint,
    CLIENTS,
    0,
    AGREEMENTS,
    STAGING,
    WINDOW,
>;
type Flowing<'a, 'r, 'e, 'p, 'id> = FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
type Name = Client<CLIENTS>;

/// The place of the peer `name`.
fn peer<'a, 'r, 'e, 'p, 'id>(
    data: &'a mut Flowing<'_, 'r, 'e, 'p, 'id>,
    name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id, Part<'r, 'e, 'p, 'id>> {
    data.client(name)
}

/// What is received: its own BSS, whoever the peer is.
fn rule(_peer: IndividualAddress) -> Option<AccessPointReceive<Caps>> {
    SupportedFilter::new(oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER)
        .map(|filter| AccessPointReceive { filter })
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    protection: LinkProtection,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let header = DataHeaderTemplate::to_client(peer, own, PeerQos::NonQos, protection);
    Some(free.link(new_link(header), Carrying::Carrying, turn))
}

super::commands!();
// Of a radio that is both, the station's answers.
#[cfg(not(feature = "both"))]
super::radio!();
