//! An engine that goes with its installation gives back every room that it was given, each once, and
//! the end of every command that nobody asked for.

use super::both::{BothEngine, Layout, both};
use super::commanded::{self, given, order};
use super::sleep::Two;
use super::{clients_commanded as clients, *};
use oer_protocols_ieee80211_contracts_lower_mac::{RadioPort as _, StopFrom, StopPoll, StopRight};
use oer_protocols_ieee80211_core_upper_mac::block_ack::Agreed;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use std::collections::BTreeMap;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

/// The rooms that an engine was given, by their places in memory, and how often each came back.
#[derive(Default)]
struct Rooms(BTreeMap<usize, u8>);

impl Rooms {
    fn gave<T>(&mut self, room: &T) {
        let before = self.0.insert(core::ptr::from_ref(room).addr(), 0);
        assert_eq!(before, None, "each room is another");
    }

    fn came<T>(&mut self, room: &MaybeUninit<T>) {
        let times = self.0.get_mut(&core::ptr::from_ref(room).addr());
        *times.expect("it was given") += 1;
    }

    fn keys(&mut self, keys: EmptyRooms) {
        if let Some(room) = keys.pairwise {
            self.came(room);
        }
        if let Some(room) = keys.group {
            self.came(room);
        }
    }

    fn station(&mut self, end: StationEnd<(), (), ModelCaps>) {
        match end {
            StationEnd::Frame(_, _, (), keys) => self.keys(keys),
            StationEnd::Linked(_, _, room) => self.came(room),
            _ => {}
        }
    }

    fn access_point(&mut self, end: AccessPointEnd<(), ModelCaps, 2>) {
        match end {
            AccessPointEnd::Bss(BssEnd::Frame(_, _, (), keys)) => self.keys(keys),
            AccessPointEnd::Bss(BssEnd::Started(_, starts, key)) => {
                if let Starts::Refused(_, room) = starts {
                    self.came(room);
                }
                if let Some(key) = key {
                    self.came(key);
                }
            }
            AccessPointEnd::Bss(BssEnd::Stopped(_, Some(room))) => self.came(room),
            AccessPointEnd::Bss(BssEnd::Closes(_)) => {}
            AccessPointEnd::Bss(BssEnd::GroupKeyed(_, done, room)) => {
                assert_eq!(done, Done::Stopped);
                self.came(room);
            }
            AccessPointEnd::Client(ClientEnd {
                word: ClientEndWord::Linked(_, room),
                ..
            }) => self.came(room),
            _ => {}
        }
    }

    fn room(&mut self, room: AccessPointRoom<ModelCaps>) {
        match room {
            AccessPointRoom::Key(room) => self.came(room),
            AccessPointRoom::Bss(room) => self.came(room),
        }
    }

    /// `count` rooms were given, and each came back once.
    fn are_home(&self, count: usize, of: impl core::fmt::Debug) {
        let came: Vec<_> = self.0.values().copied().collect();
        assert_eq!(came, std::vec![1; count], "{of:?}");
    }
}

/// The installation of `$engine` over `$around` is retired as it stands: the data stops, the radio,
/// the places rest.
macro_rules! retired {
    ($engine:expr, $around:expr, $right:expr) => {{
        let (mut right, mut cx): (StopRight<'_>, _) = (
            $right,
            core::task::Context::from_waker(core::task::Waker::noop()),
        );
        let _ = stop_data!($engine, &mut $around.turn());
        let running = $around.live.take().unwrap();
        let port = &mut $around.port;
        let stopping = port.stop(&mut right, StopFrom::Running(running));
        let now = Instant::from_micros($around.micros);
        let StopPoll::Stopped(stopped) = port.poll_stop(stopping, &mut cx, now) else {
            panic!("the model stops at once");
        };
        let EngineData::Stopped(data) = $engine.data() else {
            panic!("the data is stopped");
        };
        data.rest(&stopped, port, &mut $around.seen);
        let core::task::Poll::Ready(units) = port.poll_units_home(&mut cx) else {
            panic!("nothing of the port's is out");
        };
        port.retire(stopped, units)
    }};
}

/// What stands as the installation goes.
#[derive(Clone, Copy, Debug)]
enum Stands {
    /// The key was written, and nobody asked for its room.
    KeyWritten,
    /// The key waits for a chain on the air.
    KeyWaits,
    /// A frame that brought two keys was delivered and they were written, and a link's word was
    /// taken: nobody asked for the ends.
    Ended,
    /// The frame is on the air with the keys that would follow it.
    FrameGoes,
    /// The frame came to its end, and nothing that follows it was done.
    NotFollowed,
}

#[test]
fn a_stations_engine_gives_every_room_back() {
    for (stands, count) in [
        (Stands::KeyWritten, 1),
        (Stands::KeyWaits, 1),
        (Stands::Ended, 3),
        (Stands::FrameGoes, 2),
        (Stands::NotFollowed, 2),
    ] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around, right) = station_with_radio(run, &mut slot, 4, 2, HOUR);
            let mut rooms = Rooms::default();
            around.port.set_air(VOICE, Air::Hold);
            match stands {
                Stands::KeyWritten | Stands::KeyWaits => {
                    if let Stands::KeyWaits = stands {
                        around.net.offer(1, UP0, DESTINATION);
                        let _ = engine.offered(&mut around.turn());
                    }
                    let key = new_key(1);
                    rooms.gave(&*key);
                    linked(&mut *engine, |peer| {
                        let KeyPlace::Empty(empty) = peer.key() else {
                            panic!("there is no key");
                        };
                        let _ = empty.install(key, &mut around.turn());
                    });
                    let _ = engine.round(&mut around.turn());
                    let waits = matches!(stands, Stands::KeyWaits);
                    assert_eq!(key_waits(&mut *engine), waits);
                }
                Stands::Ended | Stands::FrameGoes | Stands::NotFollowed => {
                    let keys = commanded::keys(2);
                    rooms.gave(&**keys.pairwise.as_ref().unwrap());
                    rooms.gave(&**keys.group.as_ref().unwrap());
                    let order = order(FrameClass::Management, FrameProtection::Unprotected);
                    given(engine, &mut around, order, |frame| {
                        frame.then(Then::Keys(keys))
                    });
                    if !matches!(stands, Stands::FrameGoes) {
                        around.port.set_air(VOICE, Air::Ack);
                        let _ = engine.transmitted(&mut around.turn());
                    }
                    if let Stands::Ended = stands {
                        let _ = engine.follows(&mut around.turn());
                        let _ = engine.round(&mut around.turn());
                        assert!(transmit_key(engine), "the key is written");
                        let facts = LinkFacts::Follows(BssData::<ModelCaps>::unknown());
                        let facts = Occupied::fill(leaked(), facts);
                        rooms.gave(&*facts);
                        let word = StationCommand::Link(commanded::tickets().link, facts);
                        let _ = engine.command(word, &mut around.turn());
                    }
                }
            }
            let retired = retired!(engine, around, right);
            let (mut ends, mut others) = (Vec::new(), Vec::new());
            let _home = engine.ends(retired, |end| ends.push(end), |room| others.push(room));
            for end in ends {
                rooms.station(end);
            }
            for room in others {
                rooms.came(room);
            }
            rooms.are_home(count, stands);
        });
    }
}

/// Every command of a station that was taken has its end there, once, with what it came to, and the
/// stop's is the last.
#[test]
fn the_ends_that_nobody_asked_for_come_with_the_engines() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, right) = station_with_radio(run, &mut slot, 4, 2, HOUR);
        around.port.set_air(VOICE, Air::Hold);
        let order = order(FrameClass::Management, FrameProtection::Unprotected);
        given(engine, &mut around, order, |frame| frame);
        let tickets = commanded::tickets();
        for command in [
            StationCommand::Release(tickets.release, LetGo::Now),
            StationCommand::Agreement(tickets.agreement, UP0, Agreed::Nothing),
            StationCommand::Watch(tickets.watch, Priorities::EMPTY.with(UP0)),
            StationCommand::Unlink(tickets.unlink),
            StationCommand::Stop(tickets.stop),
        ] {
            let _ = engine.command(command, &mut around.turn());
        }
        let retired = retired!(engine, around, right);
        let mut came = Vec::new();
        let _home = engine.ends(
            retired,
            |end| {
                came.push(match end {
                    StationEnd::Frame(_, FrameEnd::NotAcknowledged, (), _) => "frame",
                    StationEnd::Released(_, Done::Done) => "released",
                    StationEnd::Agreed(_) => "agreed",
                    StationEnd::Watched(_, Watched::Over) => "over",
                    StationEnd::Unlinked(_) => "unlinked",
                    StationEnd::Stopped(_) => "stopped",
                    _ => "another",
                });
            },
            |_| panic!("no room was given"),
        );
        assert_eq!(
            came,
            ["frame", "released", "agreed", "over", "unlinked", "stopped"]
        );
    });
}

/// The rooms that a BSS brings: its facts, its group's key and the next one, a client's link and a frame's keys;
/// whether its stop was asked for or not.
#[test]
fn an_access_points_engine_gives_every_room_back() {
    for stops in [false, true] {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = Ground::<RoomOf<Two<'_, '_>>>::new();
            let (engine, mut around, right) = access_point_with_radio(run, &mut slot, 8);
            let mut rooms = Rooms::default();
            serves(engine, &mut around, &mut rooms);
            if stops {
                let stop = BssCommand::Stop(clients::tickets().stop);
                let _ = engine.bss(stop, &mut around.turn());
            }
            let retired = retired!(engine, around, right);
            let (mut ends, mut others) = (Vec::new(), Vec::new());
            let _home = engine.ends(retired, |end| ends.push(end), |room| others.push(room));
            for end in ends {
                rooms.access_point(end);
            }
            for room in others {
                rooms.room(room);
            }
            rooms.are_home(6, stops);
        });
    }
}

/// Give the engine of an access point a BSS, a client's link and a frame that brings keys, and ask
/// for no end.
fn serves<'id, E>(engine: &mut E, around: &mut super::sleep::Beside<'id>, rooms: &mut Rooms)
where
    E: AccessPointCommanded<
            'id,
            ModelPort<'id, AccessPointModel<2>, MODEL_PLACES, Frame, TxList<3>>,
            (),
            3,
            2,
            MSDU,
            MODEL_TX_BYTES,
            MODEL_TX_BUFFERS,
        >,
{
    let (facts, keys) = (clients::facts(), clients::keys());
    rooms.gave(&*facts);
    if let BssKeys::Ccmp128 { key, .. } = &keys {
        rooms.gave(&**key);
    }
    let start = BssCommand::Start(clients::tickets().start, facts, keys);
    let _ = engine.bss(start, &mut around.turn());
    let next = clients::group_key(2);
    if let BssCommand::GroupKey(_, _, key) = &next {
        rooms.gave(&**key);
    }
    let _ = engine.bss(next, &mut around.turn());
    let link = clients::protected(CLIENT_A);
    rooms.gave(&*link);
    let link = ClientCommand {
        client: clients::A,
        ticket: (),
        word: ClientWord::Link(link),
    };
    let _ = engine.client(link, &mut around.turn());
    let keys = commanded::keys(2);
    rooms.gave(&**keys.pairwise.as_ref().unwrap());
    rooms.gave(&**keys.group.as_ref().unwrap());
    let order = clients::order(FrameClass::Management, clients::OPEN);
    let frame = clients::frame(around, order, 1).then(Then::Keys(keys));
    let ticket = clients::tickets().frames.into_iter().next().unwrap();
    let to = FrameTo::Client(clients::B);
    let _ = engine.bss(BssCommand::Frame(ticket, to, frame), &mut around.turn());
}

/// An engine of both interfaces gives the ends of each, by whose they are.
#[test]
fn an_engine_of_both_gives_back_what_each_was_given() {
    running::<Layout, _>(|run| {
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, mut around, right) = both(run, &mut slot);
        let mut rooms = Rooms::default();
        let facts = clients::facts();
        rooms.gave(&*facts);
        let start = BssCommand::Start(clients::tickets().start, facts, BssKeys::Open);
        let _ = engine.bss(start, &mut around.turn());
        let facts = LinkFacts::Follows(BssData::<ModelCaps>::unknown());
        let facts = Occupied::fill(leaked(), facts);
        rooms.gave(&*facts);
        let word = StationCommand::Link(commanded::tickets().link, facts);
        let _ = engine.command(word, &mut around.turn());
        let retired = retired!(engine, around, right);
        let (mut ends, mut others) = (Vec::new(), Vec::new());
        let _home = engine.ends(retired, |end| ends.push(end), |room| others.push(room));
        for end in ends {
            match end {
                EitherEnd::Station(end) => rooms.station(end),
                EitherEnd::AccessPoint(end) => rooms.access_point(end),
            }
        }
        for room in others {
            rooms.room(room);
        }
        rooms.are_home(2, "both");
    });
}
