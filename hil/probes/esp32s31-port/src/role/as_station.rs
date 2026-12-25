//! The station's interface: its one peer is its access point.

use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{Station, StationReceive, SupportedFilter};
use oer_protocols_ieee80211_core_datapath::{
    engine::{Carrying, FlowingData, FreePeer, StationLink},
    names::PeerOf,
    plane::BssData,
};
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    data::{DataHeaderTemplate, PeerQos},
    security::LinkProtection,
};

use super::{Engine, PlaceOf, WINDOW, new_link};
use crate::ends::Lent;
use crate::memory::{Caps, ProbePort, STAGING};

pub(super) const GROUPS: usize = 1;
pub(super) const AGREEMENTS: usize = 1;
/// The peers of the interface.
const COUNT: usize = 1;
pub(crate) type Part<'r, 'e, 'p, 'id> = oer_protocols_ieee80211_core_datapath::engine::Part<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    Station,
    1,
    GROUPS,
    AGREEMENTS,
    STAGING,
    WINDOW,
>;
type Flowing<'a, 'r, 'e, 'p, 'id> = FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
type Name = PeerOf<Station, 1>;

/// The place of the peer.
fn peer<'a, 'r, 'e, 'p, 'id>(
    data: &'a mut Flowing<'_, 'r, 'e, 'p, 'id>,
    _name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id, Part<'r, 'e, 'p, 'id>> {
    data.access_point()
}

/// What is received: the BSS of `peer`.
fn rule(peer: IndividualAddress) -> Option<StationReceive<Caps>> {
    SupportedFilter::new(oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER).map(
        |filter| StationReceive::Bss {
            bssid: peer,
            filter,
        },
    )
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    protection: LinkProtection,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let header = DataHeaderTemplate::to_access_point(
        OwnAddress::new(own),
        Bssid::new(peer)?,
        PeerQos::NonQos,
        protection,
    );
    let link = StationLink {
        bss: BssData::unknown(),
        link: new_link(header),
    };
    Some(free.link(link, Carrying::Carrying, turn))
}

super::commands!();
super::radio!();
