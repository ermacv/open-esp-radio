//! A station: its one peer is its access point.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceRights, Station, StationReceive, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        Carrying, EngineOfStation, FlowingData, FreePeer, RoomOf, StationLayout, StationLink,
    },
    names::PeerOf,
    plane::BssData,
};
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    data::{DataHeaderTemplate, PeerQos},
    security::LinkProtection,
};

use super::{BUDGET, LENT, MEMBERS, MSDU, PlaceOf, RECEIVE, WINDOW, new_link, policy};
use crate::ends::Lent;
use crate::memory::{BUFFERS, Caps, ProbePort, STAGING, TX_BYTES};
use crate::radio::Identity;

pub(crate) type Role = Station;
pub(crate) const PEERS: usize = 1;
const GROUPS: usize = 1;
const AGREEMENTS: usize = 1;
pub(crate) type Layout = StationLayout<GROUPS, AGREEMENTS>;
pub(crate) type Rights<'id> = InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>;
pub(crate) type Engine<'r, 'e, 'p, 'id> = EngineOfStation<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    TX_BYTES,
    BUFFERS,
    STAGING,
    WINDOW,
>;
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
pub(crate) type Flowing<'a, 'r, 'e, 'p, 'id> =
    FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
/// A peer's name.
pub(crate) type Name = PeerOf<Station, 1>;

/// The board's address in this role.
pub(crate) const fn own(identity: &Identity) -> [u8; 6] {
    identity.station
}

/// The engine in its room.
pub(crate) fn place<'r, 'e, 'p, 'id>(
    room: &'r mut MaybeUninit<RoomOf<Engine<'r, 'e, 'p, 'id>>>,
    own: IndividualAddress,
    rights: Rights<'id>,
    gate: TransmitGate<'id>,
) -> Occupied<'r, Engine<'r, 'e, 'p, 'id>> {
    Engine::place(
        room,
        BUDGET,
        RECEIVE,
        (own, policy()),
        rights,
        gate,
        &mut [],
    )
}

/// The place of the peer `name`.
pub(crate) fn peer<'a, 'r, 'e, 'p, 'id>(
    data: &'a mut Flowing<'_, 'r, 'e, 'p, 'id>,
    _name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id> {
    data.access_point()
}

/// What is received: the BSS of `peer`.
pub(crate) fn rule(peer: IndividualAddress) -> Option<StationReceive<Caps>> {
    MEMBERS.map(|filter| StationReceive::Bss {
        bssid: peer,
        filter,
    })
}

/// Link the peer.
pub(crate) fn link<'r, 'e, 'p, 'id>(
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
