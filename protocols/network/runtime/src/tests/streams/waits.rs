//! What a dropped wait and a dropped owner leave.

use super::*;
use embassy_futures::select::{Either, select};

/// `wait`, dropped after `millis` if it did not end.
async fn within<T>(clock: &VirtualClock, millis: u64, wait: impl Future<Output = T>) -> Option<T> {
    match select(wait, pass(clock, millis)).await {
        Either::First(value) => Some(value),
        Either::Second(()) => None,
    }
}

/// A dropped `connect` drops what it began: an opening without a word (RFC
/// 9293, 3.10.5), and its seat opens the next.
#[test]
fn a_dropped_connect_is_a_dropped_connection() {
    with_seats(async |client, _, peer, clock| {
        let remote = peer.remote();
        assert!(
            within(clock, 5, client.connect(remote, OPTIONS))
                .await
                .is_none()
        );
        let late = peer.hears_one().await;
        assert!(late.is_syn());
        // The peer answers what nobody waits for.
        peer.answers(&late);
        assert!(peer.hears_one().await.is_reset());
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        assert!(connection.is_ok());
    });
}

/// A dropped `accept` still asks: who comes waits in the seat, and what it
/// says.
#[test]
fn a_dropped_accept_keeps_who_comes() {
    with_seats(async |_, server, peer, clock| {
        assert!(within(clock, 5, server.accept()).await.is_none());
        peer.connects(4000).await;
        peer.says(b"first");
        settle().await;
        let mut connection = server.accept().await.unwrap();
        assert_eq!(connection.remote().port, 4000);
        let (_, mut reader) = connection.halves();
        assert!(matches!(reader.received().await, Said::Text(text) if text.octets() == b"first"));
        peer.hears().await;
        drop(connection);
        assert!(peer.hears_one().await.is_reset());
        // And one that nobody takes ends with the seat: `with_seats` drops it.
        assert!(within(clock, 5, server.accept()).await.is_none());
        peer.connects(4001).await;
        settle().await;
    });
}

/// Who came while no seat asked is given in its order, and its end with it.
#[test]
fn who_came_before_the_asking_is_taken_first() {
    with_seats(async |_, server, peer, _| {
        peer.connects(4000).await;
        peer.says(b"and gone");
        settle().await;
        peer.connects(4001).await;
        for from in [4000, 4001] {
            let connection = server.accept().await.unwrap();
            assert_eq!(connection.remote().port, from);
        }
    });
}

/// The seats of a port are served in the order they asked, and one that is
/// dropped as it asks resets who had come for it.
#[test]
fn the_seat_that_asked_first_is_served_first() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let [first, second, third] = bench.seats;
        let Ok([mut first, mut second]) = bench.service.listen(LISTEN, [first, second]) else {
            panic!("the port is free");
        };
        let (peer, clock) = (&mut bench.peer, bench.clock);
        let (mut ended, ()) = drive(bench.service, bench.stop, clock, async {
            let asks = async {
                let two = async {
                    // The second is the first to ask.
                    let one = second.accept().await.unwrap();
                    assert_eq!(one.remote().port, 4000);
                };
                let one = async {
                    settle().await;
                    let one = first.accept().await.unwrap();
                    assert_eq!(one.remote().port, 4001);
                };
                join(two, one).await;
            };
            let comes = async {
                settle().await;
                settle().await;
                peer.connects(4000).await;
                peer.connects(4001).await;
            };
            join(asks, comes).await;
            peer.hears().await;
            // The same asks again, and is dropped with who came.
            assert!(within(clock, 5, first.accept()).await.is_none());
            peer.connects(4002).await;
            peer.hears().await;
            drop(first);
            assert!(peer.hears_one().await.is_reset());
            drop((second, third));
        });
        assert_eq!(ended.pool().free(), POOL);
    });
}

/// However often a word is said before the service hears it, it is one: the
/// lane keeps its slots, and the seat serves again. An answer asked for in one
/// connection is not waited for in the next.
#[test]
fn a_word_said_often_is_one() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        for _ in 0..3 {
            let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
            let mut connection = connection.ok().unwrap();
            peer.hears().await;
            let (mut writer, _) = connection.halves();
            assert_eq!(writer.progress().await.unwrap().octets.get(), 0);
            for _ in 0..24 {
                assert!(poll_once(pin!(writer.progress())).await.is_none());
            }
            for _ in 0..24 {
                writer.finish();
            }
            drop(connection);
            peer.hears().await;
        }
    });
}

/// A connection is asked for in the same breath as the last one was left, with text of that one
/// unsent and unread: the peer of the first hears its reset, and nothing of it is in the second.
#[test]
fn a_connection_begins_in_the_breath_that_left_the_last() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        peer.says(b"unread");
        settle().await;
        let _acknowledged = peer.looks();
        let (mut writer, _) = connection.halves();
        let mut room = writer.reserve().await.unwrap();
        room.fill(b"unsent").unwrap();
        room.send().ok().unwrap();
        writer.finish();
        drop(connection);
        let again = async {
            let mut connection = client.connect(remote, OPTIONS).await.ok().unwrap();
            let (mut writer, mut reader) = connection.halves();
            assert_eq!(writer.progress().await.unwrap().octets.get(), 0);
            assert!(poll_once(pin!(reader.received())).await.is_none());
        };
        let accepts = async {
            let mut seen = peer.hears().await;
            let syn = seen.pop().unwrap();
            assert!(
                syn.is_syn() && seen.iter().all(|seen| seen.is_reset()),
                "{seen:?}"
            );
            assert_eq!(seen.len(), 1);
            peer.answers(&syn);
        };
        join(again, accepts).await;
    });
}

/// Frames without end keep no seat waiting for its turn.
#[test]
fn a_flood_of_frames_does_not_hold_a_seat_up() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        // Its station is known from here on.
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        drop(connection);
        peer.hears().await;
        let flood = async {
            for _ in 0..400 {
                peer.wire
                    .0
                    .borrow_mut()
                    .incoming
                    .push_back(udp_frame(9, b"noise"));
            }
            peer.wire.0.borrow_mut().wake();
            for _ in 0..12 {
                yield_now().await;
            }
            let syn = peer.looks().pop().expect("its SYN went");
            assert!(peer.wire.0.borrow().incoming.len() > 100);
            peer.answers(&syn);
        };
        let opens = async {
            // The flood has begun.
            for _ in 0..4 {
                yield_now().await;
            }
            client.connect(remote, OPTIONS).await.is_ok()
        };
        let (opened, ()) = join(opens, flood).await;
        assert!(opened);
    });
}

/// `reserve`, `received` and `progress` lose nothing when they are dropped.
#[test]
fn a_dropped_wait_of_a_half_loses_nothing() {
    with_seats(async |client, _, peer, clock| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        let (mut writer, mut reader) = connection.halves();
        // Its two blocks, and no third until the peer has one.
        for text in [b"one", b"two"] {
            let mut room = writer.reserve().await.unwrap();
            room.fill(text).unwrap();
            room.send().unwrap();
        }
        let sent = peer.hears().await;
        assert!(within(clock, 5, writer.reserve()).await.is_none());
        peer.acknowledges(sent.last().unwrap());
        settle().await;
        let first = writer.reserve().await.unwrap();
        let second = writer.reserve().await.unwrap();
        assert!(within(clock, 5, writer.reserve()).await.is_none());
        drop(first);
        let third = within(clock, 5, writer.reserve()).await;
        assert!(third.is_some(), "one that was dropped is granted again");
        drop((second, third));
        assert!(within(clock, 5, reader.received()).await.is_none());
        peer.says(b"answer");
        settle().await;
        assert!(matches!(reader.received().await, Said::Text(text) if text.octets() == b"answer"));
        // Dropped before the service had a turn: the answer is the next's.
        {
            let mut asking = pin!(writer.progress());
            let polled = poll_once(asking.as_mut()).await;
            assert!(polled.is_none());
        }
        assert_eq!(writer.progress().await.unwrap().octets.get(), 6);
        assert_eq!(writer.progress().await.unwrap().octets.get(), 6);
    });
}

async fn poll_once<F: Future>(mut future: core::pin::Pin<&mut F>) -> Option<F::Output> {
    core::future::poll_fn(|cx| {
        Poll::Ready(match future.as_mut().poll(cx) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => None,
        })
    })
    .await
}

/// A dropped `close` drops the connection, whose FIN has gone.
#[test]
fn a_dropped_close_resets() {
    with_seats(async |client, _, peer, clock| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let connection = connection.ok().unwrap();
        peer.hears().await;
        assert!(
            within(clock, 5, connection.close(clock, REST))
                .await
                .is_none()
        );
        let sent = peer.hears().await;
        assert!(sent.first().unwrap().is_fin() && sent.last().unwrap().is_reset());
    });
}

/// A room says why it does not go, and stays its writer's.
#[test]
fn a_room_goes_with_something_in_it_and_before_the_end() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        peer.hears().await;
        let (mut writer, _) = connection.halves();
        let refused = writer.reserve().await.unwrap().send().err().unwrap();
        assert_eq!(refused.reason, Unsendable::Empty);
        let mut room = refused.room;
        assert!(room.fill(&[0; SIZE + 1]).is_err() && room.set_length(SIZE + 1).is_err());
        room.space()[..4].copy_from_slice(b"text");
        room.set_length(4).unwrap();
        let mut second = writer.reserve().await.unwrap();
        second.fill(b"late").unwrap();
        room.send().unwrap();
        writer.finish();
        assert_eq!(second.send().err().unwrap().reason, Unsendable::Over);
        assert_eq!(writer.reserve().await.err(), Some(Over));
        let sent = peer.hears_one().await;
        assert!(sent.is_fin() && sent.text == b"text");
        // The count is still to be asked for.
        peer.acknowledges(&sent);
        assert_eq!(writer.progress().await.unwrap().octets.get(), 4);
    });
}

/// Where a connection is when its service ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum At {
    /// Its seat never asked.
    Rests,
    /// An `accept` waits.
    Accepts,
    /// A SYN of ours is not answered.
    Opens,
    /// Its text is not acknowledged, and the peer's is not read.
    Talks,
    /// The peer closed, and all it said was read.
    HalfClosed,
    /// Both ends came, and the reader has not heard so.
    Ended,
    /// The same, with a text it did not read.
    EndedUnread,
    /// The seat left it, and the service has not heard so.
    Left,
}

const EVERY: [At; 8] = [
    At::Rests,
    At::Accepts,
    At::Opens,
    At::Talks,
    At::HalfClosed,
    At::Ended,
    At::EndedUnread,
    At::Left,
];

/// How a service ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ends {
    Retired,
    Dropped,
}

/// A service that ends, by its owner's word or without one, ends every wait
/// of its seats, whatever they were at. A retired one says each connection's
/// end with its count, brings every block home, and its pool serves again; a
/// dropped one says it is gone, and no count.
#[test]
fn a_service_ends_with_a_connection_in_every_state() {
    for ends in [Ends::Retired, Ends::Dropped] {
        for at in EVERY {
            with_local_network(|right| ends_at(right, ends, at));
        }
    }
}

fn ends_at<'n, B: Brand + 'n>(right: NetworkClaim<B>, ends: Ends, at: At) {
    let mut bench = bench(right);
    let [first, second, third] = bench.seats;
    let Ok([mut server]) = bench.service.listen(LISTEN, [second]) else {
        panic!("the port is free");
    };
    let mut client = first.client();
    let (mut service, peer, clock) = (bench.service, &mut bench.peer, bench.clock);
    let stop = &bench.stop;
    let remote = peer.remote();
    let gone = std::cell::Cell::new(false);
    let bye = async || {
        stop.try_send(()).ok().unwrap();
        while !gone.get() {
            yield_now().await;
        }
    };
    let drive = async {
        match at {
            At::Rests => {
                bye().await;
                assert_eq!(
                    client.connect(remote, OPTIONS).await.err(),
                    Some(NotOpened::Gone)
                );
                assert_eq!(server.accept().await.err(), Some(ServiceGone));
            }
            At::Accepts => {
                let (gone, ()) = join(server.accept(), async {
                    settle().await;
                    bye().await;
                })
                .await;
                assert_eq!(gone.err(), Some(ServiceGone));
                assert_eq!(server.accept().await.err(), Some(ServiceGone));
            }
            At::Opens => {
                let (refused, ()) = join(client.connect(remote, OPTIONS), async {
                    peer.hears_one().await;
                    bye().await;
                })
                .await;
                match (ends, refused.err()) {
                    (Ends::Retired, Some(NotOpened::Ended(end))) => {
                        assert_eq!(end.ending, Ending::Retired);
                    }
                    (Ends::Dropped, Some(NotOpened::Gone)) => {}
                    (_, other) => panic!("{at:?}, {ends:?}: {other:?}"),
                }
            }
            At::Left => {
                let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                drop(connection.ok().unwrap());
                bye().await;
                assert_eq!(
                    client.connect(remote, OPTIONS).await.err(),
                    Some(NotOpened::Gone)
                );
            }
            At::Talks | At::HalfClosed | At::Ended | At::EndedUnread => {
                let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                let mut connection = connection.ok().unwrap();
                let (mut writer, mut reader) = connection.halves();
                let mut room = writer.reserve().await.unwrap();
                room.fill(b"seven o").unwrap();
                room.send().unwrap();
                let sent = peer.hears().await;
                peer.acknowledges(sent.last().unwrap());
                settle().await;
                let mut kept = None;
                let mut said = Vec::new();
                let mut expected = Ending::Retired;
                match at {
                    At::Talks => {
                        let mut room = writer.reserve().await.unwrap();
                        room.fill(b"unheard").unwrap();
                        room.send().unwrap();
                        kept = writer.reserve().await.ok();
                        assert!(kept.is_some());
                        for text in [b"a", b"b", b"c", b"d"] {
                            peer.says(text);
                            settle().await;
                        }
                    }
                    At::HalfClosed => {
                        peer.closes();
                        assert!(matches!(reader.received().await, Said::Finished));
                    }
                    At::Ended | At::EndedUnread => {
                        writer.finish();
                        let fin = peer.hears().await;
                        peer.acknowledges(fin.iter().find(|seen| seen.is_fin()).unwrap());
                        if at == At::EndedUnread {
                            // More than its lane takes.
                            for text in [b"a", b"b", b"c"] {
                                peer.says(text);
                                settle().await;
                            }
                        } else {
                            expected = Ending::Finished;
                        }
                        peer.closes();
                        settle().await;
                    }
                    At::Rests | At::Accepts | At::Opens | At::Left => unreachable!("seen above"),
                }
                bye().await;
                // What was in its lane is read first, whoever ended.
                let mut awaited = Awaited::new("end of the connection");
                let last = loop {
                    awaited.turn();
                    match reader.received().await {
                        Said::Text(text) => said.extend_from_slice(text.octets()),
                        Said::Finished => {}
                        other => break other,
                    }
                };
                match (at, last) {
                    // It ended before its service did, and was told.
                    (At::Ended, Said::Ended(end)) => {
                        assert_eq!((end.ending, end.acknowledged.get()), (expected, 7));
                    }
                    (_, Said::Ended(end)) if ends == Ends::Retired => {
                        assert_eq!((end.ending, end.acknowledged.get()), (expected, 7));
                    }
                    (_, Said::Gone) if ends == Ends::Dropped => {}
                    _ => panic!("{at:?}, {ends:?}"),
                }
                match at {
                    At::Talks | At::EndedUnread => assert_eq!(said, b"ab", "its lane's two"),
                    _ => assert_eq!(said, b""),
                }
                // What was granted before is given first.
                let mut granted = 0;
                while writer.reserve().await.is_ok() {
                    granted += 1;
                }
                assert!(granted <= 2);
                assert_eq!(writer.progress().await, Err(Over));
                drop((kept, writer, reader));
                let closed = connection.close(clock, REST).await;
                match (at, ends) {
                    (At::Ended, _) | (_, Ends::Retired) => {
                        assert_eq!(closed.unwrap().ending, expected);
                    }
                    _ => assert_eq!(closed, Err(ServiceGone)),
                }
                assert_eq!(
                    client.connect(remote, OPTIONS).await.err(),
                    Some(NotOpened::Gone)
                );
            }
        }
        drop((client, server, third));
    };
    let serve = async {
        service.run(clock, &mut ()).await;
        let ended = match ends {
            Ends::Retired => Some(service.ended()),
            Ends::Dropped => {
                drop(service);
                None
            }
        };
        gone.set(true);
        ended
    };
    let (ended, ()) = run_tasks(clock, serve, drive);
    let Some(mut ended) = ended else {
        return;
    };
    ended.pool().take_home();
    assert_eq!(ended.pool().free(), POOL, "{at:?}: every block is home");
}
