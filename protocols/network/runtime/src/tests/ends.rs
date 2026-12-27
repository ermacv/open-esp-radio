//! What is let go comes home, whichever end goes first: a block, a socket, its service, a seat and
//! an observer. The pool's count at the end is what each case is about.

use core::pin::Pin;

use super::*;
use crate::RESERVE_AHEAD;

/// Which of two goes first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum First {
    /// What the application has.
    Theirs,
    /// The service.
    Service,
}
const ORDERS: [First; 2] = [First::Theirs, First::Service];

/// How a service ends, but for its retirement, which gives the pool back.
#[derive(Clone, Copy, Debug)]
enum How {
    Stopped,
    /// Its `run` was dropped in a wait.
    Cancelled,
}

/// Let a service that a test drives by hand go as far as it does: it does not end.
fn turns(run: &mut Pin<&mut impl Future<Output = ()>>) {
    let cx = &mut Context::from_waker(Waker::noop());
    for _ in 0..16 {
        assert!(run.as_mut().poll(cx).is_pending());
    }
}

/// A block, in one of the places a socket has for them.
#[derive(Clone, Copy, Debug)]
enum Lies {
    /// In the application's hands: reserved, or received and not read to its end.
    Reserved,
    Received,
    /// Granted, and not taken.
    Granted,
    /// Arrived, and not received.
    Arrived,
    /// Sent, and not seen by the service.
    Sent,
}
const PLACES: [Lies; 5] = [
    Lies::Reserved,
    Lies::Received,
    Lies::Granted,
    Lies::Arrived,
    Lies::Sent,
];

/// What a test's application has of a block.
enum Has<'n, B> {
    Block(Block<'n, B, SIZE>),
    Observer(Observer<'n>),
    Nothing,
}

/// Bring a block to where it `lies`, the service driven by hand.
fn lay<'n, B: 'n>(
    lies: Lies,
    socket: &mut TestSocket<'n, B>,
    wire: &WirePort,
    run: &mut Pin<&mut impl Future<Output = ()>>,
) -> Has<'n, B> {
    match lies {
        Lies::Reserved | Lies::Sent => {
            assert!(socket.try_reserve().unwrap().is_none());
            turns(run);
            let mut block = socket.try_reserve().unwrap().unwrap();
            if let Lies::Reserved = lies {
                return Has::Block(block);
            }
            block.fill(b"never seen").unwrap();
            Has::Observer(socket.send(peer(), block).ok().unwrap())
        }
        Lies::Granted => {
            assert!(socket.try_reserve().unwrap().is_none());
            turns(run);
            Has::Nothing
        }
        Lies::Received | Lies::Arrived => {
            arrive(wire, 1);
            turns(run);
            if let Lies::Arrived = lies {
                assert_eq!(socket.received(), 1);
                return Has::Nothing;
            }
            Has::Block(datagram(socket.try_receive().unwrap()).block)
        }
    }
}

/// The first three rows of the table: a block wherever it lies, its socket and its service, in
/// both orders.
#[test]
fn a_block_comes_home_from_wherever_it_lies_whoever_goes_first() {
    for lies in PLACES {
        for first in ORDERS {
            for how in [How::Stopped, How::Cancelled] {
                with_local_network(|right| {
                    let Bench {
                        mut service,
                        mut socket,
                        wire,
                        stop,
                        clock,
                    } = bench(right);
                    let mut events = ();
                    let has = {
                        let mut run = pin!(service.run(clock, &mut events));
                        let has = lay(lies, &mut socket, &wire, &mut run);
                        if let How::Stopped = how {
                            stop.try_send(()).ok().unwrap();
                            let cx = &mut Context::from_waker(Waker::noop());
                            assert!(run.as_mut().poll(cx).is_ready());
                        }
                        has
                    };
                    let case = std::format!("{lies:?} {first:?} {how:?}");
                    let mut retired = match first {
                        First::Theirs => {
                            // Nothing drives the service meanwhile: what they let go waits for
                            // its end.
                            let has = theirs(socket, has);
                            let retired = service.retire().retired;
                            assert!(has.is_none_or(|sent| sent == Sent::Ended(Outcome::Retired)));
                            retired
                        }
                        First::Service => {
                            let mut retired = service.retire().retired;
                            retired.pool.take_home();
                            // What was sent and never seen went with the service.
                            let out = usize::from(!matches!(lies, Lies::Sent));
                            assert_eq!(retired.pool.outstanding(), out, "{case}");
                            assert_eq!(
                                socket.try_reserve().is_err(),
                                !matches!(lies, Lies::Granted)
                            );
                            let ended = theirs(socket, has);
                            assert!(ended.is_none_or(|sent| sent == Sent::Ended(Outcome::Retired)));
                            retired
                        }
                    };
                    retired.pool.take_home();
                    assert_eq!(retired.pool.outstanding(), 0, "{case}");
                    assert_eq!(retired.pool.free(), BLOCKS, "{case}");
                });
            }
        }
    }
}

/// The application's end of a case goes: its socket, then what it has.
fn theirs<'n, B: 'n>(socket: TestSocket<'n, B>, has: Has<'n, B>) -> Option<Sent> {
    drop(socket);
    match has {
        Has::Block(block) => {
            drop(block);
            None
        }
        // One whose command the service never saw hears of it at the service's end alone.
        Has::Observer(observer) => observer.take().ok(),
        Has::Nothing => None,
    }
}

/// The service is dropped and hands nothing on: whoever is left of the two ends finds no lane with
/// a block that nobody lets go, and is told.
#[test]
fn a_dropped_service_takes_no_block_with_it_into_a_lane() {
    for lies in PLACES {
        for first in ORDERS {
            with_local_network(|right| {
                let Bench {
                    mut service,
                    mut socket,
                    wire,
                    clock,
                    ..
                } = bench(right);
                let mut events = ();
                let has = {
                    let mut run = pin!(service.run(clock, &mut events));
                    lay(lies, &mut socket, &wire, &mut run)
                };
                if first == First::Theirs {
                    drop((socket, service));
                    if let Has::Observer(observer) = has {
                        let sent = observer.take().ok();
                        assert_eq!(sent, Some(Sent::Ended(Outcome::Retired)));
                    }
                    return;
                }
                drop(service);
                if let Has::Block(block) = has {
                    // It is refused, and the block is the caller's to let go.
                    let refused = socket.send(peer(), block).err().unwrap();
                    assert_eq!(refused.reason, Refusal::Closed);
                }
                drop(socket);
            });
        }
    }
}

/// A block that is let go while the service runs is a waiting socket's, and nobody has to ask.
#[test]
fn a_block_let_go_wakes_the_service_for_who_waits() {
    with_local_network(|right| {
        let (mut service, [first, mut limited], _, stop) = pair(right, 1, MemoryPolicy::KEEP);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut events = ();
        let cx = &mut Context::from_waker(Waker::noop());
        let drive = async {
            let held = limited.reserve().await.unwrap();
            assert!(pin!(limited.reserve()).poll(cx).is_pending());
            settle().await;
            assert!(pin!(limited.reserve()).poll(cx).is_pending(), "its limit");
            drop((first, held));
            let again = limited.reserve().await.unwrap();
            stop.try_send(()).ok().unwrap();
            again
        };
        let (_, again) = run_tasks(clock, service.run(clock, &mut events), drive);
        let mut pool = service.retire().retired.pool;
        assert_eq!(pool.outstanding(), 1);
        drop(again);
        assert_eq!(pool.take_home(), 1);
    });
}

/// A block outlives its service, and is the next one's when it is let go: under its group's limit
/// until then.
#[test]
fn a_block_let_go_reaches_the_service_that_has_the_pool_then() {
    with_local_network(|right| {
        let (mut service, [_first, mut second], _, stop) = pair(right, 1, MemoryPolicy::KEEP);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut events = ();
        let drive = async {
            let held = second.reserve().await.unwrap();
            stop.try_send(()).ok().unwrap();
            held
        };
        let (_, held) = run_tasks(clock, service.run(clock, &mut events), drive);
        let retired = service.retire().retired;
        let interface = Interface::new(
            Eui48::new(LOCAL),
            Ipv4::new(
                Ipv4Address::new(OUR_IP),
                PrefixLength::constant::<24>(),
                None,
            )
            .unwrap(),
            Mtu::ETHERNET,
            AGE,
        );
        let owner = NetworkOwner::new(retired.brand, interface, retired.pool, retired.port);
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let mut next: TestPair<'_, _, 2> = Service::new(owner, MemoryPolicy::KEEP, stopping);
        let group = held.group();
        let mut socket = next
            .bind(5002, Dscp::default(), group, storage())
            .ok()
            .unwrap();
        let cx = &mut Context::from_waker(Waker::noop());
        let drive = async {
            assert!(pin!(socket.reserve()).poll(cx).is_pending());
            settle().await;
            let waits = pin!(socket.reserve()).poll(cx).is_pending();
            assert!(waits, "the limit holds");
            drop(held);
            let block = socket.reserve().await.unwrap();
            stop.try_send(()).ok().unwrap();
            block
        };
        let (_, block) = run_tasks(clock, next.run(clock, &mut events), drive);
        drop((block, socket));
        let mut pool = next.retire().retired.pool;
        pool.take_home();
        assert_eq!(pool.outstanding(), 0);
    });
}

/// What a socket holds ahead goes with it, whether its service has ended or not.
#[test]
fn a_socket_lets_all_go_that_it_held_ahead() {
    for first in ORDERS {
        with_local_network(|right| {
            let Bench {
                mut service,
                mut socket,
                clock,
                ..
            } = bench(right);
            let mut events = ();
            {
                let mut run = pin!(service.run(clock, &mut events));
                socket.reserve_ahead(RESERVE_AHEAD);
                assert!(socket.try_reserve().unwrap().is_none());
                turns(&mut run);
                // It took them out of their lane, all but the one that it gives here.
                drop(socket.try_reserve().unwrap().unwrap());
            }
            let mut socket = Some(socket);
            if first == First::Theirs {
                socket = None;
            }
            let mut pool = service.retire().retired.pool;
            drop(socket);
            pool.take_home();
            assert_eq!((pool.outstanding(), pool.free()), (0, BLOCKS));
        });
    }
}

/// An observer gives its result up, in either order with the socket and the service, and holds no
/// block.
#[test]
fn an_observer_outlives_its_socket_and_its_service() {
    for first in ORDERS {
        with_local_network(|right| {
            let Bench {
                mut service,
                mut socket,
                clock,
                ..
            } = bench(right);
            let mut events = ();
            let observer = {
                let mut run = pin!(service.run(clock, &mut events));
                assert!(socket.try_reserve().unwrap().is_none());
                turns(&mut run);
                let mut block = socket.try_reserve().unwrap().unwrap();
                block.fill(b"goes").unwrap();
                let observer = socket.send(peer(), block).ok().unwrap();
                turns(&mut run);
                observer
            };
            let mut observer = Some(observer);
            if first == First::Theirs {
                observer = None;
            }
            drop(socket);
            let mut pool = service.retire().retired.pool;
            if let Some(observer) = observer {
                let sent = observer.take().ok();
                assert_eq!(sent, Some(Sent::Ended(Outcome::Accepted)));
            }
            pool.take_home();
            assert_eq!(pool.outstanding(), 0);
        });
    }
}

/// A dropped socket's lanes and its place are the next one's, wherever its blocks lay: the next is
/// as the first, and whoever holds the old one's observer keeps the lanes from it.
#[test]
fn a_dropped_socket_s_lanes_are_the_next_one_s() {
    with_local_network(|right| {
        let Bench {
            mut service,
            mut socket,
            wire,
            clock,
            ..
        } = bench(right);
        let mut events = ();
        for (lies, closes) in PLACES
            .into_iter()
            .flat_map(|lies| [(lies, false), (lies, true)])
        {
            let has = {
                let mut run = pin!(service.run(clock, &mut events));
                let has = lay(lies, &mut socket, &wire, &mut run);
                if closes {
                    let cx = &mut Context::from_waker(Waker::noop());
                    assert!(pin!(socket.close()).poll(cx).is_pending());
                }
                has
            };
            assert!(
                service.take_lanes().is_none(),
                "{lies:?}: it has its socket"
            );
            drop(socket);
            assert!(service.take_lanes().is_none(), "{lies:?}: no turn heard");
            turns(&mut pin!(service.run(clock, &mut events)));
            if let Has::Observer(observer) = has {
                assert!(service.take_lanes().is_none(), "its result is owed");
                let sent = observer.take().ok();
                assert_eq!(sent, Some(Sent::Ended(Outcome::Closed)));
            }
            let lanes = service.take_lanes().unwrap();
            assert!(service.take_lanes().is_none(), "{lies:?}: once");
            socket = service
                .bind(5000, Dscp::default(), Group::shared(), lanes)
                .ok()
                .unwrap();
            assert!(!socket.closed(), "{lies:?}");
            assert!(socket.try_receive().is_none(), "{lies:?}");
        }
        // All its credits are there, and it asks one block at a time as a new one does.
        let mut run = pin!(service.run(clock, &mut events));
        let mut observers = Vec::new();
        for _ in 0..CREDITS {
            assert!(socket.try_reserve().unwrap().is_none());
            turns(&mut run);
            let block = socket.try_reserve().unwrap().unwrap();
            observers.push(socket.send(peer(), block).ok().unwrap());
        }
        turns(&mut run);
        for observer in observers {
            let sent = observer.take().ok();
            assert_eq!(sent, Some(Sent::Ended(Outcome::Accepted)));
        }
    });
}

/// An observer that is let go after its socket frees the lanes, with nobody to read the result.
#[test]
fn an_observer_let_go_late_frees_the_lanes() {
    with_local_network(|right| {
        let Bench {
            mut service,
            mut socket,
            wire,
            clock,
            ..
        } = bench(right);
        let mut events = ();
        let has = {
            let mut run = pin!(service.run(clock, &mut events));
            lay(Lies::Sent, &mut socket, &wire, &mut run)
        };
        drop(socket);
        turns(&mut pin!(service.run(clock, &mut events)));
        assert!(service.take_lanes().is_none());
        drop(has);
        assert!(service.take_lanes().is_some());
    });
}
