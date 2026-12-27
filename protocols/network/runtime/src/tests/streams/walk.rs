//! Applications that do anything in any order, over two of our services: every
//! octet comes in its order, no block is lost, an end stays what it was, and
//! nobody waits for a wake that does not come.

use super::*;
use embassy_futures::join::{join, join_array, join3};
use embassy_futures::select::{Either, select};

struct Walk(u64);

impl Walk {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % u64::try_from(bound).unwrap()) as usize
    }
}

/// What the runs met, so that a walk that meets nothing is seen.
#[derive(Debug, Default)]
struct Met {
    opened: usize,
    octets: usize,
    dropped: usize,
    ended: usize,
}

fn octet(at: usize) -> u8 {
    (at as u8).wrapping_mul(37) ^ (at >> 8) as u8
}

type One<'s, 'n, B> = Connection<'s, 'n, 'n, B, SIZE, UP, DOWN, READ>;

/// `wait`, dropped after `millis`.
async fn within<T>(
    clock: &VirtualClock,
    met: &RefCell<Met>,
    millis: usize,
    wait: impl Future<Output = T>,
) -> Option<T> {
    match select(wait, pass(clock, millis as u64)).await {
        Either::First(value) => Some(value),
        Either::Second(()) => {
            met.borrow_mut().dropped += 1;
            None
        }
    }
}

/// Anything an application may do with a connection, then its end.
async fn talks<B>(
    mut connection: One<'_, '_, B>,
    walk: &mut Walk,
    clock: &VirtualClock,
    met: &RefCell<Met>,
) {
    met.borrow_mut().opened += 1;
    let mut known = None;
    {
        let (mut writer, mut reader) = connection.halves();
        let (mut rooms, mut texts) = (Vec::new(), Vec::new());
        let (mut wrote, mut read) = (0, 0);
        for _ in 0..walk.below(40) {
            let millis = 1 + walk.below(4);
            match walk.below(9) {
                0 | 1 => {
                    if let Some(Ok(room)) = within(clock, met, millis, writer.reserve()).await {
                        rooms.push(room);
                    }
                }
                2..=4 => match within(clock, met, millis, reader.received()).await {
                    Some(Said::Text(text)) => {
                        for &heard in text.octets() {
                            assert_eq!(heard, octet(read));
                            read += 1;
                        }
                        met.borrow_mut().octets += text.octets().len();
                        texts.push(text);
                    }
                    Some(Said::Ended(end)) => {
                        assert!(known.is_none_or(|known| known == end));
                        assert!(end.acknowledged.get() <= wrote as u64);
                        known = Some(end);
                    }
                    Some(Said::Gone) => panic!("the service runs"),
                    Some(Said::Finished) | None => {}
                },
                5 | 6 if !rooms.is_empty() => {
                    let mut room = rooms.swap_remove(walk.below(rooms.len()));
                    let length = 1 + walk.below(SIZE);
                    for (place, at) in room.space()[..length].iter_mut().zip(wrote..) {
                        *place = octet(at);
                    }
                    room.set_length(length).unwrap();
                    match room.send() {
                        Ok(()) => wrote += length,
                        Err(back) => assert_eq!(back.reason, Unsendable::Over),
                    }
                }
                7 if !texts.is_empty() => {
                    texts.swap_remove(walk.below(texts.len()));
                }
                8 => match walk.below(8) {
                    0 => writer.finish(),
                    1 => drop(rooms.pop()),
                    _ => {
                        let progress = within(clock, met, millis, writer.progress()).await;
                        if let Some(Ok(progress)) = progress {
                            assert!(progress.octets.get() <= wrote as u64);
                        }
                    }
                },
                _ => {}
            }
        }
    }
    match walk.below(4) {
        0 => drop(connection),
        1 => {
            let patience = Duration::from_millis(500);
            let _dropped = within(clock, met, 2, connection.close(clock, patience)).await;
        }
        _ => {
            let end = connection.close(clock, Duration::from_millis(20)).await;
            assert!(known.is_none_or(|known| known == end.unwrap()));
            met.borrow_mut().ended += 1;
        }
    }
}

async fn opens<'n, B: 'n>(
    mut client: OneClient<'n, B>,
    remote: Remote,
    mut walk: Walk,
    clock: &VirtualClock,
    met: &RefCell<Met>,
) {
    for _ in 0..5 {
        let millis = if walk.below(4) == 0 { 1 } else { 5000 };
        let opened = within(clock, met, millis, client.connect(remote, OPTIONS)).await;
        if let Some(Ok(connection)) = opened {
            talks(connection, &mut walk, clock, met).await;
        }
    }
}

async fn serves<'n, B: 'n>(
    mut server: OneServer<'n, B>,
    mut walk: Walk,
    clock: &VirtualClock,
    met: &RefCell<Met>,
) {
    for _ in 0..8 {
        let millis = if walk.below(4) == 0 { 1 } else { 5000 };
        let accepted = within(clock, met, millis, server.accept()).await;
        if let Some(Ok(connection)) = accepted {
            talks(connection, &mut walk, clock, met).await;
        }
    }
}

/// What `from` sent since `taken`, into `to`.
fn carry(from: &WirePort, taken: &mut usize, to: &WirePort) -> bool {
    let frames = from.0.borrow().sent[*taken..].to_vec();
    if frames.is_empty() {
        return false;
    }
    *taken += frames.len();
    let mut line = to.0.borrow_mut();
    line.incoming.extend(frames);
    line.wake();
    true
}

fn side<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
    station: [u8; 6],
    address: [u8; 4],
) -> (
    Net<'n, B>,
    [OneSeat<'n, B>; SEATS],
    WirePort,
    Sender<'n, (), 1>,
) {
    let (mut owner, wire, holds) = owner_at(right, station, address);
    let kept = Kept::<_, Shares, SEATS>::again(owner.pool(), holds).unwrap();
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let (service, seats) =
        Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, seats());
    (service, seats, wire, stop)
}

fn walk(seed: u64, met: &RefCell<Met>) {
    with_local_network(|first| {
        with_local_network(|second| {
            let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
            let (mut ours, seats, our_wire, stop_ours) = side(first, LOCAL, OUR_IP);
            let clients = seats.map(Seat::client);
            let (mut theirs, seats, their_wire, stop_theirs) = side(second, PEER, PEER_IP);
            let Ok(servers) = theirs.listen(LISTEN, seats) else {
                panic!("the port is free");
            };
            let remote = Remote {
                address: Ipv4Address::new(PEER_IP),
                port: HTTP,
            };
            let mut seeds = Walk(seed);
            let done = std::cell::Cell::new(false);
            let applications = async {
                let clients = clients.map(|client| {
                    let walk = Walk(seeds.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                    seeds.below(2);
                    opens(client, remote, walk, clock, met)
                });
                let servers = servers.map(|server| {
                    let walk = Walk(seeds.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                    seeds.below(2);
                    serves(server, walk, clock, met)
                });
                join(join_array(clients), join_array(servers)).await;
                settle().await;
                done.set(true);
                stop_ours.try_send(()).ok().unwrap();
                stop_theirs.try_send(()).ok().unwrap();
            };
            // The air wakes with the clock: a millisecond each way.
            let air = async {
                let (mut from_ours, mut from_theirs) = (0, 0);
                while !done.get() {
                    carry(&our_wire, &mut from_ours, &their_wire);
                    carry(&their_wire, &mut from_theirs, &our_wire);
                    pass(clock, 1).await;
                }
            };
            let networks = async {
                join(ours.run(clock, &mut ()), theirs.run(clock, &mut ())).await;
            };
            run_tasks(clock, networks, join(applications, air));
            let (ours, theirs) = (ours.retire(), theirs.retire());
            assert_eq!(ours.retired.pool.free(), POOL, "seed {seed}");
            assert_eq!(theirs.retired.pool.free(), POOL, "seed {seed}");
        });
    });
}

#[test]
fn any_order_of_calls_loses_nothing() {
    let met = RefCell::new(Met::default());
    for seed in 1..=40 {
        walk(seed * 7919, &met);
    }
    let met = met.into_inner();
    assert!(met.opened > 400, "{met:?}");
    assert!(met.octets > 40_000, "{met:?}");
    assert!(met.dropped > 1000 && met.ended > 100, "{met:?}");
}

/// A client on one network and a server on another, served by one task: each
/// brand has its own seats, and the same code.
#[test]
fn two_networks_in_one_task_have_a_connection_each() {
    with_local_network(|first| {
        with_local_network(|second| {
            let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
            let (mut station, seats, station_wire, stop_station) = side(first, LOCAL, OUR_IP);
            let [out, ..] = seats;
            let (mut access, seats, access_wire, stop_access) = side(second, LOCAL, OUR_IP);
            let [inside, ..] = seats;
            let Ok([mut server]) = access.listen(LISTEN, [inside]) else {
                panic!("the port is free");
            };
            for wire in [&station_wire, &access_wire] {
                wire.0.borrow_mut().switches.on(WireSwitch::Answers);
            }
            let mut client = out.client();
            let networks = async {
                join(station.run(clock, &mut ()), access.run(clock, &mut ())).await;
            };
            // What a guest asks inside is asked outside, and answered so.
            let application = async {
                let (mut guest, mut host) = (Peer::on(access_wire), Peer::on(station_wire));
                let (inner, _) = join(server.accept(), guest.connects(4000)).await;
                let mut inner = inner.unwrap();
                let remote = host.remote();
                let (outer, _) = join(client.connect(remote, OPTIONS), host.accepts()).await;
                let mut outer = outer.ok().unwrap();
                let (mut to_guest, mut from_guest) = inner.halves();
                let (mut to_host, mut from_host) = outer.halves();
                let relay = async {
                    let Said::Text(question) = from_guest.received().await else {
                        panic!("a text came");
                    };
                    let mut room = to_host.reserve().await.unwrap();
                    room.fill(question.octets()).unwrap();
                    room.send().unwrap();
                    let Said::Text(answer) = from_host.received().await else {
                        panic!("a text came");
                    };
                    let mut room = to_guest.reserve().await.unwrap();
                    room.fill(answer.octets()).unwrap();
                    room.send().unwrap();
                };
                let ends = async {
                    host.hears().await;
                    guest.says(b"question");
                    let asked = host.hears().await.pop().unwrap();
                    assert_eq!(asked.text, b"question");
                    host.acknowledges(&asked);
                    host.says(b"answer");
                    let answered = guest.hears().await;
                    assert!(answered.iter().any(|seen| seen.text == b"answer"));
                };
                join3(relay, ends, async {}).await;
                stop_station.try_send(()).ok().unwrap();
                stop_access.try_send(()).ok().unwrap();
            };
            run_tasks(clock, networks, application);
        });
    });
}
