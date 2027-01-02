//! A station alone.

use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_hil_services_wifi_port::{Interface, Protection, Refusal};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceRights, Retired, RoomsHome, Station, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{EngineOfStation, Rest, RoomOf, StationLayout};

use super::as_station::leaves;
use super::as_station::{AGREEMENTS, GROUPS};
pub(crate) use super::as_station::{
    asks, forge, join, listens, names, next, numbered, opens, probe, probed, probed as asked, raw,
    refusals, renew, says_mode, told_mode, unlink, unnames,
};
use super::{BUDGET, InterfaceNow, LENT, MSDU, On, RECEIVE, WINDOW, policy};
use crate::ends::{Crossing, Ends, Steadily, Steady};
use crate::memory::{BUFFERS, Fragments, MPDU, ProbePort, STAGING};
use crate::radio::Identity;

pub(crate) const PEERS: usize = 1;
pub(crate) type Layout = StationLayout<GROUPS, AGREEMENTS>;
pub(crate) type Rights<'id> = InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>;
pub(crate) type Engine<'r, 'e, 'p, 'id> = EngineOfStation<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    Steadily,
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
pub(crate) const fn own(identity: &Identity, _at: u8) -> IndividualAddress {
    identity.station
}

/// The engine in its room, with its places for MSDUs in fragments.
pub(crate) fn place<'r, 'e, 'p, 'id>(
    (room, fragments): (
        &'r mut MaybeUninit<RoomOf<Engine<'r, 'e, 'p, 'id>>>,
        &'r mut Fragments,
    ),
    (identity, steady): (&Identity, &'static Steady),
    rights: Rights<'id>,
    gate: TransmitGate<'id>,
) -> Option<Occupied<'r, Engine<'r, 'e, 'p, 'id>>> {
    let own = identity.station;
    Some(Engine::place(
        room,
        (
            oer_protocols_ieee80211_core_datapath::engine::OneShare,
            oer_protocols_ieee80211_core_datapath::engine::Lending {
                section: BUDGET,
                left_free: 4,
            },
        ),
        RECEIVE,
        (own, policy(steady)),
        rights,
        gate,
        fragments,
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

/// End the interface: the radio has no other.
pub(crate) fn ends_interface(on: On<'_, '_, '_, '_, '_>, of: Interface) -> Result<Rest, Refusal> {
    match of {
        Interface::Station => Ok(super::as_station::ends_interface(on)),
        Interface::AccessPoint => Err(Refusal::Role),
    }
}

/// Whether the interface ended, and what is left to do.
pub(crate) fn interface_now(on: On<'_, '_, '_, '_, '_>, _of: Interface) -> (Rest, InterfaceNow) {
    super::as_station::interface_now(on)
}

/// The engine goes with its installation, which is retired: every place that it was given is home.
pub(crate) fn ends<'id>(on: On<'_, '_, '_, '_, 'id>, retired: Retired<'id>) -> RoomsHome<'id> {
    let Ends { words, told, .. } = on.ends;
    on.engine.ends(
        retired,
        |end| leaves(end, words),
        |room| told.key = Crossing::Home(room),
    )
}
