//! The marks and the changes of links between two harts: every schedule of at most
//! [`PREEMPTIONS`], each load free to answer any value that the orders let it.

use core::{
    future::poll_fn,
    mem::MaybeUninit,
    pin::pin,
    task::{Context, Waker},
};
use std::{boxed::Box, vec::Vec};

use loom::thread;
use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::{OnItsOwnHart, Receives as _, Sends as _};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_network_contracts_ethernet::{
    CopyPlace, FramePort as _, FrameSource as _, LinkState, PortWakes as _, Priority, Way,
};

use crate::RadioEnd as _;
use crate::{Interface, Lanes, Marks};

const PREEMPTIONS: usize = 3;

/// A place of the network's to copy into.
#[derive(Debug)]
struct Place([u8; 4]);

impl CopyPlace for Place {
    const OCTETS: usize = 4;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

type Between =
    Lanes<ModelRoom, ModelLent, Place, 1, 1500, 1, 1, 1, 5, AtomicWaker, AtomicWaker, OnItsOwnHart>;
type Radio = crate::Radio<
    'static,
    ModelRoom,
    ModelLent,
    Place,
    1,
    1500,
    1,
    1,
    1,
    5,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;
type Port = crate::Port<
    'static,
    ModelRoom,
    ModelLent,
    Place,
    1,
    1500,
    1,
    1,
    1,
    5,
    AtomicWaker,
    AtomicWaker,
    OnItsOwnHart,
>;

fn placed<T>(place: T) -> &'static mut T {
    Box::leak(Box::new(place))
}

/// `future` to its end. A lost wake leaves its thread asleep, which the checker reports.
fn run<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    loom::future::block_on(poll_fn(|cx| {
        let polled = future.as_mut().poll(cx);
        if polled.is_pending() {
            // A registration in the middle of the other's wake wakes its own task: this
            // thread lets that one go on, as a hart does by itself.
            thread::yield_now();
        }
        polled
    }))
}

/// The two ends of a station's lanes. The first link is known to the network, and what waited for
/// it is taken: each word is made by this thread, as the checker's are.
fn ends() -> (&'static mut Radio, &'static mut Port) {
    let lanes: &'static mut Between = placed(Lanes::new(
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
        AtomicWaker::new(),
    ));
    let places = (placed(MaybeUninit::uninit()), placed(MaybeUninit::uninit()));
    let (radio, port) = lanes.split(placed(Marks::new()), places, Interface::Station);
    rest(radio, port);
    radio.linked(peer(), STATION, Duration::ZERO);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(port.register(&mut cx).is_ready());
    waits(port);
    assert_eq!(taken(radio), 1);
    (radio, port)
}

/// No waker of the checker's stays in a place: it counts them, and the place is leaked.
fn rest(radio: &mut Radio, port: &mut Port) {
    let mut cx = Context::from_waker(Waker::noop());
    let _ = radio.poll_sends(&mut cx);
    let _ = port.register(&mut cx);
}

const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 5]);

fn peer() -> Peer<1> {
    Peer::new(0).unwrap()
}

/// Something waits, and has a way.
fn waits(port: &mut Port) {
    let way = port.raise(STATION, Priority::BEST_EFFORT);
    assert!(matches!(way, Way::Raised(_)));
}

/// How many queues the engine takes at an intake.
fn taken(radio: &mut Radio) -> usize {
    let mut raised = QueueSet::EMPTY;
    radio.raised(&mut raised);
    raised.each().count()
}

/// The network on its hart reads that the link ended and that another began, and says that
/// something waits for that one. The radio takes it, whenever it looks: nothing says it twice.
#[test]
fn what_waits_for_a_new_link_is_never_lost() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(|| {
        let (radio, port) = ends();
        let before = port.link().epoch;
        radio.left(peer());
        radio.linked(peer(), STATION, Duration::ZERO);
        let network = thread::spawn(move || {
            loop {
                run(poll_fn(|cx| port.register(cx)));
                let link = port.link();
                if link.state == LinkState::Up && link.epoch != before {
                    break;
                }
            }
            waits(port);
            port
        });
        run(poll_fn(|cx| radio.poll_sends(cx)));
        assert_eq!(taken(radio), 1);
        let port = network.join().unwrap();
        rest(radio, port);
    });
}

/// The network says that something waits of a priority that did not: a radio that sleeps hears it.
#[test]
fn what_waits_wakes_the_radio() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(|| {
        let (radio, port) = ends();
        let network = thread::spawn(move || {
            assert!(matches!(port.raise(STATION, voice()), Way::Raised(_)));
            port
        });
        run(poll_fn(|cx| radio.poll_sends(cx)));
        assert_eq!(taken(radio), 1);
        let port = network.join().unwrap();
        rest(radio, port);
    });
}

fn voice() -> Priority {
    crate::qos::priority(oer_protocols_ieee80211_wire::qos::WmmUserPriority::UP6)
}

/// The network gives a place and stops, while the radio looks: the place comes home, and neither
/// sleeps on.
#[test]
fn a_place_that_is_given_comes_home() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(|| {
        let (radio, port) = ends();
        // Each word once by this thread.
        port.take_places(|| Some(Place([0; 4])));
        radio.round_begins();
        let network = thread::spawn(move || {
            let mut home = 0;
            run(poll_fn(|cx| port.poll_home(cx, |_| home += 1)));
            assert_eq!(home, 1);
            port
        });
        run(poll_fn(|cx| radio.poll_end_copies(cx)));
        let port = network.join().unwrap();
        rest(radio, port);
    });
}

/// The network gives a place while the radio, which lacked one, goes to sleep: it hears of it.
#[test]
fn a_place_wakes_a_radio_that_lacked_one() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(|| {
        let (radio, port) = ends();
        let _ = radio.places(peer(), core::num::NonZeroU16::MIN);
        // Each word once by this thread.
        port.take_places(|| None);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(radio.poll_receives(&mut cx).is_pending());
        let network = thread::spawn(move || {
            port.take_places(|| Some(Place([0; 4])));
            port
        });
        run(poll_fn(|cx| radio.poll_receives(cx)));
        let port = network.join().unwrap();
        // The place goes home, and the waker of the wait leaves its own: the radio lacks one again.
        radio.round_begins();
        assert!(radio.poll_end_copies(&mut cx).is_pending());
        let _ = port.register(&mut cx);
        assert!(radio.poll_end_copies(&mut cx).is_ready());
        let _ = radio.places(peer(), core::num::NonZeroU16::MIN);
        assert!(radio.poll_receives(&mut cx).is_pending());
        rest(radio, port);
    });
}
