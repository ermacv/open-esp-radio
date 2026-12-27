//! TCP seats over a service: an application's calls against a peer by hand,
//! whose every segment the test says.

mod again;
mod ends;
mod image;
mod memory;
pub mod peer;
mod waits;
mod walk;

use super::*;
use crate::{
    Client, Connection, Kept, Listen, NoListener, NotListening, NotOpened, Over, Plan, Said, Seat,
    SeatStorage, Seats, Server, ServiceGone, Share, Unsendable, Waiting, down_lane, up_lane,
};
use embassy_futures::join::join;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Duration;
use oer_protocols_network_core::PrefixLength;
use oer_protocols_network_core::{
    ClosedWindow, Coalesce, ConnectRefused, ConnectionOptions, ConnectionStorage, Connections,
    Delivery, End, Ending, Ipv4, KeepAlive, ListenRefused, Mtu, NoServer, Secret, TcpTerms,
    claim_with_tcp,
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

pub type Table<'n, B> = Connections<'n, 'n, B, SIZE>;
pub type Storage<'n, B, const SEATS: usize> = SeatStorage<'n, 'n, B, SIZE, SEATS, UP, DOWN, READ>;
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
    Seats<'n, 'n, B, SIZE, UP, DOWN, READ>,
>;

pub const OPTIONS: ConnectionOptions = ConnectionOptions {
    dscp: Dscp::new(0).unwrap(),
    coalesce: Coalesce::Never,
    user_timeout: PATIENCE,
    closed_window: ClosedWindow::Forever,
    keep_alive: KeepAlive::Never,
};

pub const LISTEN: Listen = Listen {
    port: HTTP,
    waiting: 2,
    options: OPTIONS,
};

pub type OneOwner<'n, B> = NetworkOwner<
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
>;

/// A service with seats, and the peer it talks to.
pub struct Bench<'n, B> {
    pub service: Net<'n, B>,
    pub seats: [OneSeat<'n, B>; SEATS],
    pub peer: Peer,
    pub stop: Sender<'n, (), 1>,
    pub clock: &'static VirtualClock,
}

pub fn owner_at<'n, B: Brand + 'n, W: Plan<SEATS>, const SEATS: usize>(
    right: NetworkClaim<B>,
    station: [u8; 6],
    address: [u8; 4],
) -> (OneOwner<'n, B>, WirePort, Kept<B, W, SEATS>) {
    let (owner, wire, kept, []) = grouped_owner_at(right, station, address, []);
    (owner, wire, kept)
}

/// What [`grouped_owner_at`] gives.
type GroupedOwner<'n, B, W, const SEATS: usize, const NAMED: usize> = (
    OneOwner<'n, B>,
    WirePort,
    Kept<B, W, SEATS>,
    [Group<B>; NAMED],
);

/// [`owner_at`], with a group of its pool for each of `limits`.
pub fn grouped_owner_at<
    'n,
    B: Brand + 'n,
    W: Plan<SEATS>,
    const SEATS: usize,
    const NAMED: usize,
>(
    right: NetworkClaim<B>,
    station: [u8; 6],
    address: [u8; 4],
    limits: [usize; NAMED],
) -> GroupedOwner<'n, B, W, SEATS, NAMED> {
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, POOL>::uninit()));
    let wire = WirePort::default();
    let interface = Interface::new(
        Eui48::new(station),
        Ipv4::new(
            Ipv4Address::new(address),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    );
    let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
    let storage: &'n mut ConnectionStorage<'n, 'n, B, SIZE, PLACES, GIVEN, CELLS, 8, 4, 4, 2> =
        ConnectionStorage::place(Box::leak(Box::new_uninit()));
    let ((pool, brand), (table, holds)) =
        claim_with_tcp(right, memory, storage, terms, Secret::new([3, 5]));
    let (pool, groups) = pool.groups(limits);
    let (kept, pool) = Kept::of(pool, holds);
    let owner = NetworkOwner::with_tcp(brand, interface, pool, wire.clone(), table);
    (owner, wire, kept, groups)
}

pub fn seats<'n, B: 'n, const SEATS: usize>() -> &'n mut Storage<'n, B, SEATS> {
    SeatStorage::place(Box::leak(Box::new_uninit()))
}

pub fn bench<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Bench<'n, B> {
    let (owner, wire, kept) = owner_at::<_, Shares, SEATS>(right, LOCAL, OUR_IP);
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let (service, seats) =
        Service::with_streams(owner, MemoryPolicy::KEEP, stopping, kept, seats());
    Bench {
        service,
        seats,
        peer: Peer::on(wire),
        stop,
        clock: Box::leak(Box::new(VirtualClock::new())),
    }
}

/// Run `client` beside the service until it ends, then stop and end the service.
pub fn drive<'n, B: Brand + 'n, R>(
    mut service: Net<'n, B>,
    stop: Sender<'n, (), 1>,
    clock: &'static VirtualClock,
    client: impl Future<Output = R>,
) -> (Net<'n, B>, R) {
    let result = drive_once(&mut service, &stop, clock, client);
    (service.ended(), result)
}

/// One run of `service` with `client` beside it, which its end stops.
pub fn drive_once<'n, B: Brand + 'n, R>(
    service: &mut Net<'n, B>,
    stop: &Sender<'n, (), 1>,
    clock: &'static VirtualClock,
    client: impl Future<Output = R>,
) -> R {
    let client = async {
        let result = client.await;
        settle().await;
        stop.try_send(()).ok().unwrap();
        result
    };
    run_tasks(clock, service.run(clock, &mut ()), client).1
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
        let (mut ended, ()) = drive(bench.service, bench.stop, clock, async {
            client(&mut opener, &mut server, &mut peer, clock).await;
            drop((opener, server, third));
        });
        ended.pool().take_home();
        assert_eq!(ended.pool().free(), POOL, "every block is home");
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
