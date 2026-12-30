//! The port's start and stop through its public API, its own task serving a ring of the tests.

use std::boxed::Box;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use core::future::Future;
use core::task::{Context, Poll};

use crate::walk::{Down, Ends, Served, Spares, Stop};
use oer_ip_espressif_wifi_mac_receive_order::{Anomaly, FrameBytes};
use oer_portable_memory_hand_over::{AffineSpscQueue, Lending};
use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};

use crate::{
    PortEnds, Receive, RingOutcome, ServedRing, Service,
    server::{Ended as ServerEnded, TaskServer},
};

/// What the ring was asked, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Served,
    Edge,
}

type Log = Rc<RefCell<Vec<Event>>>;

const L: usize = 64;
const N: usize = 4;

/// Spares that rest in the order in which they were given.
#[derive(Default)]
struct Pool(RefCell<VecDeque<u32>>);

impl Spares for Pool {
    type Buffer = u32;

    fn put(&self, buffer: u32) {
        self.0.borrow_mut().push_back(buffer);
    }

    fn pick(&self) -> Option<u32> {
        self.0.borrow_mut().pop_front()
    }
}

/// A ring that rebinds a unit for each spare it is given, up to `pending`
/// units completed, or ends a service with an anomaly when told.
struct Units {
    pending: Rc<RefCell<u32>>,
    anomaly: Rc<RefCell<bool>>,
    /// The long places that it lacks: a service with one left stops for it.
    lacks: Rc<RefCell<u32>>,
    log: Log,
}

struct Enabled;
struct Edge;

impl ServedRing for Units {
    type Enabled = Enabled;
    type Edge = Edge;
    type Spares = Pool;
    type Control = u32;
    const DESCRIPTORS: usize = 2;

    fn stop(&mut self, Enabled: Enabled) -> Edge {
        self.log.borrow_mut().push(Event::Edge);
        Edge
    }

    fn serve<const PL: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, Pool, PL, LONGEST, DOWN, PLACES>,
    ) -> Service<u32> {
        self.log.borrow_mut().push(Event::Served);
        if *self.anomaly.borrow() {
            return Service {
                served: Served {
                    rebound: 0,
                    joined: 0,
                    longer: 0,
                    stop: Stop::Walked,
                },
                end: Err(Anomaly::Length { word: 0xbad }),
            };
        }
        let mut rebound = 0;
        let stop = loop {
            if *self.lacks.borrow() != 0 {
                break Stop::NoPlace;
            }
            if *self.pending.borrow() == 0 {
                break Stop::Walked;
            }
            let Ok(permit) = ends.down.try_reserve() else {
                break Stop::DownFull;
            };
            let Some(spare) = ends.spares.pick() else {
                break Stop::NoSpare;
            };
            *self.pending.borrow_mut() -= 1;
            rebound += 1;
            permit.send(Down::Rebound {
                buffer: spare,
                len: FrameBytes::new(100),
            });
        };
        Service {
            served: Served {
                rebound,
                joined: 0,
                longer: 0,
                stop,
            },
            end: Ok(()),
        }
    }
}

type Port = Receive<TaskServer<Units, L>, L, N, 1>;
type Rested = Ends<'static, 'static, Pool, L, L, N, 1>;

/// The levers of the ring that the port serves.
#[derive(Default)]
struct Levers {
    pending: Rc<RefCell<u32>>,
    anomaly: Rc<RefCell<bool>>,
    lacks: Rc<RefCell<u32>>,
    log: Log,
}

impl Levers {
    fn ring(&self) -> Units {
        Units {
            pending: self.pending.clone(),
            anomaly: self.anomaly.clone(),
            lacks: self.lacks.clone(),
            log: self.log.clone(),
        }
    }
}

/// The port at rest, its four spares at rest.
fn port() -> (Port, Rested) {
    let (down_tx, down) =
        Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, N>::new())).split();
    let places = Box::leak(Box::new(Lending::<&'static mut [u8; L], 1>::new()));
    let (places, long) = places.of([Box::leak(Box::new([0; L]))]);
    let spares: &'static Pool = Box::leak(Box::default());
    spares.0.borrow_mut().extend(100..104);
    (
        Receive::new(TaskServer::new(), PortEnds { down, spares, long }),
        Ends {
            down: down_tx,
            spares,
            places,
        },
    )
}

/// The one poll of `future` that ends it: the port's task waits for nobody.
fn finish<F: Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(core::task::Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("it waits for nobody"),
    }
}

/// The reader's part: every unit down taken, its buffer sent back up.
fn give_back(port: &Port) -> u32 {
    let mut taken = 0;
    while let Ok(down) = port.ends.down.try_receive() {
        let Down::Rebound { buffer, .. } = down else {
            panic!("the ring of the tests joins nothing");
        };
        port.ends.spares.0.borrow_mut().push_back(buffer);
        taken += 1;
    }
    taken
}

/// The port serves as it takes units down: a service left for want of a spare asks for a round, and a
/// second run is as the first.
#[test]
fn the_ports_task_serves_its_ring_between_a_start_and_a_stop() {
    let levers = Levers::default();
    let (mut port, mut at) = port();
    let mut ring = levers.ring();
    for _ in 0..2 {
        levers.log.borrow_mut().clear();
        *levers.pending.borrow_mut() = 6;
        let mut running = port.start(at, ring, Enabled, &());
        port.serve(&mut running);
        assert_eq!(give_back(&port), 4, "a unit for each spare");
        assert_eq!(port.went_up(&mut running, &()), Rest::Round, "two are left");
        port.serve(&mut running);
        assert_eq!(give_back(&port), 2);
        assert_eq!(port.went_up(&mut running, &()), Rest::Signal, "none is");
        assert_eq!(port.needs_stop(&mut running), Signal::Quiet);
        let stopped = finish(port.stopped(running, &()));
        assert_eq!(
            *levers.log.borrow(),
            [Event::Served, Event::Served, Event::Edge],
            "the start serves nothing, and the stop only the edge"
        );
        let ServerEnded {
            at: rests,
            ring: rang,
            record,
            outcome,
            ..
        } = stopped;
        assert_eq!((record.entries, record.rebound), (2, 6));
        assert_eq!(outcome, RingOutcome::Stopped);
        (at, ring) = (rests, rang);
    }
}

/// The port hears that the ring stands for a long place, as long as it does: not before, until a service
/// behind a place that went up, and again where that one was not enough.
#[test]
fn a_ring_that_stands_for_a_long_place_says_so_and_no_longer() {
    let levers = Levers::default();
    let (mut port, at) = port();
    let mut running = port.start(at, levers.ring(), Enabled, &());
    assert_eq!(port.wants_place(&mut running), Signal::Quiet);
    for (lacks, stands) in [(2, Signal::Raised), (1, Signal::Raised), (0, Signal::Quiet)] {
        *levers.lacks.borrow_mut() = lacks;
        port.serve(&mut running);
        for _ in 0..2 {
            assert_eq!(port.wants_place(&mut running), stands, "{lacks}");
        }
        assert_eq!(port.needs_stop(&mut running), Signal::Quiet);
        let rest = match stands {
            Signal::Raised => Rest::Round,
            Signal::Quiet => Rest::Signal,
        };
        assert_eq!(port.went_up(&mut running, &()), rest, "{lacks}");
    }
}

#[test]
fn a_stop_brings_home_what_nobody_read() {
    let levers = Levers::default();
    let (mut port, at) = port();
    *levers.pending.borrow_mut() = 2;
    let mut running = port.start(at, levers.ring(), Enabled, &());
    port.serve(&mut running);
    assert_eq!(port.ends.spares.0.borrow().len(), 2, "two are down");
    let _stopped = finish(port.stopped(running, &()));
    assert_eq!(port.ends.spares.0.borrow().len(), 4, "all four rest");
    assert_eq!(give_back(&port), 0, "nothing is left to read");
}

/// After an anomaly the port's task serves nothing, asks for no round, and says until its stop that
/// it needs one. The stop tells the anomaly, and the next run knows nothing of it.
#[test]
fn nothing_is_served_after_an_anomaly_until_the_next_start() {
    let levers = Levers::default();
    let (mut port, at) = port();
    let mut running = port.start(at, levers.ring(), Enabled, &());
    *levers.anomaly.borrow_mut() = true;
    port.serve(&mut running);
    *levers.anomaly.borrow_mut() = false;
    *levers.pending.borrow_mut() = 1;
    for _ in 0..2 {
        port.serve(&mut running);
        assert_eq!(give_back(&port), 0);
        assert_eq!(port.needs_stop(&mut running), Signal::Raised);
        assert_eq!(port.went_up(&mut running, &()), Rest::Signal);
    }
    let stopped = finish(port.stopped(running, &()));
    assert_eq!(
        stopped.outcome,
        RingOutcome::AfterAnomaly(Anomaly::Length { word: 0xbad })
    );
    assert_eq!(stopped.record.entries, 1);
    let ServerEnded { at, ring, .. } = stopped;
    let mut running = port.start(at, ring, Enabled, &());
    assert_eq!(port.needs_stop(&mut running), Signal::Quiet);
    port.serve(&mut running);
    assert_eq!(give_back(&port), 1);
}
