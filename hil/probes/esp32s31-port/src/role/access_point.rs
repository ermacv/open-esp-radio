//! An access point alone, with places for four clients.

use core::mem::MaybeUninit;

use oer_hil_services_wifi_port::{Key, Refusal};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{AccessPoint, InterfaceRights, TransmitGate};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointLayout, Agreed, EngineOfAccessPoint, FrameEnd, Rest, RoomOf,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use super::as_access_point::AGREEMENTS;
pub(crate) use super::as_access_point::{
    end_bss, flows, join, numbered, opens, refusals, renew, rests, start_bss, stops, unlink,
};
use super::{BUDGET, CLIENTS, LENT, MSDU, On, RECEIVE, WINDOW, policy};
use crate::memory::{BUFFERS, MPDU, ProbePort, STAGING};
use crate::radio::Identity;

/// The clients and the group.
pub(crate) const PEERS: usize = CLIENTS + 1;
const GROUPS: usize = 1;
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
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
>;

/// The board's address towards each of its peers.
pub(crate) const fn own(identity: &Identity, _at: u8) -> [u8; 6] {
    identity.ap
}

/// The engine in its room.
pub(crate) fn place<'r, 'e, 'p, 'id>(
    room: &'r mut MaybeUninit<RoomOf<Engine<'r, 'e, 'p, 'id>>>,
    identity: &Identity,
    rights: Rights<'id>,
    gate: TransmitGate<'id>,
) -> Option<Occupied<'r, Engine<'r, 'e, 'p, 'id>>> {
    let own = super::individual(identity.ap)?;
    Some(Engine::place(
        room,
        BUDGET,
        RECEIVE,
        (own, policy()),
        rights,
        gate,
        &mut [],
    ))
}

/// An access point asks nobody, and receives nothing of its own group.
pub(crate) const fn probe(
    _on: On<'_, '_, '_, '_, '_>,
    _own: [u8; 6],
    _key: Option<Key>,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// An access point asks for no agreement here.
pub(crate) const fn ask(
    _on: On<'_, '_, '_, '_, '_>,
    _asked: AgreementAsk,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// None is under way.
pub(crate) const fn asked(_on: On<'_, '_, '_, '_, '_>) -> Option<FrameEnd> {
    None
}

/// It has none.
pub(crate) const fn agrees(
    _on: On<'_, '_, '_, '_, '_>,
    _tid: WmmUserPriority,
    _agreed: Agreed,
) -> Rest {
    Rest::Event
}

/// None is under way.
pub(crate) const fn probed(_on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    (Rest::Event, None)
}
