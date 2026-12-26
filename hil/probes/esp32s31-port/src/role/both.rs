//! A station of one network and the access point of another, on one radio. Its peer zero is the
//! station's access point, and its clients come behind it.

use core::mem::MaybeUninit;

use oer_hil_services_wifi_port::{Join, Refusal, Renew};
use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, InterfaceRights, LiveRunning, Station, Stopped, TransmitGate,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    BothAddresses, BothLayout, EngineOfBoth, Peer, Rest, RoomOf, RxRefusals,
};

use super::{
    BUDGET, CLIENTS, LENT, MSDU, On, RECEIVE, WINDOW, as_access_point,
    as_access_point::AGREEMENTS,
    as_station::{self, AGREEMENTS as STATION_AGREEMENTS, GROUPS as STATION_GROUPS},
    policy,
};
use crate::memory::{BUFFERS, MPDU, ProbePort, STAGING};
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
pub(crate) const fn own(identity: &Identity, at: u8) -> [u8; 6] {
    match at {
        0 => identity.station,
        _ => identity.ap,
    }
}

pub(crate) use as_access_point::{end_bss, start_bss};
pub(crate) use as_station::{probe, probed};

/// The engine in its room.
pub(crate) fn place<'r, 'e, 'p, 'id>(
    room: &'r mut MaybeUninit<RoomOf<Engine<'r, 'e, 'p, 'id>>>,
    identity: &Identity,
    rights: Rights<'id>,
    gate: TransmitGate<'id>,
) -> Option<Occupied<'r, Engine<'r, 'e, 'p, 'id>>> {
    let own = BothAddresses::new(
        super::individual(identity.station)?,
        super::individual(identity.ap)?,
    )?;
    Some(Engine::place(
        room,
        BUDGET,
        RECEIVE,
        (own, policy(), policy()),
        rights,
        gate,
        &mut [],
    ))
}

pub(crate) fn flows<'id>(engine: &mut Engine<'_, '_, '_, 'id>, live: &LiveRunning<'id>) {
    as_station::flows(engine, live);
    as_access_point::flows(engine, live);
}

/// The gate is the radio's: either interface's data lends it.
pub(crate) fn opens<'id>(on: On<'_, '_, '_, '_, 'id>, live: &LiveRunning<'id>) -> Option<Rest> {
    as_station::opens(on, live)
}

pub(crate) fn stops(mut on: On<'_, '_, '_, '_, '_>) -> Option<Rest> {
    let station = as_station::stops(on.again())?;
    Some(station.and(as_access_point::stops(on)?))
}

pub(crate) fn rests<'id>(mut on: On<'_, '_, '_, '_, 'id>, stopped: &Stopped<'id>) {
    as_station::rests(on.again(), stopped);
    as_access_point::rests(on, stopped);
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

pub(crate) fn join(on: On<'_, '_, '_, '_, '_>, join: &Join, own: [u8; 6]) -> Result<Rest, Refusal> {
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
