//! A network ends in its place, and its next run is as the first: the same sockets, seats and
//! listener, on the same storage, whoever let go first.

use oer_protocols_network_core::Ending;

use super::*;
use crate::RestingLanes;

/// Which of two goes first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum First {
    /// What the application has.
    Theirs,
    /// The network.
    Network,
}

/// What `future` answers without a wait.
fn at_once<F: Future>(future: F) -> F::Output {
    match core::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(answer) => answer,
        Poll::Pending => panic!("it is known"),
    }
}

/// One use of a network: a datagram each way, a connection that it opens and one that it is asked
/// for, and then its end.
fn uses<'n, B: Brand + 'n>(
    service: &mut Net<'n, B>,
    (lanes, seats): (
        RestingLanes<'n, 'n, B, SIZE, DEPTH, RECEIVED, CREDITS>,
        [OneSeat<'n, B>; SEATS],
    ),
    (stop, clock): (&Sender<'n, (), 1>, &'static VirtualClock),
    order: First,
) {
    service.port = WirePort::default();
    let wire = service.port.clone();
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let mut peer = Peer::on(wire.clone());
    let mut udp = service
        .bind(5000, Dscp::default(), Group::shared(), lanes)
        .ok()
        .unwrap();
    let [first, second, third] = seats;
    let mut client = first.client();
    let [mut server] = service.listen(LISTEN, [second]).ok().unwrap();
    let remote = peer.remote();
    let (mut opened, mut asked, held) = drive_once(service, stop, clock, async {
        arrive(&wire, 1);
        let came = datagram(udp.receive().await.unwrap());
        let mut sent = udp.send(came.remote, came.block).ok().unwrap();
        sent.finished().await;
        assert_eq!(sent.take().ok(), Some(Sent::Ended(Outcome::Accepted)));
        assert_eq!(datagrams(&wire.0.borrow()), [b"many".to_vec()]);
        let held = udp.reserve().await.unwrap();
        settle().await;
        let _datagram = peer.looks();
        let (opened, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        settle().await;
        let _handshake = peer.looks();
        let (asked, _) = join(server.accept(), peer.connects(4000)).await;
        let mut asked = asked.ok().unwrap();
        peer.says(b"stream");
        let Said::Text(text) = asked.halves().1.received().await else {
            panic!("a text came");
        };
        assert_eq!(text.octets(), b"stream");
        drop(text);
        (opened.ok().unwrap(), asked, held)
    });
    let unsent = udp.send(super::super::peer(), held).ok().unwrap();
    let sent = wire.0.borrow().sent.len();
    match order {
        First::Theirs => {
            drop((opened, asked, unsent));
            drop((udp, client, server, third));
            service.end();
        }
        First::Network => {
            service.end();
            assert_eq!(unsent.take().ok(), Some(Sent::Ended(Outcome::Retired)));
            assert!(udp.closed() && udp.try_reserve().is_err());
            for connection in [&mut opened, &mut asked] {
                let Said::Ended(end) = at_once(connection.halves().1.received()) else {
                    panic!("nothing was left to read");
                };
                assert_eq!(end.ending, Ending::Retired);
            }
            drop((opened, asked));
            assert!(at_once(client.connect(remote, OPTIONS)).is_err());
            assert!(at_once(server.accept()).is_err());
            assert!(service.take_lanes().is_none(), "its socket is held");
            drop((udp, client, server, third));
        }
    }
    run_tasks(clock, service.rests(), async {});
    assert_eq!(
        service.pool().free(),
        POOL,
        "{order:?}: every block is home"
    );
    assert_eq!(wire.0.borrow().sent.len(), sent, "an end says nothing");
}

#[test]
fn the_next_run_is_as_the_first_whoever_let_go_first() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
        let mut parts = (lanes, bench.seats);
        for order in [First::Theirs, First::Network, First::Network, First::Theirs] {
            let runs = (&bench.stop, bench.clock);
            uses(&mut bench.service, parts, runs, order);
            let lanes = bench.service.take_lanes().unwrap();
            assert!(bench.service.take_lanes().is_none(), "it had one socket");
            let seats = core::array::from_fn(|_| bench.service.take_seat().unwrap());
            assert!(bench.service.take_seat().is_none());
            parts = (lanes, seats);
        }
    });
}

/// What an application still has of an ended run.
#[derive(Clone, Copy, Debug)]
enum Has {
    Socket,
    Observer,
    Block,
    Seat,
    Opener,
}

#[test]
fn the_rest_waits_for_the_last_that_is_held_and_hears_it_go() {
    for has in [
        Has::Socket,
        Has::Observer,
        Has::Block,
        Has::Seat,
        Has::Opener,
    ] {
        with_local_network(|right| {
            let mut bench = bench(right);
            let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
            let mut udp = bench
                .service
                .bind(5000, Dscp::default(), Group::shared(), lanes)
                .ok()
                .unwrap();
            let blocks = drive_once(&mut bench.service, &bench.stop, bench.clock, async {
                [udp.reserve().await.unwrap(), udp.reserve().await.unwrap()]
            });
            let [block, sent] = blocks;
            let observer = udp.send(super::super::peer(), sent).ok().unwrap();
            bench.service.end();
            let [first, second, third] = bench.seats;
            let client = first.client();
            let mut held = (
                Some(udp),
                Some(observer),
                Some(block),
                Some((second, third)),
                Some(client),
            );
            let lets_go = |held: &mut (_, _, _, _, _), one: Has| match one {
                Has::Socket => held.0 = None,
                Has::Observer => held.1 = None,
                Has::Block => held.2 = None,
                Has::Seat => held.3 = None,
                Has::Opener => held.4 = None,
            };
            let all = [
                Has::Socket,
                Has::Observer,
                Has::Block,
                Has::Seat,
                Has::Opener,
            ];
            for one in all {
                if core::mem::discriminant(&one) != core::mem::discriminant(&has) {
                    lets_go(&mut held, one);
                }
            }
            let (woken, waker) = counter();
            let cx = &mut Context::from_waker(&waker);
            {
                let mut rests = core::pin::pin!(bench.service.rests());
                assert!(rests.as_mut().poll(cx).is_pending(), "{has:?} is held");
                let before = woken.0.load(Ordering::SeqCst);
                lets_go(&mut held, has);
                assert!(woken.0.load(Ordering::SeqCst) > before, "{has:?} went");
                assert!(rests.as_mut().poll(cx).is_ready(), "{has:?}");
            }
            assert_eq!(bench.service.pool().free(), POOL);
        });
    }
}

/// A socket on port 5000, on storage of its own.
fn bind<'n, B: Brand + 'n>(
    service: &mut Net<'n, B>,
) -> Socket<'n, 'n, B, SIZE, DEPTH, RECEIVED, CREDITS> {
    let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
    service
        .bind(5000, Dscp::default(), Group::shared(), lanes)
        .ok()
        .unwrap()
}

/// A handle of an ended run says nothing to the next one, though its socket's place is as before.
#[test]
fn an_old_handle_reaches_nothing_of_the_next_run() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let mut old = bind(&mut bench.service);
        let block = drive_once(&mut bench.service, &bench.stop, bench.clock, async {
            old.reserve().await.unwrap()
        });
        bench.service.end();
        let mut new = bind(&mut bench.service);
        let wire = bench.peer.wire.clone();
        let refused = old.send(super::super::peer(), block).unwrap_err();
        drop(refused);
        drive_once(&mut bench.service, &bench.stop, bench.clock, async {
            arrive(&wire, 1);
            let came = datagram(new.receive().await.unwrap());
            drop(old);
            settle().await;
            let sent = new.send(came.remote, came.block).ok().unwrap();
            assert_eq!(result_of(sent).await, Sent::Ended(Outcome::Accepted));
        });
        assert_eq!(datagrams(&wire.0.borrow()).len(), 1);
    });
}

/// What an application holds over the whole of the next run and past its end is none of that run's:
/// the others work beside it, and it is free once it is dropped.
#[test]
fn what_is_held_over_the_next_run_hinders_nobody_and_comes_back_after_it() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let old = bind(&mut bench.service);
        let [first, second, third] = bench.seats;
        let mut kept = first.client();
        let mut client = second.client();
        let (service, wire) = (&mut bench.service, bench.peer.wire.clone());
        let remote = bench.peer.remote();
        let held = drive_once(service, &bench.stop, bench.clock, async {
            let (held, _) = join(kept.connect(remote, OPTIONS), bench.peer.accepts()).await;
            held.ok().unwrap()
        });
        service.end();
        drop((client, third));
        client = service.take_seat().unwrap().client();
        let third = service.take_seat().unwrap();
        assert!(service.take_seat().is_none(), "the first is held");
        let mut new = bind(service);
        bench.peer = Peer::on(WirePort::default());
        service.port = bench.peer.wire.clone();
        service.port.0.borrow_mut().switches.on(WireSwitch::Answers);
        drive_once(service, &bench.stop, bench.clock, async {
            let sent = send_one(&mut new, b"new").await;
            assert_eq!(sent, Sent::Ended(Outcome::Accepted));
            let _datagram = bench.peer.looks();
            let (opened, _) = join(client.connect(remote, OPTIONS), bench.peer.accepts()).await;
            assert!(opened.is_ok());
        });
        service.end();
        let sent = wire.0.borrow().sent.len();
        drop(held);
        drop((old, new, kept, client, third));
        run_tasks(bench.clock, service.rests(), async {});
        assert_eq!(service.pool().free(), POOL);
        for _ in 0..SEATS {
            assert!(service.take_seat().is_some());
        }
        assert!(service.take_lanes().is_some() && service.take_lanes().is_some());
        assert_eq!(wire.0.borrow().sent.len(), sent);
    });
}
