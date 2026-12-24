//! The port's start and stop through its public API, over a line of the tests that polls the real keeper at each pend.

use std::boxed::Box;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{AffineSpscQueue, AffineSpscSender, Latch, LatchRaise};
use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{
    Down, Ends, FrameBytes, Place, Served, Spares, Stop,
};
use oer_soc_espressif_family_radio_ieee80211_receive_list::Anomaly;

use crate::{
    BankEnable, Indication, KeeperEnd, KeeperOutcome, KeeperRing, KeeperStart, MacSeen, Masked,
    Orders, PortEnds, Receive, Service,
    server::{AtRest, Ended as ServerEnded, KeeperParts, LevelServer, RingServer, TaskServer},
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::{
    MAC_STATION_INTERRUPT_MASK, MacInterruptMask,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacInterruptSeen, MacInterruptSeenSet,
};

/// What happened, in order, across the line, the ring and the bank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Started,
    Pended,
    Retired,
    Served,
    Edge,
    Published,
    Masked,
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
    log: Log,
}

struct Enabled;
struct Edge;

impl KeeperRing for Units {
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

/// The port's raises, counted.
#[derive(Clone, Default)]
struct Raises(Rc<RefCell<u32>>);

impl oer_soc_espressif_family_contracts_platform::LevelWait for Raises {
    fn next_entry(&self) -> impl Future<Output = ()> {
        next_entry()
    }
}

impl oer_soc_espressif_family_contracts_platform::LevelRun for Raises {
    fn raise(&self) {
        *self.0.borrow_mut() += 1;
    }
}

/// The tests' next entry: pending at its first poll, ready at its next, as
/// a level task's.
fn next_entry() -> impl core::future::Future<Output = ()> {
    let mut entered = false;
    core::future::poll_fn(move |_| {
        if entered {
            core::task::Poll::Ready(())
        } else {
            entered = true;
            core::task::Poll::Pending
        }
    })
}

type Start = KeeperStart<Units, Raises, L, L, N, 1>;
type End = KeeperEnd<Units, Raises, L, L, N, 1>;

struct Asleep;
struct Ended;

/// A line of the tests: its keeper is the real one, polled at its start
/// and at each pend.
struct Line {
    keeper: RefCell<Option<Pin<Box<dyn Future<Output = End>>>>>,
    output: RefCell<Option<End>>,
    log: Log,
}

impl Line {
    fn enter(&self) {
        let mut cx = Context::from_waker(core::task::Waker::noop());
        let mut keeper = self.keeper.borrow_mut();
        if let Some(future) = keeper.as_mut()
            && let Poll::Ready(end) = future.as_mut().poll(&mut cx)
        {
            *keeper = None;
            *self.output.borrow_mut() = Some(end);
        }
    }
}

impl oer_soc_espressif_family_contracts_platform::LevelTaskLine for Line {
    type Hart = ();
    type Resting = Asleep;
    type Ended = Ended;
    type Start = Start;
    type Output = End;

    fn start(&mut self, Asleep: Asleep, start: Start, (): &()) {
        self.log.borrow_mut().push(Event::Started);
        *self.keeper.borrow_mut() = Some(Box::pin(crate::keep(start, |pend| pend)));
        self.enter();
    }

    fn pend(&self, (): &()) {
        self.log.borrow_mut().push(Event::Pended);
        self.enter();
    }

    fn ended(&mut self) -> impl Future<Output = (Ended, End)> {
        core::future::poll_fn(|_| match self.output.borrow_mut().take() {
            Some(end) => Poll::Ready((Ended, end)),
            None => Poll::Pending,
        })
    }

    fn retire(&mut self, Ended: Ended, (): &()) -> Asleep {
        self.log.borrow_mut().push(Event::Retired);
        Asleep
    }
}

/// The bank's enable word of the tests.
struct Enable(Log);

impl BankEnable for Enable {
    type Mask = MacInterruptMask;
    fn publish(&mut self, _mask: MacInterruptMask) {
        self.0.borrow_mut().push(Event::Published);
    }
    fn mask_all(&mut self) {
        self.0.borrow_mut().push(Event::Masked);
    }
}

type Port = Receive<LevelServer<Line>, L, N, 1>;
type Rested = AtRest<Line, Pool, Raises, L, L, N, 1>;

struct Fixture {
    port: Port,
    at: Rested,
    log: Log,
    pending: Rc<RefCell<u32>>,
    anomaly: Rc<RefCell<bool>>,
    raises: Raises,
    /// The MAC handler's ends and their reader.
    latched: LatchRaise<MacInterruptSeenSet>,
    fatal: AffineSpscSender<'static, u32, 1>,
    seen: MacSeen,
}

/// The port and its keeper at rest, its four spares at rest.
fn fixture() -> Fixture {
    let log = Log::default();
    let down = Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, N>::new()));
    let spares: &'static Pool = Box::leak(Box::default());
    let places = Box::leak(Box::new(AffineSpscQueue::<Place<'static, L>, 1>::new()));
    let (order, orders) = Box::leak(Box::new(Latch::<Orders>::new())).split();
    let (indicated, indications) = Box::leak(Box::new(Latch::<Indication>::new())).split();
    let (down_tx, down_rx) = down.split();
    let (places_up, places_rx) = places.split();
    spares.0.borrow_mut().extend(100..104);
    let (latched, seen_take) = Box::leak(Box::new(Latch::<MacInterruptSeenSet>::new())).split();
    let (fatal_raise, fatal_take) = Box::leak(Box::new(AffineSpscQueue::<u32, 1>::new())).split();
    let raises = Raises::default();
    let port = Receive::new(
        LevelServer::new(
            Line {
                keeper: RefCell::new(None),
                output: RefCell::new(None),
                log: log.clone(),
            },
            order,
            indications,
        ),
        PortEnds {
            down: down_rx,
            spares,
            places: places_up,
        },
    );
    let at = AtRest::new(
        Asleep,
        KeeperParts {
            ends: Ends {
                down: down_tx,
                spares,
                places: places_rx,
            },
            orders,
            indication: indicated,
            pend: raises.clone(),
        },
    );
    Fixture {
        port,
        at,
        log,
        pending: Rc::default(),
        anomaly: Rc::default(),
        raises,
        latched,
        fatal: fatal_raise,
        seen: MacSeen {
            seen: seen_take,
            fatal: fatal_take,
        },
    }
}

fn ring(fixture: &Fixture) -> Units {
    Units {
        pending: fixture.pending.clone(),
        anomaly: fixture.anomaly.clone(),
        log: fixture.log.clone(),
    }
}

/// One poll of `future`, as the port's task's entry makes it.
fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(core::task::Waker::noop()))
}

/// The one poll of `future` that ends it, as the entry its pend made.
fn finish<F: Future>(future: F, what: &str) -> F::Output {
    let mut future = core::pin::pin!(future);
    match poll(future.as_mut()) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("{what}"),
    }
}

/// The reader's part: every unit down taken, its buffer sent back up.
fn give_back<V: RingServer<L, N, 1, Ring = Units>>(port: &Receive<V, L, N, 1>) -> u32 {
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

#[test]
fn the_keeper_starts_before_the_bank_s_mask_is_published() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(
        *fixture.log.borrow(),
        [
            Event::Masked,
            Event::Started,
            Event::Served,
            Event::Published
        ],
        "the take masks; the start's entry serves; the mask published last"
    );
    drop(running);
}

/// What the handler latched in an ended run is no event of the next one.
#[test]
fn a_run_begins_with_nothing_latched() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    let units = ring(&fixture);
    fixture.latched.raise(MacInterruptSeen::RxSuccess.set());
    assert!(fixture.fatal.try_send(7).is_ok());
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(fixture.seen.take(), MacInterruptSeenSet::EMPTY);
    assert_eq!(fixture.seen.fatal_word(), None);
    drop(running);
}

#[test]
fn a_start_gives_units_a_stop_ends_in_its_pend_s_entry_and_a_second_start_runs_as_the_first() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    *fixture.pending.borrow_mut() = 3;
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(*fixture.raises.0.borrow(), 1, "the units' raise");
    assert_eq!(give_back(&fixture.port), 3);
    assert_eq!(fixture.port.went_up(&running, &()), Rest::Signal);
    fixture.log.borrow_mut().clear();
    let stopped = finish(
        fixture.port.stop(running, &()),
        "the stop's pend makes the entry that reads the order",
    );
    assert_eq!(
        *fixture.log.borrow(),
        [Event::Masked, Event::Pended, Event::Edge, Event::Retired],
        "masked first; the order read by the pend's entry, which serves nothing; retired"
    );
    assert_eq!(stopped.ended.outcome, KeeperOutcome::Stopped);
    assert_eq!(stopped.ended.record.rebound, 3);
    // The second start over what the stop gave back.
    *fixture.pending.borrow_mut() = 2;
    let crate::Stopped {
        bank,
        ended: ServerEnded { at, ring, .. },
    } = stopped;
    let running = fixture.port.start(
        at,
        ring,
        Enabled,
        (bank, &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(
        give_back(&fixture.port),
        2,
        "the second run gives its units"
    );
    drop(running);
}

#[test]
fn a_stop_brings_home_what_nobody_read() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    *fixture.pending.borrow_mut() = 2;
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(fixture.port.ends.spares.0.borrow().len(), 2, "two are down");
    let _stopped = finish(fixture.port.stop(running, &()), "stopped");
    assert_eq!(
        fixture.port.ends.spares.0.borrow().len(),
        4,
        "all four rest"
    );
    assert_eq!(give_back(&fixture.port), 0, "nothing is left to read");
}

#[test]
fn a_stop_after_an_anomaly_gives_its_outcome_and_takes_the_indication() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    *fixture.anomaly.borrow_mut() = true;
    let units = ring(&fixture);
    let mut running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    for _ in 0..2 {
        assert_eq!(
            fixture.port.needs_stop(&mut running),
            Signal::Raised,
            "it stands until the stop"
        );
    }
    let stopped = finish(
        fixture.port.stop(running, &()),
        "a stop after an anomaly ends in its pend's entry too",
    );
    assert_eq!(
        stopped.ended.outcome,
        KeeperOutcome::AfterAnomaly(Anomaly::Length { word: 0xbad })
    );
    *fixture.anomaly.borrow_mut() = false;
    let crate::Stopped {
        bank,
        ended: ServerEnded { at, ring, .. },
    } = stopped;
    let mut running = fixture.port.start(
        at,
        ring,
        Enabled,
        (bank, &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(
        fixture.port.needs_stop(&mut running),
        Signal::Quiet,
        "the indication's life ended with the stop"
    );
    drop(running);
}

#[test]
fn a_stop_let_go_before_its_poll_masks_the_bank_and_retires_nothing() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    fixture.log.borrow_mut().clear();
    drop(fixture.port.stop(running, &()));
    // The guard in the let-go future masked the bank. Nothing retired: the
    // keeper's proof of rest comes only from a stop that ends, so no second
    // start can be written.
    assert_eq!(*fixture.log.borrow(), [Event::Masked]);
}

#[test]
fn a_blocked_spare_leaves_the_unit_until_the_reader_gives_a_spare_back() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    *fixture.pending.borrow_mut() = 6;
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    assert_eq!(*fixture.pending.borrow(), 2, "four spares, four units");
    assert_eq!(give_back(&fixture.port), 4);
    assert_eq!(fixture.port.went_up(&running, &()), Rest::Signal);
    assert_eq!(
        *fixture.pending.borrow(),
        0,
        "the spares back, the rest served"
    );
    drop(running);
}

/// The port whose own task serves the ring, at rest, its four spares at rest.
fn by_the_task(
    log: &Log,
) -> (
    Receive<TaskServer<Units, L>, L, N, 1>,
    Ends<'static, 'static, Pool, L, L, N, 1>,
) {
    let (down_tx, down) =
        Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, N>::new())).split();
    let (places, places_rx) =
        Box::leak(Box::new(AffineSpscQueue::<Place<'static, L>, 1>::new())).split();
    let spares: &'static Pool = Box::leak(Box::default());
    spares.0.borrow_mut().extend(100..104);
    log.borrow_mut().clear();
    (
        Receive::new(
            TaskServer::new(),
            PortEnds {
                down,
                spares,
                places,
            },
        ),
        Ends {
            down: down_tx,
            spares,
            places: places_rx,
        },
    )
}

/// The port's own task serves as it takes units down: the start and the stop have the order that
/// they have over a level, a service left for want of a spare asks for a round, and a second run
/// is as the first.
#[test]
fn the_ports_task_serves_its_ring_between_a_start_and_a_stop() {
    let fixture = fixture();
    let (mut port, mut at) = by_the_task(&fixture.log);
    let mut seen = fixture.seen;
    let mut enable = Enable(fixture.log.clone());
    let mut ring = Units {
        pending: fixture.pending.clone(),
        anomaly: fixture.anomaly.clone(),
        log: fixture.log.clone(),
    };
    for _ in 0..2 {
        fixture.log.borrow_mut().clear();
        *fixture.pending.borrow_mut() = 6;
        let mut running = port.start(
            at,
            ring,
            Enabled,
            (Masked::take(&mut enable), &mut seen),
            MAC_STATION_INTERRUPT_MASK,
            &(),
        );
        port.serve(&mut running);
        assert_eq!(give_back(&port), 4, "a unit for each spare");
        assert_eq!(port.went_up(&running, &()), Rest::Round, "two are left");
        port.serve(&mut running);
        assert_eq!(give_back(&port), 2);
        assert_eq!(port.went_up(&running, &()), Rest::Signal, "none is");
        assert_eq!(port.needs_stop(&mut running), Signal::Quiet);
        let stopped = finish(port.stop(running, &()), "it waits for nobody");
        assert_eq!(
            *fixture.log.borrow(),
            [
                Event::Masked,
                Event::Published,
                Event::Served,
                Event::Served,
                Event::Masked,
                Event::Edge,
            ],
            "the bank masked at its take, and before the edge"
        );
        let ServerEnded {
            at: rests,
            ring: rang,
            record,
            outcome,
            ..
        } = stopped.ended;
        assert_eq!((record.entries, record.rebound), (2, 6));
        assert_eq!(outcome, KeeperOutcome::Stopped);
        drop(stopped.bank);
        (at, ring) = (rests, rang);
    }
}

/// After an anomaly the port's task serves nothing, asks for no round, and says until its stop that
/// it needs one.
#[test]
fn the_ports_task_serves_nothing_after_an_anomaly() {
    let fixture = fixture();
    let (mut port, at) = by_the_task(&fixture.log);
    let mut seen = fixture.seen;
    let mut enable = Enable(fixture.log.clone());
    let ring = Units {
        pending: fixture.pending.clone(),
        anomaly: fixture.anomaly.clone(),
        log: fixture.log.clone(),
    };
    let mut running = port.start(
        at,
        ring,
        Enabled,
        (Masked::take(&mut enable), &mut seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    *fixture.anomaly.borrow_mut() = true;
    port.serve(&mut running);
    *fixture.anomaly.borrow_mut() = false;
    *fixture.pending.borrow_mut() = 1;
    for _ in 0..2 {
        port.serve(&mut running);
        assert_eq!(give_back(&port), 0);
        assert_eq!(port.needs_stop(&mut running), Signal::Raised);
        assert_eq!(port.went_up(&running, &()), Rest::Signal);
    }
    let stopped = finish(port.stop(running, &()), "it waits for nobody");
    assert_eq!(
        stopped.ended.outcome,
        KeeperOutcome::AfterAnomaly(Anomaly::Length { word: 0xbad })
    );
    assert_eq!(stopped.ended.record.entries, 1);
}
