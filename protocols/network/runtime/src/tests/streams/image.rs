//! An image's two networks: each places its storage in a static under a brand of
//! its own, makes its service there, and gives the application its ends.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_protocols_network_core::{Arrival, First, ImageNetwork, ImageNetworks, Next};

use super::*;
use crate::{Opening, Watch};

type Station = ImageNetwork<First>;
type Access = ImageNetwork<Next<First>>;

type Lanes<B> = SocketLanes<'static, 'static, B, SIZE, DEPTH, RECEIVED, CREDITS>;
type Udp<B> = Socket<'static, 'static, B, SIZE, DEPTH, RECEIVED, CREDITS>;

/// All that one network has.
struct Places<B: Brand + 'static> {
    blocks: [BlockPlace<'static, SIZE>; POOL],
    table:
        MaybeUninit<ConnectionStorage<'static, 'static, B, SIZE, PLACES, GIVEN, CELLS, 8, 4, 4, 2>>,
    seats: MaybeUninit<Storage<'static, B, SEATS>>,
    lanes: MaybeUninit<Lanes<B>>,
    stop: MaybeUninit<StopLane>,
    watch: MaybeUninit<ConfigurationWatch>,
    service: MaybeUninit<Net<'static, B>>,
}

type Place<B> = ZeroedStatic<MaybeUninit<Places<B>>>;

static STATION: Place<Station> = ZeroedStatic::new();
static ACCESS: Place<Access> = ZeroedStatic::new();
/// What the application has of a network.
struct Ends<B: 'static> {
    client: OneClient<'static, B>,
    server: OneServer<'static, B>,
    udp: Udp<B>,
    address: Watch<'static>,
    stop: Sender<'static, (), 1>,
}

fn open<B: Brand + 'static>(
    right: NetworkClaim<B>,
    place: &'static mut MaybeUninit<Places<B>>,
    address: [u8; 4],
    wire: &WirePort,
) -> (&'static mut Net<'static, B>, Ends<B>) {
    let places = place.write(Places {
        blocks: [const { BlockPlace::new() }; POOL],
        table: MaybeUninit::uninit(),
        seats: MaybeUninit::uninit(),
        lanes: MaybeUninit::uninit(),
        stop: MaybeUninit::uninit(),
        watch: MaybeUninit::uninit(),
        service: MaybeUninit::uninit(),
    });
    let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
    let ((mut pool, brand), (table, holds)) = claim_with_tcp(
        right,
        &mut places.blocks,
        ConnectionStorage::place(&mut places.table),
        terms,
        Secret::new([3, 5]),
    );
    let kept = Kept::<_, Shares, SEATS>::of(&mut pool, holds).unwrap();
    let interface = Interface::new(Eui48::new(LOCAL), Ipv4Address::new(address), 24, None, 1500);
    let (stop, stopping) = places.stop.write(StopLane::empty()).split();
    let (ends, seats) = Seats::open(kept, SeatStorage::place(&mut places.seats));
    let service = Service::place(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface: interface.unwrap(),
            port: wire.clone(),
            tcp: table,
            memory: MemoryPolicy::KEEP,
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
    let rights = ImageNetworks::of_a_test();
    let (station, rights) = rights.next();
    let (access, _rights) = rights.next();
    let (one, other) = (WirePort::default(), WirePort::default());
    for wire in [&one, &other] {
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    }
    let (first, ends) = open(station, STATION.take(), OUR_IP, &one);
    let (second, others) = open(access, ACCESS.take(), OUR_IP, &other);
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
    let served = task(async move { first.run(clock, &mut ()).await });
    let (cause, (echoed, ())) = run_tasks(clock, served, join(app, meets));
    assert_eq!((cause, echoed), (EndCause::Stopped, 6));
    // The other's are of its own brand, for the same code.
    drop((
        task(async move { second.run(clock, &mut ()).await }),
        task(echo_for_good(others)),
    ));
}
