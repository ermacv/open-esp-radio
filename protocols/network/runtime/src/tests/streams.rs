//! TCP seats over a service: an application's calls against a peer by hand,
//! whose every segment the test says.

mod ends;
mod memory;
mod peer;
mod waits;
mod walk;

use super::*;
use crate::{
    Client, Connection, Kept, Listen, NoListener, NotListening, NotOpened, Over, Plan, Said, Seat,
    Seats, Server, ServiceGone, Share, StreamLanes, Unsendable, Waiting, down_lane, up_lane,
};
use embassy_futures::join::join;
use oer_portable_clock::{Clock, Timer};
use oer_portable_time::Duration;
use oer_protocols_network_core::{
    BlocksOut, ClosedWindow, Coalesce, ConnectRefused, ConnectionOptions, Connections, Delivery,
    End, Ending, ListenRefused, NoServer, Secret, TcpTerms,
};
use oer_protocols_network_wire::tcp::Then;
use peer::Peer;

pub const SIZE: usize = 256;
pub const SEATS: usize = 3;
pub const PLACES: usize = 5;
/// The most any seat has.
pub const GIVEN: usize = 4;
pub const CELLS: usize = 6;
pub const READ: usize = 3;
pub const UP: usize = up_lane(GIVEN);
pub const DOWN: usize = down_lane(READ);
pub const DATAGRAMS: usize = 4;
/// The seats' (2 + 4 + 2), (4 + 6 + 3) and (1 + 1 + 1), the window of who
/// waits where it is more, and two who wait with two each.
pub const KEPT: usize = 8 + 13 + 4 + 4;
pub const POOL: usize = KEPT + DATAGRAMS;
pub const HTTP: u16 = 80;
pub const REST: Duration = Duration::from_secs(60);
pub const PATIENCE: Duration = Duration::from_secs(100);

/// Three seats of three kinds.
pub struct Shares;

impl Plan<SEATS> for Shares {
    const SEATS: [Share; SEATS] = [
        Share::new(2, 4, 2).unwrap(),
        Share::new(4, 6, 3).unwrap(),
        Share::new(1, 1, 1).unwrap(),
    ];
    const WAITING: Waiting = Waiting::new(2, 2).unwrap();
    const DATAGRAMS: usize = DATAGRAMS;
}

pub type Table<'n, B> = Connections<'n, B, SIZE, PLACES, GIVEN, CELLS, 4, 4, 2>;
pub type Lanes<'n, B> = StreamLanes<'n, 'n, B, SIZE, UP, DOWN, READ>;
pub type OneSeat<'n, B> = Seat<'n, 'n, B, SIZE, UP, DOWN, READ>;
pub type OneClient<'n, B> = Client<'n, 'n, B, SIZE, UP, DOWN, READ>;
pub type OneServer<'n, B> = Server<'n, 'n, B, SIZE, UP, DOWN, READ>;
pub type Net<'n, B> = Service<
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
    Seats<'n, 'n, B, SIZE, SEATS, UP, DOWN, READ>,
>;
pub type NetEnded<'n, B> = Ended<
    'n,
    'n,
    B,
    SIZE,
    2,
    CREDITS,
    POOL,
    DEPTH,
    RECEIVED,
    WirePort,
    (),
    (),
    NoServer,
    &'n mut Table<'n, B>,
    [Option<crate::LateSeat<'n, 'n, B, SIZE, UP, DOWN, READ>>; SEATS],
>;

pub const OPTIONS: ConnectionOptions = ConnectionOptions {
    dscp: Dscp::new(0).unwrap(),
    coalesce: Coalesce::Never,
    user_timeout: PATIENCE,
    closed_window: ClosedWindow::Forever,
};

pub const LISTEN: Listen = Listen {
    port: HTTP,
    waiting: 2,
    options: OPTIONS,
};

/// A service with seats, and the peer it talks to.
pub struct Bench<'n, B> {
    pub service: Net<'n, B>,
    pub seats: [OneSeat<'n, B>; SEATS],
    pub peer: Peer,
    pub stop: WakingSpscSender<'n, (), 1>,
    pub clock: &'static VirtualClock,
}

pub fn owner_at<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
    station: [u8; 6],
    address: [u8; 4],
) -> (
    NetworkOwner<
        'n,
        B,
        SIZE,
        2,
        CREDITS,
        RECEIVED,
        3,
        POOL,
        WirePort,
        (),
        NoServer,
        &'n mut Table<'n, B>,
    >,
    WirePort,
) {
    let memory = Box::leak(Box::new([const { BlockPlace::<SIZE>::new() }; POOL]));
    let (pool, brand) = claim(right, memory);
    let wire = WirePort::default();
    let interface = Interface::new(
        Eui48::new(station),
        Ipv4Address::new(address),
        24,
        None,
        1500,
    )
    .unwrap();
    let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
    let table: &'n mut Table<'n, B> =
        Box::leak(Box::new(Connections::new(terms, Secret::new([3, 5]))));
    let owner = NetworkOwner::with_tcp(brand, interface, pool, wire.clone(), table);
    (owner, wire)
}

pub fn lanes<'n, B: 'n>() -> [&'n mut Lanes<'n, B>; SEATS] {
    core::array::from_fn(|_| &mut *Box::leak(Box::new(StreamLanes::new())))
}

pub fn bench<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Bench<'n, B> {
    let (mut owner, wire) = owner_at(right, LOCAL, OUR_IP);
    let kept = Kept::<B, Shares, SEATS>::of(owner.pool()).unwrap();
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let (stop, stopping) = Box::leak(Box::new(StopLane::new())).split();
    let (service, seats) =
        Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, lanes());
    Bench {
        service,
        seats,
        peer: Peer::on(wire),
        stop,
        clock: Box::leak(Box::new(VirtualClock::new())),
    }
}

/// Run `client` beside the service until it ends, then stop the service.
pub fn drive<'n, B: Brand + 'n, R>(
    mut service: Net<'n, B>,
    stop: WakingSpscSender<'n, (), 1>,
    clock: &'static VirtualClock,
    client: impl Future<Output = R>,
) -> (NetEnded<'n, B>, R) {
    let client = async {
        let result = client.await;
        settle().await;
        stop.try_send(()).ok().unwrap();
        result
    };
    let serve = async {
        service.run(clock, &mut ()).await;
        service.retire()
    };
    run_tasks(clock, serve, client)
}

/// Run `client` with the first two seats made a client's and a server's: every
/// block is home at the end.
pub fn with_seats(
    client: impl for<'n, 'b> AsyncFnOnce(
        &mut OneClient<'n, oer_protocols_network_core::LocalNetwork<'b>>,
        &mut OneServer<'n, oer_protocols_network_core::LocalNetwork<'b>>,
        &mut Peer,
        &'static VirtualClock,
    ),
) {
    with_local_network(|right| {
        let mut bench = bench(right);
        let [first, second, third] = bench.seats;
        let Ok([mut server]) = bench.service.listen(LISTEN, [second]) else {
            panic!("the port is free");
        };
        let mut opener = first.client();
        let (mut peer, clock) = (bench.peer, bench.clock);
        let (ended, ()) = drive(bench.service, bench.stop, clock, async {
            client(&mut opener, &mut server, &mut peer, clock).await;
            drop((opener, server, third));
        });
        assert_eq!(ended.retired.pool.free(), POOL, "every block is home");
        assert!(ended.seats.iter().all(Option::is_none));
    });
}

/// Wait `millis` of the test's time.
pub async fn pass(clock: &VirtualClock, millis: u64) {
    clock
        .wait_until(
            clock
                .now()
                .saturating_add(Duration::from_millis(u32::try_from(millis).unwrap())),
        )
        .await;
}
