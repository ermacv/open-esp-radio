//! An access point with places for four clients. It has no beacon and no group: its clients are told of it.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, InterfaceRights, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::{
    engine::{AccessPointLayout, Carrying, EngineOfAccessPoint, FlowingData, FreePeer, RoomOf},
    names::Client,
};
use oer_protocols_ieee80211_wire::{
    data::{DataHeaderTemplate, PeerQos},
    security::LinkProtection,
};

use super::{BUDGET, LENT, MEMBERS, MSDU, PlaceOf, RECEIVE, WINDOW, new_link, policy};
use crate::ends::Lent;
use crate::memory::{BUFFERS, Caps, ProbePort, STAGING, TX_BYTES};
use crate::radio::Identity;

pub(crate) type Role = AccessPoint;
const CLIENTS: usize = oer_hil_services_wifi_port::PEERS;
/// The clients and the group.
pub(crate) const PEERS: usize = CLIENTS + 1;
const GROUPS: usize = 1;
const AGREEMENTS: usize = 1;
pub(crate) type Layout = AccessPointLayout<CLIENTS, GROUPS, AGREEMENTS>;
pub(crate) type Rights<'id> = InterfaceRights<'id, AccessPoint, CLIENTS, GROUPS, AGREEMENTS>;
pub(crate) type Engine<'r, 'e, 'p, 'id> = EngineOfAccessPoint<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    PEERS,
    CLIENTS,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    TX_BYTES,
    BUFFERS,
    STAGING,
    WINDOW,
>;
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
pub(crate) type Flowing<'a, 'r, 'e, 'p, 'id> =
    FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
/// A peer's name.
pub(crate) type Name = Client<CLIENTS>;

/// The board's address in this role.
pub(crate) const fn own(identity: &Identity) -> [u8; 6] {
    identity.ap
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
    name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id> {
    data.client(name)
}

/// What is received: its own BSS, whoever the peer is.
pub(crate) fn rule(_peer: IndividualAddress) -> Option<AccessPointReceive<Caps>> {
    MEMBERS.map(|filter| AccessPointReceive { filter })
}

/// Link the peer.
pub(crate) fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    protection: LinkProtection,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let header = DataHeaderTemplate::to_client(peer, own, PeerQos::NonQos, protection);
    Some(free.link(new_link(header), Carrying::Carrying, turn))
}
