//! Each seat has its own numbers of blocks, and nobody takes another's.

use super::*;
use crate::NoSeats;
use oer_protocols_network_core::NoConnections;
use oer_protocols_network_core::{Ipv4, Mtu, PrefixLength};

/// How many rooms a connection has at once: its seat's, whatever the peer or
/// a neighbor does; and how much window a peer hears of.
#[test]
fn each_seat_has_its_own_numbers() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let (peer, clock) = (&mut bench.peer, bench.clock);
        let (ended, ()) = drive(bench.service, bench.stop, clock, async {
            let shares = [(2, 4), (4, 6), (1, 1)];
            let mut clients = bench.seats.map(Seat::client);
            let mut open = Vec::new();
            for (client, (given, window)) in clients.iter_mut().zip(shares) {
                peer.port += 1;
                let remote = peer.remote();
                let (connection, syn) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                assert_eq!(syn.window(), window * SIZE);
                let mut connection = connection.ok().unwrap();
                peer.hears().await;
                {
                    let (mut writer, _) = connection.halves();
                    let mut rooms = Vec::new();
                    for _ in 0..given {
                        rooms.push(writer.reserve().await.unwrap());
                    }
                    settle().await;
                    let mut one_more = pin!(writer.reserve());
                    let mut cx = Context::from_waker(Waker::noop());
                    assert!(one_more.as_mut().poll(&mut cx).is_pending());
                }
                open.push(connection);
            }
            drop(open);
            settle().await;
            drop(clients);
        });
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}

/// An application that never reads stops its own peer, whose window closes at
/// its seat's number; another's connection and the datagrams go on, though the
/// peer fills whatever it is let. Then it reads, and hears every octet.
#[test]
fn a_slow_reader_stops_its_own_peer_alone() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let socket = storage_of(&mut bench.service);
        let (peer, clock) = (&mut bench.peer, bench.clock);
        let (ended, ()) = drive(bench.service, bench.stop, clock, async {
            let [slow, quick, third] = bench.seats;
            let (mut slow, mut quick) = (slow.client(), quick.client());
            let remote = peer.remote();
            let (one, _) = join(slow.connect(remote, OPTIONS), peer.accepts()).await;
            let mut one = one.ok().unwrap();
            // Its lane's two texts, and four blocks of window.
            let mut said = Vec::new();
            for number in 0..12_u8 {
                let last = peer.hears().await.pop();
                let text = [number; SIZE];
                let room = last.map_or(SIZE, |seen| {
                    let edge = seen.header.acknowledgement.unwrap().get();
                    edge.wrapping_add(u32::try_from(seen.window()).unwrap())
                        .wrapping_sub(peer.next) as usize
                });
                if room < SIZE {
                    break;
                }
                peer.says(&text);
                said.extend_from_slice(&text);
                pass(clock, 40).await;
            }
            assert_eq!(said.len(), 6 * SIZE);
            // The peer sends past its window: nothing more is taken.
            let kept = (peer.next, peer.ours, peer.got);
            peer.says(&[0xEE; SIZE]);
            peer.next = kept.0;
            // Datagrams have what is theirs, and no block of the streams.
            let mut taken = Vec::new();
            let mut socket = socket;
            for _ in 0..DATAGRAMS {
                taken.push(socket.reserve().await.unwrap());
            }
            {
                let mut one_more = pin!(socket.reserve());
                settle().await;
                let mut cx = Context::from_waker(Waker::noop());
                assert!(one_more.as_mut().poll(&mut cx).is_pending());
            }
            // Another connection has all of its own.
            peer.hears().await;
            peer.port = 81;
            let remote = peer.remote();
            let (two, _) = join(quick.connect(remote, OPTIONS), peer.accepts()).await;
            let mut two = two.ok().unwrap();
            {
                let (mut writer, mut reader) = two.halves();
                let mut rooms = Vec::new();
                for _ in 0..4 {
                    rooms.push(writer.reserve().await.unwrap());
                }
                for number in 0..9_u8 {
                    peer.says(&[number; SIZE]);
                    let Said::Text(text) = reader.received().await else {
                        panic!("a text came");
                    };
                    assert_eq!(text.octets(), [number; SIZE]);
                }
            }
            drop(two);
            for block in taken {
                socket.release(block).ok().unwrap();
            }
            drop(socket);
            // The slow one reads at last.
            peer.hears().await;
            (peer.next, peer.ours, peer.got) = kept;
            peer.port = HTTP;
            let (_, mut reader) = one.halves();
            let mut whole = Vec::new();
            while whole.len() < said.len() {
                let Said::Text(text) = reader.received().await else {
                    panic!("a text came");
                };
                whole.extend_from_slice(text.octets());
            }
            assert_eq!(whole, said);
            let told = peer.hears().await.pop().unwrap();
            assert_eq!(told.window(), 4 * SIZE);
            drop(one);
            drop((slow, quick, third));
        });
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}

fn storage_of<'n, B: Brand + 'n>(
    service: &mut Net<'n, B>,
) -> Socket<'n, 'n, B, SIZE, DEPTH, RECEIVED, CREDITS> {
    service
        .bind(
            5000,
            Dscp::default(),
            Group::shared(),
            SocketLanes::place(Box::leak(Box::new_uninit())),
        )
        .ok()
        .unwrap()
}

/// With its texts all in its hands, a reader still hears of the end, as no
/// text comes before it.
#[test]
fn an_end_needs_no_block() {
    with_seats(async |client, _, peer, _| {
        let remote = peer.remote();
        let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
        let mut connection = connection.ok().unwrap();
        let (_, mut reader) = connection.halves();
        let mut held = Vec::new();
        for text in [b"one", b"two"] {
            peer.says(text);
            let Said::Text(text) = reader.received().await else {
                panic!("a text came");
            };
            held.push(text);
        }
        peer.closes();
        assert!(matches!(reader.received().await, Said::Finished));
        peer.resets();
        assert!(matches!(
            reader.received().await,
            Said::Ended(End {
                ending: Ending::Reset,
                ..
            })
        ));
        assert_eq!(held[0].octets(), b"one");
    });
}

/// The next service with streams waits for the blocks an application still
/// has: it comes to be once the last is dropped.
#[test]
fn the_next_service_waits_for_the_blocks_of_the_last() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let (peer, clock, holds) = (&mut bench.peer, bench.clock, bench.holds);
        let [first, second, third] = bench.seats;
        let mut client = first.client();
        let remote = peer.remote();
        let (mut ended, connection) = {
            let opens = async {
                let (connection, _) = join(client.connect(remote, OPTIONS), peer.accepts()).await;
                connection.ok().unwrap()
            };
            drive(bench.service, bench.stop, clock, opens)
        };
        assert_eq!(
            Kept::<_, Shares, SEATS>::again(&mut ended.retired.pool, holds).err(),
            Some(BlocksOut)
        );
        // Without streams nothing is kept: the rest is anybody's.
        assert_eq!(
            ended.retired.pool.free_for(Group::shared()),
            ended.retired.pool.free()
        );
        let ((), ()) = run_tasks(clock, ended.serve_streams(), async {
            settle().await;
            drop(connection);
        });
        drop((client, second, third));
        ended.collect();
        let mut pool = ended.retired.pool;
        let kept = Kept::<_, Shares, SEATS>::again(&mut pool, holds).unwrap();
        let wire = WirePort::default();
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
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
        let owner = NetworkOwner::with_tcp(
            ended.retired.brand,
            interface,
            pool,
            wire.clone(),
            ended.retired.tcp,
        );
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let (service, seats) =
            Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, seats());
        let mut peer = Peer::on(wire);
        let (ended, ()) = drive(service, stop, clock, async {
            let mut clients = seats.map(Seat::client);
            let (connection, _) =
                join(clients[0].connect(peer.remote(), OPTIONS), peer.accepts()).await;
            assert!(connection.is_ok());
        });
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}

/// Memory pressure among the datagrams: what is free and kept for the streams
/// helps no socket, so the oldest queued datagram of the heavier group goes.
#[test]
fn blocks_kept_for_the_streams_relieve_no_pressure() {
    with_local_network(|right| {
        let (mut owner, wire, holds) = owner_at(right, LOCAL, OUR_IP);
        let kept = Kept::<_, Shares, SEATS>::again(owner.pool(), holds).unwrap();
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let policy = MemoryPolicy {
            evict_after: Some(Duration::from_millis(50)),
        };
        let (mut service, seats): (Net<'_, _>, _) =
            Service::with_streams(owner, policy, stopping, kept, seats());
        let (heavy, light) = (
            service.group(DATAGRAMS).unwrap(),
            service.group(DATAGRAMS).unwrap(),
        );
        let [mut one, mut two] = [(5000, heavy), (5001, light)].map(|(port, group)| {
            let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
            service
                .bind(port, Dscp::default(), group, lanes)
                .ok()
                .unwrap()
        });
        let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let (_, ()) = drive(service, stop, clock, async {
            open_port(&wire, Room::Full);
            let mut sent = Vec::new();
            let mut held = Vec::new();
            for number in 0..DATAGRAMS {
                let mut block = one.reserve().await.unwrap();
                block.fill(b"queued").unwrap();
                if number < CREDITS {
                    one.credit().await.unwrap();
                    sent.push(one.send(peer(), block).ok().unwrap());
                } else {
                    held.push(block);
                }
            }
            let block = two.reserve().await.unwrap();
            two.release(block).ok().unwrap();
            let evicted = result_of(sent.remove(0)).await;
            assert_eq!(
                evicted,
                Sent::Ended(Outcome::Evicted(Eviction::MemoryPressure))
            );
            for block in held {
                one.release(block).ok().unwrap();
            }
            drop((seats, one, two));
        });
    });
}

/// A network without connections is of the type of one that has them: its
/// storage is the least there is, it keeps no block and hands out no seat, a
/// stranger's segment is reset, and its datagrams go as ever.
#[test]
fn a_network_without_connections_is_of_the_same_type() {
    with_local_network(|right| {
        let memory = Box::leak(Box::new([const { BlockPlace::<SIZE>::uninit() }; POOL]));
        let wire = WirePort::default();
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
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
        let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
        let storage: &mut NoConnections<'_, '_, _, SIZE> =
            NoConnections::place(Box::leak(Box::new_uninit()));
        let ((pool, brand), (table, holds)) =
            claim_with_tcp(right, memory, storage, terms, Secret::new([3, 5]));
        let (kept, pool) = Kept::<_, NoSeats, 0>::of(pool, holds);
        assert_eq!(pool.free_for(Group::shared()), POOL);
        let owner = NetworkOwner::with_tcp(brand, interface, pool, wire.clone(), table);
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let (mut service, []): (Net<'_, _>, _) =
            Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, seats());
        let mut socket = storage_of(&mut service);
        let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let (ended, ()) = drive(service, stop, clock, async {
            // Nobody is there for a stranger, and he is told.
            let mut guest = Peer::on(wire);
            guest.port = 4000;
            guest.streams(Then::More, &[]);
            assert!(guest.hears_one().await.is_reset());
            let mut block = socket.reserve().await.unwrap();
            block.fill(b"on").unwrap();
            socket.credit().await.unwrap();
            let sent = socket.send(peer(), block).ok().unwrap();
            assert_eq!(result_of(sent).await, Sent::Ended(Outcome::Accepted));
            drop(socket);
        });
        assert!(ended.seats.is_empty());
        assert_eq!(ended.retired.pool.free(), POOL);
    });
}
