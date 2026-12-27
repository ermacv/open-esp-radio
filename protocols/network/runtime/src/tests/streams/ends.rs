//! How a connection goes and how it ends.

use super::*;

/// SYN-SENT to TIME-WAIT, by the application's calls: a stream each way, both
/// ends, and what is said of the end.
#[test]
fn a_client_opens_talks_and_closes() {
    with_seats(async |client, _, peer, clock| {
        let remote = peer.remote();
        for round in 0..3_u8 {
            let opening = client.connect(remote, OPTIONS);
            let (connection, ()) = join(opening, async {
                peer.accepts().await;
            })
            .await;
            let mut connection = connection.ok().unwrap();
            assert_eq!(connection.remote(), remote);
            assert!(!peer.hears_one().await.is_syn(), "the handshake's end");
            let (mut writer, mut reader) = connection.halves();
            let mut room = writer.reserve().await.unwrap();
            room.fill(&[round; 5]).unwrap();
            room.send().unwrap();
            let question = peer.hears_one().await;
            assert_eq!(question.text, [round; 5]);
            peer.acknowledges(&question);
            let progress = writer.progress().await.unwrap();
            assert_eq!(
                (progress.octets.get(), progress.delivery),
                (5, Delivery::Going)
            );
            peer.says(b"answer");
            let Said::Text(text) = reader.received().await else {
                panic!("a text came");
            };
            assert_eq!(text.octets(), b"answer");
            drop(text);
            peer.closes();
            assert!(matches!(reader.received().await, Said::Finished));
            // Ours goes on: half closed.
            let mut room = writer.reserve().await.unwrap();
            room.fill(b"more").unwrap();
            room.send().unwrap();
            writer.finish();
            writer.finish();
            let last = peer.hears().await;
            let last = last.last().unwrap();
            assert!(last.is_fin());
            assert_eq!(last.text, b"more");
            peer.acknowledges(last);
            let Said::Ended(end) = reader.received().await else {
                panic!("it ended");
            };
            assert_eq!((end.ending, end.acknowledged.get()), (Ending::Finished, 9));
            // Whoever asks again hears the same, and nothing waits.
            let Said::Ended(again) = reader.received().await else {
                panic!("it stays ended");
            };
            assert_eq!(again, end);
            assert_eq!(writer.reserve().await.err(), Some(Over));
            drop(connection);
            pass(clock, 1).await;
            assert!(!peer.hears().await.iter().any(peer::Seen::is_reset));
        }
    });
}

/// LISTEN to a close by the peer: texts and the end in their order.
#[test]
fn a_server_takes_what_comes() {
    with_seats(async |_, server, peer, clock| {
        for from in [4000, 4001] {
            let (connection, answer) = join(server.accept(), peer.connects(from)).await;
            let mut connection = connection.unwrap();
            assert_eq!(connection.remote().port, from);
            // Who waits has two blocks of window, and the seat six.
            assert_eq!(answer.window(), 2 * SIZE);
            assert_eq!(peer.hears_one().await.window(), 6 * SIZE);
            peer.says(b"one");
            peer.says(b"two");
            peer.closes();
            let (mut writer, mut reader) = connection.halves();
            let mut whole = Vec::new();
            while let Said::Text(text) = reader.received().await {
                whole.extend_from_slice(text.octets());
            }
            assert_eq!(whole, b"onetwo", "and then it finished");
            let mut room = writer.reserve().await.unwrap();
            room.fill(b"answer").unwrap();
            room.send().unwrap();
            let closing = connection.close(clock, REST);
            let (end, ()) = join(closing, async {
                let sent = peer.hears().await;
                peer.acknowledges(sent.iter().find(|seen| seen.is_fin()).unwrap());
            })
            .await;
            let end = end.unwrap();
            assert_eq!((end.ending, end.acknowledged.get()), (Ending::Finished, 6));
            peer.hears().await;
        }
    });
}

/// A client without a connection hears why, and its seat serves again.
#[test]
fn a_connection_that_does_not_open_says_why() {
    with_seats(async |client, _, peer, clock| {
        let nobody = Remote {
            port: 0,
            ..peer.remote()
        };
        assert_eq!(
            client.connect(nobody, OPTIONS).await.err(),
            Some(NotOpened::Refused(ConnectRefused::NotAHost))
        );
        let remote = peer.remote();
        let (refused, ()) = join(client.connect(remote, OPTIONS), async {
            let syn = peer.hears_one().await;
            peer.ours = syn.header.ports.source;
            peer.got = syn.header.sequence.get().wrapping_add(1);
            peer.resets();
        })
        .await;
        let Some(NotOpened::Ended(end)) = refused.err() else {
            panic!("nobody listens there");
        };
        assert_eq!((end.ending, end.acknowledged.get()), (Ending::Refused, 0));
        let before = clock.now();
        let silent = client.connect(remote, OPTIONS).await;
        let Some(NotOpened::Ended(end)) = silent.err() else {
            panic!("nobody answers");
        };
        assert_eq!(end.ending, Ending::TimedOut);
        assert!(clock.now().saturating_duration_since(before) >= Duration::from_secs(180));
        peer.hears().await;
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        assert!(connection.is_ok());
    });
}

/// What the peer said before its reset is flushed (RFC 9293, 3.10.7.4), and
/// both halves hear of the end.
#[test]
fn a_reset_ends_both_halves() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        let (mut writer, mut reader) = connection.halves();
        let mut room = writer.reserve().await.unwrap();
        room.fill(b"late").unwrap();
        let (end, ()) = join(reader.received(), async {
            settle().await;
            peer.resets();
        })
        .await;
        assert!(matches!(
            end,
            Said::Ended(End {
                ending: Ending::Reset,
                acknowledged: oer_protocols_network_core::StreamLength::ZERO
            })
        ));
        // Written after the end: it is nobody's, and its block goes home.
        room.send().unwrap();
        // The one that was granted before, and no more.
        assert!(writer.reserve().await.is_ok());
        assert_eq!(writer.reserve().await.err(), Some(Over));
        assert_eq!(writer.progress().await, Err(Over));
        drop(end);
        drop(connection);
        // Or it asks first how its text fares.
        peer.hears().await;
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        settle().await;
        peer.resets();
        settle().await;
        let (mut writer, _) = connection.halves();
        assert_eq!(writer.progress().await, Err(Over));
        assert_eq!(writer.progress().await, Err(Over));
    });
}

/// SHLD-3: a peer whose text nobody will read is told that it was lost,
/// whether it came before the close or after.
#[test]
fn a_close_over_unread_text_resets_the_peer() {
    for before in [true, false] {
        with_seats(async |client, _, peer, clock| {
            let remote = peer.remote();
            let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
            let connection = connection.ok().unwrap();
            peer.hears().await;
            if before {
                peer.says(b"never read");
                settle().await;
            }
            let (end, ()) = join(connection.close(clock, REST), async {
                if !before {
                    let fin = peer.hears_one().await;
                    peer.acknowledges(&fin);
                    peer.says(b"never read");
                }
            })
            .await;
            assert_eq!(end.unwrap().ending, Ending::Aborted);
            assert!(peer.hears().await.last().unwrap().is_reset());
        });
    }
}

/// The time an application gives its close: our FIN is acknowledged, theirs
/// never comes.
#[test]
fn a_close_waits_as_long_as_it_was_told() {
    with_seats(async |client, _, peer, clock| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let connection = connection.ok().unwrap();
        peer.hears().await;
        let began = clock.now();
        let (end, ()) = join(connection.close(clock, Duration::from_millis(700)), async {
            let fin = peer.hears_one().await;
            peer.acknowledges(&fin);
        })
        .await;
        assert_eq!(end.unwrap().ending, Ending::Aborted);
        let took = clock.now().saturating_duration_since(began);
        assert_eq!(took, Duration::from_millis(700));
        assert!(peer.hears_one().await.is_reset());
    });
}

/// A port is refused for what the application said wrong, with its seats, and
/// is listened on until its last seat goes.
#[test]
fn a_port_is_listened_on_as_long_as_it_has_a_seat() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let [first, second, third] = bench.seats;
        let zero = Listen { port: 0, ..LISTEN };
        let Err(NotListening {
            reason,
            seats: [first],
        }) = bench.service.listen(zero, [first])
        else {
            panic!("port 0 is nobody's");
        };
        assert_eq!(reason, NoListener::Refused(ListenRefused::NotAPort));
        let many = Listen {
            waiting: 3,
            ..LISTEN
        };
        let Err(NotListening {
            reason,
            seats: [first],
        }) = bench.service.listen(many, [first])
        else {
            panic!("the plan has two");
        };
        assert_eq!(reason, NoListener::Waiting);
        let one = Listen {
            waiting: 1,
            ..LISTEN
        };
        let Ok([first, second]) = bench.service.listen(one, [first, second]) else {
            panic!("the port is free");
        };
        // One more would wait than there is memory for.
        let beside = Listen { port: 81, ..LISTEN };
        let Err(NotListening {
            reason,
            seats: [third],
        }) = bench.service.listen(beside, [third])
        else {
            panic!("one and two are three");
        };
        assert_eq!(reason, NoListener::Waiting);
        let again = Listen { port: HTTP, ..one };
        let Err(NotListening {
            reason,
            seats: [third],
        }) = bench.service.listen(again, [third])
        else {
            panic!("the port is taken");
        };
        assert_eq!(reason, NoListener::Refused(ListenRefused::PortInUse));
        let (ended, ()) = drive(bench.service, bench.stop, bench.clock, async {
            let peer = &mut bench.peer;
            peer.knocks(4000).await;
            drop(first);
            peer.knocks(4001).await;
            drop(second);
            settle().await;
            // Nobody listens there.
            peer.streams(Then::More, &[]);
            assert!(peer.hears_one().await.is_reset());
            drop(third);
        });
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}

/// Two seats, each of a listener of its own.
struct EachListens;

impl Plan<2> for EachListens {
    const SEATS: [Share; 2] = [const { Share::new(2, 4, 2).unwrap() }; 2];
    const WAITING: Waiting = Waiting::new(2, 2).unwrap();
    const DATAGRAMS: usize = DATAGRAMS;
}

/// A service has a listener for each of its seats: two of two ports, and who
/// comes to the last of them is served.
#[test]
fn every_seat_may_have_a_listener_of_its_own() {
    with_local_network(|right| {
        let (mut owner, wire, holds) = owner_at(right, LOCAL, OUR_IP);
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
        let kept = Kept::<_, EachListens, 2>::again(owner.pool(), holds).unwrap();
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let (mut service, [first, last]): (Net<'_, _>, _) =
            Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, seats());
        let one = Listen {
            waiting: 1,
            ..LISTEN
        };
        let other = Listen { port: 8080, ..one };
        let Ok([other]) = service.listen(other, [first]) else {
            panic!("the first seat has its listener");
        };
        let Ok([mut server]) = service.listen(one, [last]) else {
            panic!("the last seat has its own");
        };
        let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut peer = Peer::on(wire);
        let (ended, ()) = drive(service, stop, clock, async {
            let (connection, _) = join(server.accept(), peer.connects(4000)).await;
            assert!(connection.is_ok());
            drop(connection);
            drop((other, server));
        });
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}

/// A seat's room and text in hands, a text in each direction in its lanes, and its service: every
/// block is home, whichever of the two goes first.
#[test]
fn a_seat_s_blocks_come_home_whoever_goes_first() {
    for service_first in [true, false] {
        with_local_network(|right| {
            let Bench {
                mut service,
                seats: [seat, second, third],
                mut peer,
                stop,
                clock,
                ..
            } = bench(right);
            let mut client = seat.client();
            let (ended, gone) = (core::cell::Cell::new(false), core::cell::Cell::new(false));
            let waits = async |flag: &core::cell::Cell<bool>| {
                while !flag.get() {
                    yield_now().await;
                }
            };
            let serve = async {
                service.run(clock, &mut ()).await;
                if !service_first {
                    waits(&gone).await;
                }
                let retired = service.retire();
                ended.set(true);
                retired
            };
            let drive = async {
                let remote = peer.remote();
                let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                let mut connection = connection.ok().unwrap();
                let (mut writer, mut reader) = connection.halves();
                peer.says(b"read");
                let Said::Text(text) = reader.received().await else {
                    panic!("a text came");
                };
                peer.says(b"unread");
                settle().await;
                let mut room = writer.reserve().await.unwrap();
                let mut unseen = writer.reserve().await.unwrap();
                unseen.fill(b"never seen").unwrap();
                stop.try_send(()).ok().unwrap();
                unseen.send().unwrap();
                if service_first {
                    waits(&ended).await;
                }
                assert_eq!(
                    text.octets(),
                    b"read",
                    "it is there for as long as it is held"
                );
                drop(text);
                if service_first {
                    // Nobody hears it any more: it is let go, and nothing is refused.
                    room.fill(b"late").unwrap();
                    assert!(room.send().is_ok());
                    while writer.reserve().await.is_ok() {}
                } else {
                    drop(room);
                }
                drop(connection);
                drop((client, second, third));
                gone.set(true);
            };
            let (mut ended, ()) = run_tasks(clock, serve, drive);
            let pool = &mut ended.retired.pool;
            pool.take_home();
            assert_eq!(
                pool.held(Group::streams()),
                0,
                "the service first: {service_first}"
            );
            assert_eq!(pool.free(), POOL);
        });
    }
}

/// A seat that was dropped in a connection is given again, a client's and then a server's, with
/// its share: each of its connections goes as the first one.
#[test]
fn a_dropped_seat_is_given_again() {
    with_local_network(|right| {
        let Bench {
            mut service,
            seats: [seat, _second, _third],
            mut peer,
            clock,
            ..
        } = bench(right);
        let mut seat = Some(seat);
        for round in 0..4_u16 {
            let it = seat.take().unwrap();
            let port = 4000 + round;
            assert!(service.take_seat().is_none(), "each has its application");
            if round % 2 == 0 {
                let mut client = it.client();
                beside(&mut service, clock, async {
                    let remote = peer.remote();
                    let (opened, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                    leaves(opened.ok().unwrap(), &mut peer).await;
                    drop(client);
                    settle().await;
                    // The last of that connection.
                    peer.hears().await;
                });
            } else {
                let Ok([mut server]) = service.listen(LISTEN, [it]) else {
                    panic!("the port is free again: its last listener's seats are gone");
                };
                beside(&mut service, clock, async {
                    let (opened, _) = join(server.accept(), peer.connects(port)).await;
                    leaves(opened.ok().unwrap(), &mut peer).await;
                    drop(server);
                    settle().await;
                    // The last of that connection.
                    peer.hears().await;
                });
            }
            seat = service.take_seat();
            assert!(seat.is_some(), "round {round}");
        }
        let mut pool = service.retire().retired.pool;
        pool.take_home();
        assert_eq!(pool.free(), POOL);
    });
}

/// Run `service` until `client` ends, and leave it to run again.
fn beside<'n, B: Brand + 'n, R>(
    service: &mut Net<'n, B>,
    clock: &VirtualClock,
    client: impl Future<Output = R>,
) -> R {
    use embassy_futures::select::{Either, select};
    let both = async {
        match select(service.run(clock, &mut ()), client).await {
            Either::First(()) => panic!("nobody stopped it"),
            Either::Second(end) => end,
        }
    };
    run_tasks(clock, both, async {}).0
}

/// Leave `connection` where it stands: with a text read, one unread, and all its rooms had.
async fn leaves<'n, B: Brand + 'n>(
    mut connection: crate::Connection<'_, 'n, 'n, B, SIZE, UP, DOWN, READ>,
    peer: &mut Peer,
) {
    let (mut writer, mut reader) = connection.halves();
    peer.says(b"read");
    let Said::Text(text) = reader.received().await else {
        panic!("a text came");
    };
    assert_eq!(text.octets(), b"read");
    peer.says(b"unread");
    // As many as its share has.
    let rooms = [
        writer.reserve().await.unwrap(),
        writer.reserve().await.unwrap(),
    ];
    settle().await;
    drop((text, rooms));
}
