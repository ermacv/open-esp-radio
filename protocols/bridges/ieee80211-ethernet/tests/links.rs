//! The links as the network's port knows them, and what waits for them, through both ends of the
//! lanes. The engine's part of a link is played by its two calls; its buffers are not here.

use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::Wake;

use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};
use oer_portable_time_values::Duration;
use oer_protocols_bridges_ieee80211_ethernet as bridge;
use oer_protocols_bridges_ieee80211_ethernet::{Interface, Lanes, Marks, RadioEnd as _};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::{
    First, Gives, GivesPlaces, OnItsOwnHart, Receives as _, Sends as _,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_network_contracts_ethernet::{
    CopyPlace, FramePort, FrameSource as _, LinkState, PortWakes as _, Priority, Reaches, Way,
};
use oer_protocols_network_wire::ip::Dscp;

const PEERS: usize = 3;
const BUFFERS: usize = 2;
const UNITS: usize = 2;
const COPIES: usize = 2;
const LANE: usize = PEERS + BUFFERS + UNITS + COPIES + 1;

/// A place of the network's to copy into.
#[derive(Debug)]
struct Place([u8; 1500]);

impl CopyPlace for Place {
    const OCTETS: usize = 1500;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

type Between = Lanes<
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    1500,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Radio = bridge::Radio<
    'static,
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    1500,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Port = bridge::Port<
    'static,
    ModelRoom,
    ModelLent,
    Place,
    PEERS,
    1500,
    BUFFERS,
    UNITS,
    COPIES,
    LANE,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;

fn ends(interface: Interface) -> (&'static mut Radio, &'static mut Port) {
    let lanes: &'static mut Between = Box::leak(Box::new(Lanes::new(
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
    )));
    lanes.split(
        Box::leak(Box::new(Marks::new())),
        (Box::leak(Box::new_uninit()), Box::leak(Box::new_uninit())),
        interface,
    )
}

/// The next pair of ends begins as the first did: a link that the last one knew is none of its own.
#[test]
fn the_next_ends_know_no_link_of_the_last() {
    let waker = AtomicWaker::new;
    let mut lanes: Box<Between> = Box::new(Lanes::new(
        waker(),
        waker(),
        waker(),
        waker(),
        waker(),
        waker(),
    ));
    for _ in 0..2 {
        let mut places = (MaybeUninit::uninit(), MaybeUninit::uninit());
        let (radio, port) = lanes.split(
            Box::leak(Box::new(Marks::new())),
            (&mut places.0, &mut places.1),
            Interface::AccessPoint,
        );
        assert_eq!(port.link().state, LinkState::Down);
        assert_eq!(port.raise(station(5), voice()), Way::Nowhere);
        radio.linked(peer(2), Eui48::BROADCAST, Duration::ZERO);
        radio.linked(peer(1), station(5), Duration::ZERO);
        let _links = port.register(&mut Context::from_waker(Waker::noop()));
        assert_eq!(port.link().state, LinkState::Up);
        assert!(matches!(port.raise(station(5), voice()), Way::Raised(_)));
    }
}

fn station(last: u8) -> Eui48 {
    Eui48::new([2, 0, 0, 0, 0, last])
}

fn peer(number: u8) -> Peer<PEERS> {
    Peer::new(number).unwrap()
}

/// How often its task was woken.
#[derive(Default)]
struct Wakes(AtomicU32);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// The next turn of the network's: whether it had something.
fn look(port: &mut Port) -> Poll<()> {
    port.register(&mut Context::from_waker(Waker::noop()))
}

/// What the engine takes at an intake: each peer and priority.
fn raised(radio: &mut Radio) -> Vec<(u8, u8)> {
    let mut raised = QueueSet::EMPTY;
    radio.raised(&mut raised);
    raised
        .each()
        .map(|queue| (queue.peer().to_u8(), queue.tid().value()))
        .collect()
}

fn voice() -> Priority {
    <Port as FramePort>::priority(Dscp::new(46).unwrap())
}

/// Whom the way of a frame to `to` reaches; none if it waits, or there is none.
fn way(port: &mut Port, to: Eui48) -> Option<Reaches> {
    match port.raise(to, voice()) {
        Way::Raised(asked) => {
            assert!(asked.priorities.has(voice()));
            assert!(!asked.priorities.has(Priority::BEST_EFFORT));
            Some(asked.reaches)
        }
        Way::Later | Way::Nowhere => None,
    }
}

/// An access point's frame goes to the client it is for, and one to a group to the group. A
/// station without a link has no way, and a group's frame waits for the group.
#[test]
fn an_access_points_network_has_a_way_for_each_link() {
    let (radio, port) = ends(Interface::AccessPoint);
    assert_eq!(port.link().state, LinkState::Down);
    assert_eq!(port.raise(station(5), voice()), Way::Nowhere);
    assert_eq!(port.raise(Eui48::BROADCAST, voice()), Way::Later);

    radio.linked(peer(2), Eui48::BROADCAST, Duration::ZERO);
    radio.linked(peer(1), station(5), Duration::ZERO);
    assert!(look(port).is_ready());
    assert!(look(port).is_pending(), "the change was seen");
    let up = port.link();
    assert_eq!(up.state, LinkState::Up);
    assert_eq!(way(port, station(5)), Some(Reaches::Station(station(5))));
    assert_eq!(way(port, Eui48::BROADCAST), Some(Reaches::Groups));
    assert_eq!(raised(radio), [(1, 6), (2, 6)]);
    assert_eq!(port.raise(station(6), voice()), Way::Nowhere);

    // A client that comes or goes changes nothing of the interface's own link, and is told apart from it: what was
    // raised for the client is raised again by that word alone.
    radio.linked(peer(0), station(6), Duration::ZERO);
    radio.left(peer(1));
    assert!(look(port).is_ready());
    let now = port.link();
    assert_eq!((now.state, now.epoch), (up.state, up.epoch));
    assert_ne!(now.changes, up.changes);
    assert_eq!(port.raise(station(5), voice()), Way::Nowhere);
    assert!(way(port, station(6)).is_some());
    radio.left(peer(2));
    assert!(look(port).is_ready());
    assert_eq!(port.link().state, LinkState::Down);
}

/// Everything of a station's goes to its access point; without one it waits, and each
/// association is another link.
#[test]
fn a_stations_network_waits_for_its_access_point() {
    let (radio, port) = ends(Interface::Station);
    assert_eq!(port.raise(station(9), voice()), Way::Later);
    assert_eq!(raised(radio), []);
    radio.linked(peer(0), station(5), Duration::ZERO);
    assert!(look(port).is_ready());
    let first = port.link();
    for to in [station(9), Eui48::BROADCAST] {
        assert_eq!(way(port, to), Some(Reaches::Everyone));
    }
    assert_eq!(raised(radio), [(0, 6)]);
    radio.left(peer(0));
    radio.linked(peer(0), station(5), Duration::ZERO);
    assert!(look(port).is_ready());
    assert_ne!(port.link().epoch, first.epoch);
}

/// What waits is said to the radio once, however often the network's turns say it.
#[test]
fn what_waits_wakes_the_radio_once() {
    let (radio, port) = ends(Interface::Station);
    radio.linked(peer(0), station(5), Duration::ZERO);
    let wakes = Arc::new(Wakes::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(look(port).is_ready());
    assert!(radio.poll_sends(&mut cx).is_pending());
    for _ in 0..3 {
        assert!(way(port, station(5)).is_some());
    }
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        assert!(radio.poll_sends(&mut cx).is_ready(), "it stands");
    }
    assert_eq!(raised(radio), [(0, 6)]);
    assert!(radio.poll_sends(&mut cx).is_pending());
}

/// A peer's links change while the network does not look: the lane has one change of it, then the
/// newest, and what waited for a link before is not said to be for the last.
#[test]
fn a_network_that_looks_late_learns_the_newest_link() {
    let (radio, port) = ends(Interface::AccessPoint);
    radio.linked(peer(0), station(5), Duration::ZERO);
    assert!(look(port).is_ready());
    assert_eq!(raised(radio), []);
    assert!(way(port, station(5)).is_some());
    for last in 6..100 {
        radio.left(peer(0));
        radio.linked(peer(0), station(last), Duration::ZERO);
    }
    assert_eq!(raised(radio), [], "it waited for the first");
    assert!(look(port).is_ready());
    assert_eq!(way(port, station(5)), None);
    // The radio hears that the change was read, and sends the newest.
    let wakes = Arc::new(Wakes::default());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(
        port.register(&mut Context::from_waker(&Waker::from(wakes.clone())))
            .is_pending()
    );
    assert!(radio.poll_sends(&mut cx).is_pending());
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert!(look(port).is_ready());
    assert!(way(port, station(99)).is_some());
    assert_eq!(raised(radio), [(0, 6)]);
}

/// The room for units is the same whatever else is in the lane.
#[test]
fn changes_of_links_take_no_room_of_the_units() {
    let (radio, port) = ends(Interface::AccessPoint);
    let one = NonZeroU16::MIN;
    let has_a_cell = |radio: &mut Radio| {
        matches!(radio.give(peer(0), First::Places, one), Gives::Cell(_))
            && matches!(radio.places(peer(0), one), GivesPlaces::NoneYet)
    };
    assert!(has_a_cell(radio));
    for number in 0..PEERS as u8 {
        radio.linked(peer(number), station(5 + number), Duration::ZERO);
        assert!(has_a_cell(radio));
    }
    assert!(look(port).is_ready());
    assert!(has_a_cell(radio));
    assert_eq!(raised(radio), []);
    assert!(has_a_cell(radio));
}

/// How long a client may sleep comes with its link, and goes with it.
#[test]
fn a_client_sleeps_as_long_as_its_link_says() {
    let (radio, port) = ends(Interface::AccessPoint);
    let nap = Duration::from_millis(1_024);
    radio.linked(peer(2), Eui48::BROADCAST, Duration::ZERO);
    radio.linked(peer(1), station(5), nap);
    radio.linked(peer(0), station(6), Duration::ZERO);
    assert!(look(port).is_ready());
    assert_eq!(port.sleeps(station(5)), nap);
    for other in [station(6), station(7), Eui48::BROADCAST] {
        assert_eq!(port.sleeps(other), Duration::ZERO);
    }
    // The radio hears that the links were read.
    assert_eq!(raised(radio), []);
    radio.left(peer(1));
    assert!(look(port).is_ready());
    assert_eq!(port.sleeps(station(5)), Duration::ZERO);
}

/// How often an end was told, whoever waits there: a level's line is pended so.
#[derive(Default)]
struct Told(AtomicU32);

impl QueueNotify for Told {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// The network gives a place back with each frame that it read: the radio is told once of those that are given
/// together, if it lacked one, and of no other.
#[test]
fn a_place_tells_only_a_radio_that_lacked_one() {
    // Those of the first time, and of a second.
    for [first, second] in [[COPIES, 0], [1, COPIES - 1]] {
        let told: &'static [Told; 4] = Box::leak(Box::default());
        let [answers, room, places, marked] = told;
        let lanes = Box::leak(Box::new(Lanes::<
            ModelRoom,
            ModelLent,
            Place,
            PEERS,
            1500,
            BUFFERS,
            UNITS,
            COPIES,
            LANE,
            &Told,
            _,
            OnItsOwnHart,
        >::new(
            AtomicWaker::new(),
            AtomicWaker::new(),
            answers,
            room,
            places,
            marked,
        )));
        let (radio, port) = lanes.split(
            Box::leak(Box::new(Marks::new())),
            (Box::leak(Box::new_uninit()), Box::leak(Box::new_uninit())),
            Interface::Station,
        );
        let mut cx = Context::from_waker(Waker::noop());
        // So many places and then none, though the port has cells for more.
        let mut give = |count: usize| {
            let told = || places.0.load(Ordering::Relaxed);
            let (mut given, before) = (0..count, told());
            port.take_places(|| {
                assert_eq!(
                    told(),
                    before,
                    "a level above would come between two of them"
                );
                given.next().map(|_| Place([0; 1500]))
            });
            told()
        };
        let _ = radio.places(peer(0), NonZeroU16::MIN);
        assert!(radio.poll_receives(&mut cx).is_pending());
        assert_eq!(give(0), 0, "none was there to give");
        assert_eq!(give(first), 1, "it lacked one, and is told of all at once");
        // It takes them, and lacks none.
        radio.round_begins();
        let _ = radio.places(peer(0), NonZeroU16::MIN);
        assert!(radio.poll_receives(&mut cx).is_pending());
        assert_eq!(give(second), 1, "it had one");
    }
}
