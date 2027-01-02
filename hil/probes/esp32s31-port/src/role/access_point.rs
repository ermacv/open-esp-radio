//! An access point alone.

use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_hil_services_wifi_port::{Interface, Key, PowerMode, Refusal};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, InterfaceRights, Retired, RoomsHome, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointLayout, AccessPointRoom, EngineOfAccessPoint, FrameEnd, Rest, RoomOf,
};

use super::as_access_point::{AGREEMENTS, leaves};
pub(crate) use super::as_access_point::{
    asked, asks, end_bss, join, names, next, numbered, opens, refusals, renew, start_bss, unlink,
    unnames,
};
use super::{BUDGET, CLIENTS, InterfaceNow, LENT, MSDU, On, RECEIVE, WINDOW, policy};
use crate::ends::{Crossing, Ends, Steadily, Steady};
use crate::memory::{BUFFERS, Fragments, MPDU, ProbePort, STAGING};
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
    Steadily,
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
pub(crate) const fn own(identity: &Identity, _at: u8) -> IndividualAddress {
    identity.ap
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
    let own = identity.ap;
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

/// An access point asks nobody, and receives nothing of its own group.
pub(crate) const fn probe(
    _on: On<'_, '_, '_, '_, '_>,
    _own: [u8; 6],
    _key: Option<Key>,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// MEASURE.
pub(crate) const fn raw(
    _on: On<'_, '_, '_, '_, '_>,
    _frame: &oer_hil_services_wifi_port::Raw,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// An access point has no frame of a controller's own to give.
pub(crate) const fn forge(
    _on: On<'_, '_, '_, '_, '_>,
    _from: [u8; 6],
    _asked: &oer_hil_services_wifi_port::Forge,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// An access point has no station's rule.
pub(crate) const fn listens(
    _on: On<'_, '_, '_, '_, '_>,
    _to: oer_hil_services_wifi_port::Hears,
) -> Result<(), Refusal> {
    Err(Refusal::Role)
}

/// An access point has no mode of a station's.
pub(crate) const fn says_mode(
    _on: On<'_, '_, '_, '_, '_>,
    _mode: PowerMode,
) -> Result<Rest, Refusal> {
    Err(Refusal::Role)
}

/// None is under way.
pub(crate) const fn told_mode(_on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    (Rest::Event, None)
}

/// None is under way.
pub(crate) const fn probed(_on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    (Rest::Event, None)
}

/// End the interface: the radio has no other.
pub(crate) fn ends_interface(on: On<'_, '_, '_, '_, '_>, of: Interface) -> Result<Rest, Refusal> {
    match of {
        Interface::AccessPoint => Ok(super::as_access_point::ends_interface(on)),
        Interface::Station => Err(Refusal::Role),
    }
}

/// Whether the interface ended, and what is left to do.
pub(crate) fn interface_now(on: On<'_, '_, '_, '_, '_>, _of: Interface) -> (Rest, InterfaceNow) {
    super::as_access_point::interface_now(on)
}

/// The engine goes with its installation, which is retired: every place that it was given is home.
pub(crate) fn ends<'id>(on: On<'_, '_, '_, '_, 'id>, retired: Retired<'id>) -> RoomsHome<'id> {
    let Ends { words, told, .. } = on.ends;
    let mut bss = None;
    let home = on.engine.ends(
        retired,
        |end| leaves(end, words),
        |room| match room {
            AccessPointRoom::Key(room) => told.key = Crossing::Home(room),
            AccessPointRoom::Bss(room) => bss = Some(room),
        },
    );
    if let Some(room) = bss {
        words.bss = Crossing::Home(room);
    }
    home
}
