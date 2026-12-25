//! The places of the engine's tables.
//!
//! An engine is built where it stays, a table at a time: safe code writes no field of a value that
//! is not there yet, so each table, and the engine itself, has a place of its own in the room, and
//! the engine holds the filled ones ([`Occupied`]). A
//! table that is alike for every engine is filled by a constant; one with a right an element, an
//! element at a time. As the engine is let go each table drops what it holds: a unit's buffer goes
//! home, and a key that waits to be written is erased.
//!
//! A room names the brand of its installation, so it is no static. It is laid on a static that names
//! nothing ([`Ground`](oer_portable_memory_placement::Ground)), for the installation's time.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::PortBase;

use super::access_point::{AccessPointLane, AccessPointTickets};
use super::group::GroupPeer;
use super::receive::ReceiveRoom;
use super::station::StationLane;
use super::{Engine, EnginePort};
use crate::queues::TxQueues;

/// What has tables that lie in a room.
pub trait Roomed {
    /// The places of its tables.
    type Room;
    /// The room with nothing in it.
    const EMPTY: Self::Room;
}

/// The room of an engine of type `E`: `Ground<{ size_of::<RoomOf<E>>() }>` takes it.
pub type RoomOf<E> = <E as Roomed>::Room;

/// The places of an [`Engine`] and its tables.
pub struct EngineRoom<
    'r,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Roomed,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> {
    pub(super) engine:
        MaybeUninit<Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>>,
    pub(super) receive: ReceiveRoom<'r, 'id, P::Held, STAGING>,
    pub(super) queues: MaybeUninit<TxQueues<PEERS>>,
    pub(super) parts: S::Room,
}

impl<
    'r,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Roomed,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Roomed for Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
{
    type Room = EngineRoom<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>;
    const EMPTY: Self::Room = EngineRoom {
        engine: MaybeUninit::uninit(),
        receive: ReceiveRoom::EMPTY,
        queues: MaybeUninit::uninit(),
        parts: S::EMPTY,
    };
}

/// It has no table: it is some words, in the engine.
impl<T, B, K: 'static> Roomed for StationLane<T, B, K> {
    type Room = ();
    const EMPTY: () = ();
}

/// It has a place a client, and lies in a place of its own.
impl<T: AccessPointTickets, B, K: 'static, const CLIENTS: usize> Roomed
    for AccessPointLane<T, B, K, CLIENTS>
{
    type Room = MaybeUninit<Self>;
    const EMPTY: Self::Room = MaybeUninit::uninit();
}

/// It has no table, and a place of its own.
impl<'id, P: PortBase<'id>, const GROUPS: usize> Roomed for GroupPeer<'id, P, GROUPS> {
    type Room = MaybeUninit<Self>;
    const EMPTY: Self::Room = MaybeUninit::uninit();
}

/// What lies in a room, with its tables.
impl<T: Roomed> Roomed for Occupied<'_, T> {
    type Room = T::Room;
    const EMPTY: Self::Room = T::EMPTY;
}

impl<A: Roomed, B: Roomed> Roomed for (A, B) {
    type Room = (A::Room, B::Room);
    const EMPTY: Self::Room = (A::EMPTY, B::EMPTY);
}

impl<A: Roomed, B: Roomed, C: Roomed> Roomed for (A, B, C) {
    type Room = (A::Room, B::Room, C::Room);
    const EMPTY: Self::Room = (A::EMPTY, B::EMPTY, C::EMPTY);
}

impl<A: Roomed, B: Roomed, C: Roomed, D: Roomed, E: Roomed> Roomed for (A, B, C, D, E) {
    type Room = (A::Room, B::Room, C::Room, D::Room, E::Room);
    const EMPTY: Self::Room = (A::EMPTY, B::EMPTY, C::EMPTY, D::EMPTY, E::EMPTY);
}
