//! An image's two networks: each places its storage under a brand of a right of
//! its own, makes its service there, and gives the application its ends.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer_portable_memory_placement::zeroed::zeroed;
use oer_portable_memory_placement::{Next, Rights, Test};
use oer_protocols_network_core::{Arrival, ImageNetwork, Ipv4, Mtu, PrefixLength};

use super::*;
use crate::{Opening, Service, Watch};

/// A network's service, whose port the image has beside it.
pub type Placed<'n, B> = Service<
    'n,
    'n,
    B,
    SIZE,
    2,
    CREDITS,
    RECEIVED,
    3,
    POOL,
    DEPTH,
    RECEIVED,
    WirePort,
    (),
    (),
    NoServer,
    &'n mut Table<'n, B>,
    Seats<'n, 'n, B, SIZE>,
>;

/// Who the rights of these tests are of.
struct ThisImage;

type Station = ImageNetwork<Test<ThisImage>>;
type Access = ImageNetwork<Next<Test<ThisImage>>>;

type Lanes<B> = SocketLanes<'static, 'static, B, SIZE, DEPTH, RECEIVED, CREDITS>;
type Udp<B> = Socket<'static, 'static, B, SIZE, DEPTH, RECEIVED, CREDITS>;

/// All that one network has, in memory the boot zeroes.
#[derive(Zeroable)]
#[zeroable(bound = "")]
struct Places<B: Brand + 'static> {
    blocks: BlockStorage<'static, SIZE, POOL>,
    table:
        MaybeUninit<ConnectionStorage<'static, 'static, B, SIZE, PLACES, GIVEN, CELLS, 8, 4, 4, 2>>,
    seats: MaybeUninit<Storage<'static, B, SEATS>>,
    lanes: MaybeUninit<Lanes<B>>,
    stop: MaybeUninit<StopLane>,
    watch: MaybeUninit<ConfigurationWatch>,
    service: MaybeUninit<Placed<'static, B>>,
}

/// The boot's zeroes, on the test's heap.
fn places<B: Brand>() -> &'static mut Places<B> {
    Box::leak(Box::new(zeroed()))
}

/// What the application has of a network.
struct Ends<B: 'static> {
    client: OneClient<'static, B>,
    server: OneServer<'static, B>,
    udp: Udp<B>,
    /// A group beside the shared one, which only one test has a socket in.
    light: Group<B>,
    address: Watch<'static>,
    stop: Sender<'static, (), 1>,
}

fn open<B: Brand + 'static>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B>,
    memory: MemoryPolicy,
    address: [u8; 4],
) -> (&'static mut Placed<'static, B>, Ends<B>) {
    let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
    let ((pool, brand), (table, holds)) = claim_with_tcp(
        right,
        &mut places.blocks,
        ConnectionStorage::place(&mut places.table),
        terms,
        Secret::new([3, 5]),
    );
    let (pool, [light]) = pool.groups([DATAGRAMS]);
    let (kept, pool) = Kept::<_, Shares, SEATS>::of(pool, holds);
    let interface = Interface::new(
        Eui48::new(LOCAL),
        Ipv4::new(
            Ipv4Address::new(address),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    );
    let (stop, stopping) = places.stop.write(StopLane::empty()).split();
    let (ends, seats) = Seats::open(kept, SeatStorage::place(&mut places.seats));
    let service = Service::place(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface,
            tcp: table,
            memory,
            turn: crate::LongestTurn::CHAIN,
            stop: stopping,
            producer: (),
            diagnostics: (),
            seats: ends,
        },
    );
    let [client, server, _] = seats;
    let [server] = service.listen(LISTEN, [server]).ok().unwrap();
    let lanes = SocketLanes::place(&mut places.lanes);
    let udp = service.bind(5000, Dscp::default(), Group::shared(), lanes);
    let address = service.watch(places.watch.write(ConfigurationWatch::new()));
    let ends = Ends {
        client: client.client(),
        server,
        udp: udp.ok().unwrap(),
        light,
        address,
        stop,
    };
    (service, ends)
}

/// What an executor asks of a task's future.
fn task<F: Future + 'static>(future: F) -> F {
    future
}

/// The application: an echo over UDP and over TCP, generic over its network.
async fn echo<B: Brand>(ends: Ends<B>) -> usize {
    let Ends {
        client,
        mut server,
        mut udp,
        mut address,
        stop,
        light: _,
    } = ends;
    while address.changed().await.unwrap().ipv4().is_none() {}
    let Ok(Arrival::Datagram(asked)) = udp.receive().await else {
        return 0;
    };
    let answer = udp.send(asked.remote, asked.block).ok();
    let mut echoed = 0;
    if let Ok(mut connection) = server.accept().await {
        let (mut writer, mut reader) = connection.halves();
        while let Said::Text(text) = reader.received().await {
            let mut room = writer.reserve().await.unwrap();
            room.fill(text.octets()).unwrap();
            room.send().unwrap();
            echoed += text.octets().len();
        }
        writer.finish();
    }
    drop((answer, client));
    settle().await;
    stop.try_send(()).ok().unwrap();
    echoed
}

/// As an image would write it: it ends with its network.
async fn echo_for_good<B: Brand>(net: Ends<B>) {
    let Ends {
        mut udp,
        mut server,
        mut address,
        ..
    } = net;
    // The lease, or the end of the network.
    while let Some(now) = address.changed().await
        && now.ipv4().is_none()
    {}

    if let Ok(Arrival::Datagram(asked)) = udp.receive().await {
        let _sent = udp.send(asked.remote, asked.block);
    }
    while let Ok(mut connection) = server.accept().await {
        let (mut writer, mut reader) = connection.halves();
        while let Said::Text(text) = reader.received().await {
            let Ok(mut room) = writer.reserve().await else {
                break;
            };
            if room.fill(text.octets()).is_err() || room.send().is_err() {
                break;
            }
        }
        writer.finish();
    }
}

#[test]
fn an_image_places_two_networks_and_runs_each_beside_its_application() {
    let rights = Rights::<Test<ThisImage>>::of_a_test();
    let (station, rights) = rights.next();
    let (access, _rights) = rights.next();
    let (one, other) = (WirePort::default(), WirePort::default());
    for wire in [&one, &other] {
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    }
    let station: NetworkClaim<Station> = NetworkClaim::of(station);
    let access: NetworkClaim<Access> = NetworkClaim::of(access);
    let (first, ends) = open(station, places(), MemoryPolicy::KEEP, OUR_IP);
    let (second, others) = open(access, places(), MemoryPolicy::KEEP, OUR_IP);
    let mut peer = Peer::on(one.clone());
    let app = task(echo(ends));
    let meets = async {
        one.0
            .borrow_mut()
            .incoming
            .push_back(udp_frame(5000, b"datagram"));
        one.0.borrow_mut().wake();
        settle().await;
        peer.connects(4000).await;
        peer.says(b"stream");
        settle().await;
        peer.closes();
        settle().await;
    };
    let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
    let mut port = one.clone();
    let served = task(async move { first.run(&mut port, clock, &mut ()).await });
    let ((), (echoed, ())) = run_tasks(clock, served, join(app, meets));
    assert_eq!(echoed, 6);
    // The other's are of its own brand, for the same code.
    let mut port = other;
    drop((
        task(async move { second.run(&mut port, clock, &mut ()).await }),
        task(echo_for_good(others)),
    ));
}

/// A service made in its place keeps the memory policy it was opened with: under
/// pressure the oldest queued datagram of the heavier group goes.
#[test]
fn a_placed_service_evicts_as_its_policy_says() {
    let (right, _rights) = Rights::<Test<ThisImage>>::of_a_test().next();
    let right = NetworkClaim::of(right);
    let wire = WirePort::default();
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let policy = MemoryPolicy {
        evict_after: Some(Duration::from_millis(50)),
    };
    let (service, ends) = open(right, places(), policy, OUR_IP);
    let Ends {
        mut udp,
        light,
        stop,
        ..
    } = ends;
    let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
    let mut other = service
        .bind(5001, Dscp::default(), light, lanes)
        .ok()
        .unwrap();
    let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
    let app = async {
        open_port(&wire, Room::Full);
        let (mut sent, mut held) = (Vec::new(), Vec::new());
        for number in 0..DATAGRAMS {
            let mut block = udp.reserve().await.unwrap();
            block.fill(b"queued").unwrap();
            if number < CREDITS {
                udp.credit().await.unwrap();
                sent.push(udp.send(peer(), block).ok().unwrap());
            } else {
                held.push(block);
            }
        }
        let block = other.reserve().await.unwrap();
        drop(block);
        let evicted = result_of(sent.remove(0)).await;
        assert_eq!(
            evicted,
            Sent::Ended(Outcome::Evicted(Eviction::MemoryPressure))
        );
        for block in held {
            drop(block);
        }
        stop.try_send(()).ok().unwrap();
    };
    let ((), ()) = run_tasks(clock, service.run(&mut wire.clone(), clock, &mut ()), app);
}
