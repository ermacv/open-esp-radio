//! The engine's end, behind its installation's retirement: everything that crossed to it from the
//! composition goes back, and its gate makes the right that the release takes.
//!
//! What it may have, and which of the two closures takes it:
//!
//! - a command whose end was not asked for, with the rooms that it brought: its end;
//! - the room of a pairwise key that was written, or that waited as the data stopped, and that no
//!   command waits for ([`Engine::key_room`]): a room;
//! - the room of a BSS that ran, with no [`Stop`](super::BssCommand::Stop) taken: a room.
//!
//! Nothing is refused and nothing is asked again: a retired radio carries no frame and writes no key,
//! so each command has come to what it comes to.

use oer_protocols_ieee80211_contracts_lower_mac::{ReceivePort, Retired, RoomsHome, TxTypes};
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;

use super::access_point::{AccessPointEnd, AccessPointTickets, EmptyBssRoom, bss_ends};
use super::keys::EmptyKeyRoom;
use super::part::{AccessPointParts, Both, Parts, StationParts};
use super::station::{EmptyRooms, FrameEnd, FramePlace, StationEnd, Then, Unsent, station_ends};
use super::{Engine, EnginePort, Peer};
use crate::own::Fate;

/// What the parts of an engine have of their controllers', and give back at its end.
pub trait GivesBack {
    /// The end of a command, without a block for the next frame: the retired port lends none.
    type End;
    /// A room that no command's end brings.
    type Room: From<EmptyKeyRoom>;

    /// Give the end of each command, and the rooms but the keys'.
    fn gives_back(&mut self, end: &mut impl FnMut(Self::End), room: &mut impl FnMut(Self::Room));
}

/// A room that an access point's engine gives back at its end beside its commands' ends.
pub enum AccessPointRoom<K: 'static> {
    /// Of a pairwise key.
    Key(EmptyKeyRoom),
    /// Of the BSS that ran.
    Bss(EmptyBssRoom<K>),
}

impl<K> From<EmptyKeyRoom> for AccessPointRoom<K> {
    fn from(room: EmptyKeyRoom) -> Self {
        Self::Key(room)
    }
}

/// The end of a command of either interface's controller.
pub enum EitherEnd<S, A> {
    Station(S),
    AccessPoint(A),
}

impl<T, B> FramePlace<T, B> {
    /// What a frame came to that `sent` tells the last of, its ticket with it; the keys that would
    /// have followed it are erased, and lie in `rooms`.
    pub(super) fn leaves(
        self,
        sent: Option<Fate>,
        rooms: &mut EmptyRooms,
    ) -> Option<(T, FrameEnd)> {
        match self {
            Self::Free => None,
            // Its block, like that of a refused one, is the port's and goes home by itself; behind a
            // retirement none is out.
            Self::Behind(ticket, frame) => {
                rooms.of(Then::Keys(frame.before));
                rooms.of(frame.then);
                Some((ticket, FrameEnd::NotSent(Unsent::Stopped)))
            }
            Self::Lies(ticket, then) => {
                rooms.of(then);
                // Nobody knows of one that nothing was told of.
                Some((
                    ticket,
                    sent.map_or(FrameEnd::NotAcknowledged, FrameEnd::from),
                ))
            }
            Self::Follows(ticket, end, _) | Self::Ended(ticket, end) => Some((ticket, end)),
            Self::Refused(ticket, why, _, _) => Some((ticket, FrameEnd::NotSent(why))),
        }
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + GivesBack,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The engine ends with its installation, which is retired: `end` takes the end of each command
    /// that was not asked for, `room` every other room that crossed here, and the release takes what
    /// this answers. No run follows: a retired radio does not start.
    pub fn ends(
        &mut self,
        retired: Retired<'id>,
        mut end: impl FnMut(S::End),
        mut room: impl FnMut(S::Room),
    ) -> RoomsHome<'id> {
        // The place of a key that a frame brought goes with the frame's end.
        for peer in Peer::every() {
            let home = self.parts.forget_key(peer);
            self.key_home(peer, home);
        }
        self.parts.gives_back(&mut end, &mut room);
        for peer in Peer::every() {
            if let Some(key) = self.parts.key_room(peer) {
                room(key.into());
            }
        }
        self.gate.rooms_home(retired)
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> GivesBack for StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    type End = StationEnd<T, (), P::Caps>;
    type Room = EmptyKeyRoom;

    fn gives_back(&mut self, end: &mut impl FnMut(Self::End), _: &mut impl FnMut(Self::Room)) {
        let (station, lane) = self;
        station_ends(station, lane, end);
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> GivesBack
    for AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    type End = AccessPointEnd<T, P::Caps, CLIENTS>;
    type Room = AccessPointRoom<P::Caps>;

    fn gives_back(&mut self, end: &mut impl FnMut(Self::End), room: &mut impl FnMut(Self::Room)) {
        let (access_point, _, lane) = self;
        if let Some(bss) = bss_ends(access_point, lane, end) {
            room(AccessPointRoom::Bss(bss));
        }
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> GivesBack
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    type End = EitherEnd<StationEnd<T, (), P::Caps>, AccessPointEnd<A, P::Caps, CLIENTS>>;
    type Room = AccessPointRoom<P::Caps>;

    fn gives_back(&mut self, end: &mut impl FnMut(Self::End), room: &mut impl FnMut(Self::Room)) {
        let (station, access_point, _, station_lane, lane) = self;
        station_ends(station, station_lane, &mut |ended| {
            end(EitherEnd::Station(ended))
        });
        let bss = bss_ends(access_point, lane, &mut |ended| {
            end(EitherEnd::AccessPoint(ended));
        });
        if let Some(bss) = bss {
            room(AccessPointRoom::Bss(bss));
        }
    }
}
