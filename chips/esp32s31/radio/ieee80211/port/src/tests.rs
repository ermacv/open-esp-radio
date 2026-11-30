use std::boxed::Box;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use oer_chips_family_drivers_receive_list::{Anomaly, RebindBlocked};
use oer_portable_hand_over::{AffineSpscQueue, Ask, Latch, LatchSet, Question};
use oer_portable_receive_keeper::{Down, Ends, Place, Served, Stop};

use super::*;

/// What the scripted ring was asked, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Serve,
    Report,
    Stop,
}

/// The walker's proofs of the scripted ring.
struct Enabled;
struct Edge;

/// A ring whose services are scripted: each service gives the next one, or
/// an empty walk when the script is spent.
struct Script {
    services: VecDeque<Service<u32>>,
    asked: Rc<RefCell<Vec<Asked>>>,
}

impl KeeperRing<3> for Script {
    type Enabled = Enabled;
    type Edge = Edge;
    type Buffer = u32;
    type Control = u32;

    fn stop(&mut self, Enabled: Enabled) -> Edge {
        self.asked.borrow_mut().push(Asked::Stop);
        Edge
    }

    fn report(&mut self) -> [u32; 3] {
        self.asked.borrow_mut().push(Asked::Report);
        let served = self
            .asked
            .borrow()
            .iter()
            .filter(|asked| **asked == Asked::Serve)
            .count();
        core::array::from_fn(|at| u32::try_from(served + at).expect("a few words"))
    }

    fn serve<
        const L: usize,
        const LONGEST: usize,
        const DOWN: usize,
        const SPARES: usize,
        const PLACES: usize,
    >(
        &mut self,
        _ends: &mut Ends<'static, 'static, u32, L, LONGEST, DOWN, SPARES, PLACES>,
    ) -> Service<u32> {
        self.asked.borrow_mut().push(Asked::Serve);
        self.services.pop_front().unwrap_or(Service {
            served: served(0, 0, Stop::Walked),
            end: Ok(()),
        })
    }
}

/// The port's raises, counted.
#[derive(Clone, Default)]
struct Raises(Rc<Cell<u32>>);

impl oer_chips_family_platform_port::LevelWait for Raises {
    fn next_entry(&self) -> impl core::future::Future<Output = ()> {
        next_entry()
    }
}

impl oer_chips_family_platform_port::LevelRun for Raises {
    fn raise(&self) {
        self.0.set(self.0.get() + 1);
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

fn served(rebound: u32, joined: u32, stop: Stop<RebindBlocked>) -> Served<RebindBlocked> {
    Served {
        rebound,
        joined,
        longer: 0,
        stop,
    }
}

const L: usize = 64;
type Start = KeeperStart<Script, Raises, L, L, 4, 4, 2, 3>;
type End = KeeperEnd<Script, Raises, L, L, 4, 4, 2, 3>;

/// A keeper's start over `services`, and the port's ends of its latches.
struct Fixture {
    start: Start,
    orders: LatchRaise<Orders>,
    indication: LatchTake<Indication>,
    question: Asker<3>,
    ask: Ask,
    raises: Raises,
    asked: Rc<RefCell<Vec<Asked>>>,
}

fn fixture(services: Vec<Service<u32>>) -> Fixture {
    let down = Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, 4>::new()));
    let spares = Box::leak(Box::new(AffineSpscQueue::<u32, 4>::new()));
    let places = Box::leak(Box::new(AffineSpscQueue::<Place<'static, L>, 2>::new()));
    let (orders, orders_taken) = Box::leak(Box::new(Latch::new())).split();
    let (indicated, indication) = Box::leak(Box::new(Latch::new())).split();
    let (question, answerer, ask) = Box::leak(Box::new(Question::new())).split();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let raises = Raises::default();
    Fixture {
        start: KeeperStart {
            ring: Script {
                services: services.into(),
                asked: asked.clone(),
            },
            walker: Enabled,
            ends: Ends {
                down: down.split().0,
                spares: spares.split().1,
                places: places.split().1,
            },
            orders: orders_taken,
            indication: indicated,
            pend: raises.clone(),
            question: answerer,
        },
        orders,
        indication,
        question,
        ask,
        raises,
        asked,
    }
}

/// One entry of the keeper's line: one poll of its future.
fn enter(keeper: &mut Pin<&mut impl Future<Output = End>>) -> Option<End> {
    let mut cx = Context::from_waker(core::task::Waker::noop());
    match keeper.as_mut().poll(&mut cx) {
        Poll::Ready(end) => Some(end),
        Poll::Pending => None,
    }
}

#[test]
fn nothing_is_served_before_the_first_entry_and_each_entry_serves_once() {
    let mut fixture = fixture(Vec::new());
    let asked = fixture.asked.clone();
    let keeper = keep(fixture.start, |pend| pend);
    assert!(asked.borrow().is_empty(), "nothing before the first entry");
    let mut keeper = core::pin::pin!(keeper);
    assert!(enter(&mut keeper).is_none());
    assert_eq!(*asked.borrow(), [Asked::Serve]);
    assert!(enter(&mut keeper).is_none());
    assert!(enter(&mut keeper).is_none());
    assert_eq!(*asked.borrow(), [Asked::Serve, Asked::Serve, Asked::Serve]);
    assert_eq!(fixture.raises.0.get(), 0, "nothing went down: no raise");
    assert_eq!(fixture.indication.take(), Indication::NONE);
}

#[test]
fn a_service_that_sent_units_raises_the_port_once() {
    let fixture = fixture(std::vec![
        Service {
            served: served(3, 1, Stop::Walked),
            end: Ok(()),
        },
        Service {
            served: served(0, 0, Stop::NoSpare),
            end: Ok(()),
        },
        Service {
            served: served(0, 2, Stop::Walked),
            end: Ok(()),
        },
    ]);
    let raises = fixture.raises.clone();
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    enter(&mut keeper);
    assert_eq!(raises.0.get(), 1);
    enter(&mut keeper);
    assert_eq!(
        raises.0.get(),
        1,
        "a service that sent nothing raises nothing"
    );
    enter(&mut keeper);
    assert_eq!(raises.0.get(), 2);
}

#[test]
fn a_stop_before_the_first_entry_makes_the_edge_and_serves_nothing() {
    let fixture = fixture(Vec::new());
    let asked = fixture.asked.clone();
    fixture.orders.raise(Orders::STOP);
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    let end = enter(&mut keeper).expect("the stop ends the keeper at its first entry");
    assert_eq!(*asked.borrow(), [Asked::Stop]);
    assert_eq!(end.record.entries, 0);
    assert_eq!(end.outcome, KeeperOutcome::Stopped);
}

#[test]
fn a_stop_after_services_ends_at_the_next_entry_with_the_record_of_each() {
    let fixture = fixture(std::vec![
        Service {
            served: served(2, 0, Stop::NoSpare),
            end: Ok(()),
        },
        Service {
            served: served(0, 1, Stop::NoPlace),
            end: Ok(()),
        },
        Service {
            served: served(0, 0, Stop::DownFull),
            end: Ok(()),
        },
        Service {
            served: Served {
                rebound: 1,
                joined: 0,
                longer: 2,
                stop: Stop::Blocked(RebindBlocked::AtNext),
            },
            end: Ok(()),
        },
    ]);
    let asked = fixture.asked.clone();
    let orders = fixture.orders;
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    for _ in 0..4 {
        assert!(enter(&mut keeper).is_none());
    }
    orders.raise(Orders::STOP);
    let end = enter(&mut keeper).expect("the stop is read at the next entry");
    assert_eq!(asked.borrow().last(), Some(&Asked::Stop));
    assert_eq!(
        asked
            .borrow()
            .iter()
            .filter(|asked| **asked == Asked::Serve)
            .count(),
        4,
        "the entry that reads the stop serves nothing"
    );
    let record = end.record;
    assert_eq!(
        (record.entries, record.rebound, record.joined, record.longer),
        (4, 3, 1, 2)
    );
    assert_eq!(
        (
            record.no_spare,
            record.no_place,
            record.down_full,
            record.blocked
        ),
        (1, 1, 1, 1)
    );
}

#[test]
fn an_anomaly_is_kept_indicated_once_and_nothing_is_served_after_it() {
    let fixture = fixture(std::vec![
        Service {
            served: served(1, 0, Stop::Walked),
            end: Err(Anomaly::Length { word: 0xabcd }),
        },
        Service {
            served: served(5, 0, Stop::Walked),
            end: Err(Anomaly::DoorbellPending),
        },
    ]);
    let asked = fixture.asked.clone();
    let raises = fixture.raises.clone();
    let (orders, mut indication) = (fixture.orders, fixture.indication);
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    enter(&mut keeper);
    assert!(indication.take().anomaly(), "the indication");
    assert_eq!(
        raises.0.get(),
        1,
        "the port raised once for the unit and the anomaly"
    );
    enter(&mut keeper);
    enter(&mut keeper);
    assert_eq!(indication.take(), Indication::NONE, "indicated once");
    assert_eq!(
        asked
            .borrow()
            .iter()
            .filter(|asked| **asked == Asked::Serve)
            .count(),
        1,
        "nothing served after the anomaly"
    );
    assert_eq!(raises.0.get(), 1);
    orders.raise(Orders::STOP);
    let end = enter(&mut keeper).expect("the stop still ends it");
    assert_eq!(
        end.outcome,
        KeeperOutcome::AfterAnomaly(Anomaly::Length { word: 0xabcd })
    );
    assert_eq!(end.record.entries, 3);
    assert_eq!(asked.borrow().last(), Some(&Asked::Stop));
}

#[test]
fn an_anomaly_with_nothing_sent_still_raises_the_port() {
    let fixture = fixture(std::vec![Service {
        served: served(0, 0, Stop::Walked),
        end: Err(Anomaly::DoorbellPending),
    }]);
    let raises = fixture.raises.clone();
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    enter(&mut keeper);
    assert_eq!(raises.0.get(), 1);
}

#[test]
fn the_end_gives_back_the_ends_and_latches_its_start_took() {
    let fixture = fixture(Vec::new());
    let orders = fixture.orders;
    orders.raise(Orders::STOP);
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    let mut end = enter(&mut keeper).expect("ended");
    // The orders' reader came back: a second stop reaches it.
    orders.raise(Orders::STOP);
    assert!(end.orders.take().stops());
    // The down queue's sender came back with room.
    assert!(end.ends.down.try_reserve().is_ok());
}

#[test]
fn the_latch_sets_keep_only_their_members() {
    assert_eq!(Orders::of_word(u32::MAX), Orders::STOP);
    assert_eq!(Orders::of_word(Orders::STOP.word()), Orders::STOP);
    assert!(!Orders::NONE.stops());
    assert_eq!(Orders::NONE.word(), 0, "no order raises nothing");
    assert_eq!(Indication::NONE.word(), 0, "no indication raises nothing");
    assert_eq!(Indication::of_word(u32::MAX), Indication::ANOMALY);
    assert!(!Indication::NONE.anomaly());
}

/// What the guard did to the enable word, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wrote {
    Published,
    Masked,
}

#[derive(Default)]
struct Enable(Vec<Wrote>);

impl BankEnable for Enable {
    fn publish(&mut self, _mask: MacInterruptMask) {
        self.0.push(Wrote::Published);
    }
    fn mask_all(&mut self) {
        self.0.push(Wrote::Masked);
    }
}

#[test]
fn the_bank_is_masked_at_its_take_unmasked_by_its_publication_and_masked_by_each_end() {
    let mut enable = Enable::default();
    {
        let masked = Masked::take(&mut enable);
        let unmasked = masked.publish(MASK);
        let masked = unmasked.mask();
        let _unmasked = masked.publish(MASK);
    }
    assert_eq!(
        enable.0,
        [
            Wrote::Masked,
            Wrote::Published,
            Wrote::Masked,
            Wrote::Published,
            Wrote::Masked
        ],
        "the take, a run, a second run let go: its drop masks"
    );
}

#[test]
fn an_unmasked_bank_let_go_on_an_early_return_is_masked() {
    fn early(enable: &mut Enable) -> Result<(), ()> {
        let _unmasked = Masked::take(enable).publish(MASK);
        Err(())
    }
    let mut enable = Enable::default();
    assert!(early(&mut enable).is_err());
    assert_eq!(enable.0, [Wrote::Masked, Wrote::Published, Wrote::Masked]);
}

const MASK: MacInterruptMask =
    oer_chips_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK;

#[test]
fn a_question_is_answered_at_the_next_entry_before_its_service_and_raises_the_port() {
    let mut fixture = fixture(Vec::new());
    let asked = fixture.asked.clone();
    let raises = fixture.raises.clone();
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    enter(&mut keeper);
    let out = fixture.question.ask(fixture.ask);
    let Err(out) = fixture.question.answer(out) else {
        panic!("not before the keeper's entry");
    };
    enter(&mut keeper);
    assert_eq!(
        asked.borrow()[1..],
        [Asked::Report, Asked::Serve],
        "the report read before the entry's service"
    );
    let (words, _ask) = fixture.question.answer(out).ok().expect("answered");
    assert_eq!(
        words,
        [1, 2, 3],
        "read after the first service, before the second"
    );
    assert_eq!(raises.0.get(), 1, "the answer raised the port");
    enter(&mut keeper);
    assert_eq!(
        asked
            .borrow()
            .iter()
            .filter(|asked| **asked == Asked::Report)
            .count(),
        1,
        "one question, one answer"
    );
}

#[test]
fn a_question_after_an_anomaly_is_still_answered() {
    let mut fixture = fixture(std::vec![Service {
        served: served(0, 0, Stop::Walked),
        end: Err(Anomaly::DoorbellPending),
    }]);
    let raises = fixture.raises.clone();
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    enter(&mut keeper);
    assert_eq!(raises.0.get(), 1, "the anomaly's one raise");
    let out = fixture.question.ask(fixture.ask);
    enter(&mut keeper);
    assert!(
        fixture.question.answer(out).is_ok(),
        "the ring's state read"
    );
    assert_eq!(
        raises.0.get(),
        2,
        "the answer's raise, and none for the anomaly again"
    );
}
