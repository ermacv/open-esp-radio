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
use oer_protocols_ieee80211_core_datapath::network::Sends as _;
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_network_contracts_ethernet::{
    FramePort as _, FrameSource as _, LinkState, PortWakes as _, Priority, Way,
};

use crate::{Interface, Lanes, Marks};

const PREEMPTIONS: usize = 3;

type Between = Lanes<ModelRoom, ModelLent, 1, 1500, 1, 1, 3, AtomicWaker, AtomicWaker>;
type Radio =
    crate::Radio<'static, ModelRoom, ModelLent, 1, 1500, 1, 1, 3, AtomicWaker, AtomicWaker, 0>;
type Port = crate::Port<'static, ModelRoom, ModelLent, 1, 1500, 1, 1, 3, AtomicWaker, AtomicWaker>;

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
    radio.raised().each().collect::<Vec<_>>().len()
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
