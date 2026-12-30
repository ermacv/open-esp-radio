use std::boxed::Box;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::{Context, Poll};

use oer_ip_espressif_wifi_mac_receive_order::{Anomaly, RebindBlocked};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch, Lending};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Served, Spares, Stop};

use super::*;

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

/// What the scripted ring was asked, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Serve,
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

impl KeeperRing for Script {
    type Enabled = Enabled;
    type Edge = Edge;
    type Spares = Pool;
    type Control = u32;
    const DESCRIPTORS: usize = 2;

    fn stop(&mut self, Enabled: Enabled) -> Edge {
        self.asked.borrow_mut().push(Asked::Stop);
        Edge
    }

    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        _ends: &mut Ends<'static, 'static, Pool, L, LONGEST, DOWN, PLACES>,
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

impl oer_soc_espressif_family_contracts_platform::LevelWait for Raises {
    fn next_entry(&self) -> impl core::future::Future<Output = ()> {
        next_entry()
    }
}

impl oer_soc_espressif_family_contracts_platform::LevelRun for Raises {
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

fn served(rebound: u32, joined: u32, stop: Stop) -> Served {
    Served {
        rebound,
        joined,
        longer: 0,
        stop,
    }
}

const L: usize = 64;
type Start = KeeperStart<Script, Raises, L, L, 4, 2>;
type End = KeeperEnd<Script, Raises, L, L, 4, 2>;

/// A keeper's start over `services`, and the port's ends of its latches.
struct Fixture {
    start: Occupied<'static, Start>,
    orders: LatchRaise<Orders>,
    indication: LatchTake<Indication>,
    raises: Raises,
    asked: Rc<RefCell<Vec<Asked>>>,
}

fn fixture(services: Vec<Service<u32>>) -> Fixture {
    let down = Box::leak(Box::new(AffineSpscQueue::<Down<'static, u32, L>, 4>::new()));
    let places = Box::leak(Box::new(Lending::<&'static mut [u8; L], 2>::new()));
    let (orders, orders_taken) = Box::leak(Box::new(Latch::new())).split();
    let (indicated, indication) = Box::leak(Box::new(Latch::new())).split();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let raises = Raises::default();
    Fixture {
        start: Occupied::fill(
            Box::leak(Box::new(MaybeUninit::uninit())),
            KeeperStart {
                ring: Script {
                    services: services.into(),
                    asked: asked.clone(),
                },
                walker: Enabled,
                ends: Ends {
                    down: down.split().0,
                    spares: Box::leak(Box::default()),
                    places: places
                        .of([(); 2].map(|()| &mut *Box::leak(Box::new([0; L]))))
                        .0,
                },
                orders: orders_taken,
                indication: indicated,
                pend: raises.clone(),
                end: Box::leak(Box::new(MaybeUninit::uninit())),
            },
        ),
        orders,
        indication,
        raises,
        asked,
    }
}

/// One entry of the keeper's line: one poll of its future.
fn enter(
    keeper: &mut Pin<&mut impl Future<Output = Occupied<'static, End>>>,
) -> Option<Occupied<'static, End>> {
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
    assert_eq!(fixture.indication.take(), Indication::EMPTY);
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
    fixture.orders.raise(Order::Stop.set());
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
    orders.raise(Order::Stop.set());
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
    assert!(
        indication.take().contains(Indicated::Anomaly),
        "the indication"
    );
    assert_eq!(
        raises.0.get(),
        1,
        "the port raised once for the unit and the anomaly"
    );
    enter(&mut keeper);
    enter(&mut keeper);
    assert_eq!(indication.take(), Indication::EMPTY, "indicated once");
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
    orders.raise(Order::Stop.set());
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
    orders.raise(Order::Stop.set());
    let mut keeper = core::pin::pin!(keep(fixture.start, |pend| pend));
    let mut end = enter(&mut keeper).expect("ended");
    // The orders' reader came back: a second stop reaches it.
    orders.raise(Order::Stop.set());
    assert!(end.orders.take().contains(Order::Stop));
    // The down queue's sender came back with room.
    assert!(end.ends.down.try_reserve().is_ok());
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
    type Mask = ();
    fn publish(&mut self, (): ()) {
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
        let unmasked = masked.publish(());
        let masked = unmasked.mask();
        let _unmasked = masked.publish(());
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
        let _unmasked = Masked::take(enable).publish(());
        Err(())
    }
    let mut enable = Enable::default();
    assert!(early(&mut enable).is_err());
    assert_eq!(enable.0, [Wrote::Masked, Wrote::Published, Wrote::Masked]);
}

/// An interrupt comes for no more units than a quarter of the ring and than an aggregate has, and never for more
/// than eight: a small ring does not run out before its server hears of it.
#[test]
fn an_interrupt_comes_before_the_ring_or_the_aggregate_is_over() {
    use RxUnitsPerInterrupt::{Eight, Four, One, Two};
    // The images of today: a ring of 32 and windows of 16 and 32.
    assert_eq!(units_per_interrupt::<32, 16>(), Eight);
    assert_eq!(units_per_interrupt::<32, 32>(), Eight);
    // Longer ones change nothing.
    assert_eq!(units_per_interrupt::<128, 64>(), Eight);
    // The ring is the shorter one.
    assert_eq!(units_per_interrupt::<31, 32>(), Four);
    assert_eq!(units_per_interrupt::<16, 8>(), Four);
    assert_eq!(units_per_interrupt::<8, 4>(), Two);
    assert_eq!(units_per_interrupt::<4, 4>(), One);
    // The aggregate is.
    assert_eq!(units_per_interrupt::<32, 7>(), Four);
    assert_eq!(units_per_interrupt::<32, 3>(), Two);
    assert_eq!(units_per_interrupt::<32, 1>(), One);
}
