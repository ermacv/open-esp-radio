//! A station of one network and the access point of another, on one radio. Its peer zero is the
//! station's access point, and its clients come behind it.

use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_hil_services_wifi_port::{Interface, Join, Refusal, Renew};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, InterfaceRights, Retired, RoomsHome, Running, Station, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointRoom, BothAddresses, BothLayout, EitherEnd, EngineOfBoth, FrameEnd, Peer, Rest,
    RoomOf, RxRefusals,
};
use oer_protocols_ieee80211_wire::{block_ack::frame::BlockAckWindow, sequence::SequenceNumber};

use super::{
    BUDGET, CLIENTS, InterfaceNow, LENT, MSDU, On, RECEIVE, WINDOW, as_access_point,
    as_access_point::AGREEMENTS,
    as_station::{self, AGREEMENTS as STATION_AGREEMENTS, GROUPS as STATION_GROUPS},
    policy,
};
use crate::ends::{Crossing, Ends, Steadily, Steady};
use crate::memory::{BUFFERS, Fragments, MPDU, ProbePort, STAGING};
use crate::radio::Identity;

/// The station's access point, the clients and the group.
pub(crate) const PEERS: usize = CLIENTS + 2;
const GROUPS: usize = 1;
pub(crate) type Layout =
    BothLayout<CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS>;
pub(crate) type Rights<'id> = (
    InterfaceRights<'id, Station, 1, STATION_GROUPS, STATION_AGREEMENTS>,
    InterfaceRights<'id, AccessPoint, CLIENTS, GROUPS, AGREEMENTS>,
);
pub(crate) type Engine<'r, 'e, 'p, 'id> = EngineOfBoth<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    Steadily,
    PEERS,
    CLIENTS,
    LENT,
    STATION_GROUPS,
    STATION_AGREEMENTS,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
>;

/// The board's address towards peer `at`.
pub(crate) const fn own(identity: &Identity, at: u8) -> IndividualAddress {
    match at {
        0 => identity.station,
        _ => identity.ap,
    }
}

pub(crate) use as_access_point::{end_bss, start_bss};
pub(crate) use as_station::{listens, probe, probed};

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
    let own = BothAddresses::new(identity.station, identity.ap)?;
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
        (own, policy(steady), policy(steady)),
        rights,
        gate,
        fragments,
    ))
}

/// End one of the interfaces, whatever else goes on with the radio.
pub(crate) fn ends_interface(on: On<'_, '_, '_, '_, '_>, of: Interface) -> Result<Rest, Refusal> {
    Ok(match of {
        Interface::Station => as_station::ends_interface(on),
        Interface::AccessPoint => as_access_point::ends_interface(on),
    })
}

/// Whether that interface ended, and what is left to do.
pub(crate) fn interface_now(on: On<'_, '_, '_, '_, '_>, of: Interface) -> (Rest, InterfaceNow) {
    match of {
        Interface::Station => as_station::interface_now(on),
        Interface::AccessPoint => as_access_point::interface_now(on),
    }
}

/// The gate is the radio's: either interface's data lends it.
pub(crate) fn opens<'id>(on: On<'_, '_, '_, '_, 'id>, running: &Running<'id>) -> Option<Rest> {
    as_station::opens(on, running)
}

pub(crate) fn in_parts(
    engine: &mut Engine<'_, '_, '_, '_>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::UnitsInParts> {
    as_station::in_parts(engine)
}

/// The radio's, which both count in one place.
pub(crate) fn refusals(engine: &mut Engine<'_, '_, '_, '_>) -> Option<RxRefusals> {
    as_station::refusals(engine)
}

pub(crate) fn numbered(at: u8) -> Result<Peer<PEERS>, Refusal> {
    match at.checked_sub(1) {
        None => as_station::numbered(at),
        Some(at) => as_access_point::numbered(at),
    }
}

pub(crate) fn join(
    on: On<'_, '_, '_, '_, '_>,
    join: &Join,
    own: IndividualAddress,
) -> Result<Rest, Refusal> {
    match join.at.checked_sub(1) {
        None => as_station::join(on, join, own),
        Some(at) => as_access_point::join(on, &Join { at, ..*join }, own),
    }
}

pub(crate) fn renew(on: On<'_, '_, '_, '_, '_>, renew: Renew) -> Result<Rest, Refusal> {
    match renew.at.checked_sub(1) {
        None => as_station::renew(on, renew),
        Some(at) => as_access_point::renew(on, Renew { at, ..renew }),
    }
}

pub(crate) fn unlink(on: On<'_, '_, '_, '_, '_>, at: u8) -> Result<Rest, Refusal> {
    match at.checked_sub(1) {
        None => as_station::unlink(on, at),
        Some(at) => as_access_point::unlink(on, at),
    }
}

pub(crate) fn names(on: On<'_, '_, '_, '_, '_>, at: u8) -> Result<Rest, Refusal> {
    match at.checked_sub(1) {
        None => as_station::names(on, at),
        Some(at) => as_access_point::names(on, at),
    }
}

pub(crate) fn next(on: On<'_, '_, '_, '_, '_>, at: u8) -> Result<Option<SequenceNumber>, Refusal> {
    match at.checked_sub(1) {
        None => as_station::next(on, at),
        Some(at) => as_access_point::next(on, at),
    }
}

pub(crate) fn unnames(
    on: On<'_, '_, '_, '_, '_>,
    at: u8,
    window: Option<BlockAckWindow>,
) -> Result<Rest, Refusal> {
    match at.checked_sub(1) {
        None => as_station::unnames(on, at, window),
        Some(at) => as_access_point::unnames(on, at, window),
    }
}

pub(crate) fn asks(
    on: On<'_, '_, '_, '_, '_>,
    at: u8,
    between: ([u8; 6], [u8; 6]),
    first: SequenceNumber,
) -> Result<Rest, Refusal> {
    match at.checked_sub(1) {
        None => as_station::asks(on, at, between, first),
        Some(at) => as_access_point::asks(on, at, between, first),
    }
}

/// Of the interface that asked: the other has no frame out.
pub(crate) fn asked(mut on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    let (owed, end) = as_station::probed(on.again());
    if end.is_some() {
        return (owed, end);
    }
    let (then, end) = as_access_point::asked(on);
    (owed.and(then), end)
}

/// The engine goes with its installation, which is retired: every place that it was given is home.
pub(crate) fn ends<'id>(on: On<'_, '_, '_, '_, 'id>, retired: Retired<'id>) -> RoomsHome<'id> {
    let Ends { words, told, .. } = on.ends;
    let mut bss = None;
    let home = on.engine.ends(
        retired,
        |end| match end {
            EitherEnd::Station(end) => as_station::leaves(end, words),
            EitherEnd::AccessPoint(end) => as_access_point::leaves(end, words),
        },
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
