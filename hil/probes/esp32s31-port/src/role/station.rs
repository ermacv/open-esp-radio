//! A station alone.

use core::mem::MaybeUninit;

use oer_hil_services_wifi_port::{Protection, Refusal};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceRights, Station, TransmitGate};
use oer_protocols_ieee80211_core_datapath::engine::{EngineOfStation, Rest, RoomOf, StationLayout};

use super::as_station::{AGREEMENTS, GROUPS};
pub(crate) use super::as_station::{
    agrees, ask, asked, flows, join, numbered, opens, probe, probed, refusals, renew, rests, stops,
    unlink,
};
use super::{BUDGET, LENT, MSDU, On, RECEIVE, WINDOW, policy};
use crate::memory::{BUFFERS, MPDU, ProbePort, STAGING};
use crate::radio::Identity;

pub(crate) const PEERS: usize = 1;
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
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
>;

/// The board's address towards its peer.
pub(crate) const fn own(identity: &Identity, _at: u8) -> [u8; 6] {
    identity.station
}

/// The engine in its room.
pub(crate) fn place<'r, 'e, 'p, 'id>(
    room: &'r mut MaybeUninit<RoomOf<Engine<'r, 'e, 'p, 'id>>>,
    identity: &Identity,
    rights: Rights<'id>,
    gate: TransmitGate<'id>,
) -> Option<Occupied<'r, Engine<'r, 'e, 'p, 'id>>> {
    let own = super::individual(identity.station)?;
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

/// A station has no BSS of its own.
pub(crate) const fn start_bss(
    _on: On<'_, '_, '_, '_, '_>,
    _group: Protection,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// A station has no BSS of its own.
pub(crate) const fn end_bss(_on: On<'_, '_, '_, '_, '_>) {}
