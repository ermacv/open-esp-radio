//! The port's start, stop and question through its public API, over a
//! line of the tests that polls the real keeper at each pend.

use std::boxed::Box;
use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscSender, Latch, LatchRaise, Question,
};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place, Served, Stop};
use oer_soc_espressif_family_radio_ieee80211_receive_list::Anomaly;

use crate::{
    AtRest, BankEnable, Indication, KeeperEnd, KeeperOutcome, KeeperParts, KeeperRing, KeeperStart,
    MacSeen, Masked, Orders, PortEnds, Receive, Service,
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
    Reported,
    Edge,
    Published,
    Masked,
}

type Log = Rc<RefCell<Vec<Event>>>;

const L: usize = 64;
const N: usize = 4;
const W: usize = 2;

/// A ring that rebinds a unit for each spare it is given, up to `pending`
/// units completed, or ends a service with an anomaly when told.
struct Units {
    pending: Rc<RefCell<u32>>,
    anomaly: Rc<RefCell<bool>>,
    log: Log,
}

struct Enabled;
struct Edge;

impl KeeperRing<W> for Units {
    type Enabled = Enabled;
    type Edge = Edge;
    type Buffer = u32;
    type Control = u32;

    fn stop(&mut self, Enabled: Enabled) -> Edge {
        self.log.borrow_mut().push(Event::Edge);
        Edge
    }

    fn report(&mut self) -> [u32; W] {
        self.log.borrow_mut().push(Event::Reported);
        [7, *self.pending.borrow()]
    }

    fn serve<
        const PL: usize,
        const LONGEST: usize,
        const DOWN: usize,
        const SPARES: usize,
        const PLACES: usize,
    >(
        &mut self,
        ends: &mut Ends<'static, 'static, u32, PL, LONGEST, DOWN, SPARES, PLACES>,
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
            let Ok(spare) = ends.spares.try_receive() else {
                break Stop::NoSpare;
            };
            *self.pending.borrow_mut() -= 1;
            rebound += 1;
            permit.send(Down::Rebound {
                buffer: spare,
                len: 100,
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

type Start = KeeperStart<Units, Raises, L, L, N, N, 1, W>;
type End = KeeperEnd<Units, Raises, L, L, N, N, 1, W>;

struct Rest;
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

/// The port's own level in the tests: its wait for its next entry.
struct Own;

impl oer_soc_espressif_family_contracts_platform::LevelWait for Own {
    fn next_entry(&self) -> impl Future<Output = ()> {
        next_entry()
    }
}

impl oer_soc_espressif_family_contracts_platform::LevelTaskLine for Line {
    type Hart = ();
    type Resting = Rest;
    type Ended = Ended;
    type Start = Start;
    type Output = End;

    fn start(&mut self, Rest: Rest, start: Start, (): &()) {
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

    fn retire(&mut self, Ended: Ended, (): &()) -> Rest {
        self.log.borrow_mut().push(Event::Retired);
        Rest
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

type Port = Receive<Line, u32, L, N, N, 1, W>;
type Rested = AtRest<Line, u32, Raises, L, L, N, N, 1, W>;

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

/// The port and its keeper at rest, its four spares up the queue.
fn fixture() -> Fixture {
    let log = Log::default();
    let down = Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, N>::new()));
    let spares = Box::leak(Box::new(AffineSpscQueue::<u32, N>::new()));
    let places = Box::leak(Box::new(AffineSpscQueue::<Place<'static, L>, 1>::new()));
    let (order, orders) = Box::leak(Box::new(Latch::<Orders>::new())).split();
    let (indicated, indications) = Box::leak(Box::new(Latch::<Indication>::new())).split();
    let (asker, answerer, ask) = Box::leak(Box::new(Question::<W>::new())).split();
    let (down_tx, down_rx) = down.split();
    let (spares_up, spares_rx) = spares.split();
    let (places_up, places_rx) = places.split();
    for spare in 100..104_u32 {
        assert!(spares_up.try_send(spare).is_ok());
    }
    let (latched, seen_take) = Box::leak(Box::new(Latch::<MacInterruptSeenSet>::new())).split();
    let (fatal_raise, fatal_take) = Box::leak(Box::new(AffineSpscQueue::<u32, 1>::new())).split();
    let raises = Raises::default();
    let port = Receive::new(
        Line {
            keeper: RefCell::new(None),
            output: RefCell::new(None),
            log: log.clone(),
        },
        PortEnds {
            down: down_rx,
            spares: spares_up,
            places: places_up,
            orders: order,
            indication: indications,
            question: asker,
        },
    );
    let at = AtRest::new(
        Rest,
        KeeperParts {
            ends: Ends {
                down: down_tx,
                spares: spares_rx,
                places: places_rx,
            },
            orders,
            indication: indicated,
            pend: raises.clone(),
            question: answerer,
        },
        ask,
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
fn give_back(port: &Port) -> u32 {
    let mut taken = 0;
    while let Ok(down) = port.ends.down.try_receive() {
        let Down::Rebound { buffer, .. } = down else {
            panic!("the ring of the tests joins nothing");
        };
        assert!(port.ends.spares.try_send(buffer).is_ok());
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
    fixture.port.pend(&());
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
    assert_eq!(stopped.outcome, KeeperOutcome::Stopped);
    assert_eq!(stopped.record.rebound, 3);
    // The second start over what the stop gave back.
    *fixture.pending.borrow_mut() = 2;
    let crate::Stopped { bank, at, ring, .. } = stopped;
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
fn units_down_at_a_stop_stay_down_for_their_reader() {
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
    let _stopped = finish(fixture.port.stop(running, &()), "stopped");
    assert_eq!(
        give_back(&fixture.port),
        2,
        "the stop refused nothing and took nothing"
    );
}

#[test]
fn a_stop_after_an_anomaly_gives_its_outcome_and_takes_the_indication() {
    let mut fixture = fixture();
    let mut enable = Enable(fixture.log.clone());
    *fixture.anomaly.borrow_mut() = true;
    let units = ring(&fixture);
    let running = fixture.port.start(
        fixture.at,
        units,
        Enabled,
        (Masked::take(&mut enable), &mut fixture.seen),
        MAC_STATION_INTERRUPT_MASK,
        &(),
    );
    let stopped = finish(
        fixture.port.stop(running, &()),
        "a stop after an anomaly ends in its pend's entry too",
    );
    assert_eq!(
        stopped.outcome,
        KeeperOutcome::AfterAnomaly(Anomaly::Length { word: 0xbad })
    );
    assert_eq!(
        fixture.port.ends.indication.take(),
        Indication::EMPTY,
        "the indication's life ended with the stop"
    );
}

#[test]
fn a_question_is_answered_by_the_running_keeper_and_a_stop_after_it_ends_as_any() {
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
    let (words, running) = finish(
        fixture.port.report(running, &(), &Own),
        "the question's pend makes the entry that answers it",
    );
    assert_eq!(words, [7, 0]);
    let stopped = finish(fixture.port.stop(running, &()), "stopped");
    assert_eq!(stopped.outcome, KeeperOutcome::Stopped);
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
    fixture.port.pend(&());
    assert_eq!(
        *fixture.pending.borrow(),
        0,
        "the spares back, the rest served"
    );
    drop(running);
}
