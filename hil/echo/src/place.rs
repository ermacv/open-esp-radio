//! The network's storage, and its making: all of it lies in one static.
//!
//! An image says its [`Plan`](oer::network::runtime::Plan) and has the numbers that follow from it
//! ([`Sizes`](oer::network::runtime::Sizes)) as constant parameters of [`Places`]; [`network`] compares the two as it is built.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::core::{
    Age, BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage, Group,
    Interface, KeepAlive, NetworkClaim, PlaceOfBlocks, Secret, Serves, TcpTerms,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{
    Birth, Born, Datagrams, Diagnostics, Listen, LongestTurn, MemoryPolicy, Opening, RoomOf,
    SeatStorage, Server, Service, Socket, SocketLanes, StopLane, Waiting, WithTcp, born,
};
use oer::network::wire::ip::Dscp;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;

/// What waits longer than this is for nobody.
pub const AGE: Age = match Age::new(Duration::from_secs(5)) {
    Some(age) => age,
    None => panic!("it is some time"),
};
/// The echoes' port, over UDP and over TCP (RFC 862).
pub const ECHO: u16 = 7;
const BEST_EFFORT: Dscp = match Dscp::new(0) {
    Some(dscp) => dscp,
    None => panic!("a code point of six bits"),
};
/// The connections: the one seat's, and that of the stranger.
const PLACES: usize = 2;

/// One stranger who waits for the one seat.
pub const ONE_WAITS: Waiting = match Waiting::new(1, 1) {
    Some(waiting) => waiting,
    None => panic!("one who waits has a window"),
};

/// The echo's socket of UDP, which the network has open from its birth.
pub const SOCKET: Datagrams = Datagrams {
    port: ECHO,
    dscp: BEST_EFFORT,
};

/// That of TCP, whose silent peer is asked as `keep_alive` says.
pub const fn listen(keep_alive: KeepAlive) -> Listen {
    Listen {
        port: ECHO,
        waiting: 1,
        options: ConnectionOptions {
            dscp: BEST_EFFORT,
            coalesce: Coalesce::Never,
            user_timeout: Duration::from_secs(60),
            closed_window: ClosedWindow::Forever,
            keep_alive,
        },
    }
}

/// An acknowledgement waits 40 ms at the most, and a pair rests a minute.
const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60)) {
    Ok(terms) => terms,
    Err(_) => panic!("an acknowledgement waits for less than half a second"),
};

/// The network's service, over port `P`, whose diagnostics are `D` and whose DHCP server is `S`.
pub type Net<
    B,
    P,
    D,
    S,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
> = Service<'static, B, SIZE, 1, CREDITS, DATAGRAMS, NEIGHBORS, P, WithTcp, D, (), S>;
/// The server of the echo over TCP.
pub type Tcp<B, const SIZE: usize> = Server<'static, 'static, B, SIZE>;

/// All that the network has. Places alone, so the boot's zeroes are the whole of
/// it, and nothing is moved in.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource + 'static,
    D: 'static,
    S: 'static,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    const POOL: usize,
    const GIVEN: usize,
    const WINDOW: usize,
    const SEGMENTS: usize,
> {
    blocks: BlockStorage<'static, SIZE, POOL>,
    table: ConnectionStorage<'static, 'static, B, SIZE, PLACES, GIVEN, WINDOW, SEGMENTS, 2, 1>,
    seats: MaybeUninit<SeatStorage<'static, 'static, B, SIZE, 1>>,
    lanes: MaybeUninit<SocketLanes<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>>,
    stop: MaybeUninit<StopLane>,
    service: RoomOf<Net<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS>>,
}

/// What the network's users have of it.
pub struct Ends<B: 'static, const SIZE: usize, const CREDITS: usize, const DATAGRAMS: usize> {
    pub udp: Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>,
    pub tcp: Tcp<B, SIZE>,
}

/// The network, made.
pub struct Made<
    B: 'static,
    P: FramePort + FrameSource + 'static,
    D: 'static,
    S: 'static,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
> {
    /// For its task, once.
    pub service: Occupied<'static, Net<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS>>,
    pub ends: Ends<B, SIZE, CREDITS, DATAGRAMS>,
}

/// Make the network of `right` in `places`, by the plan `W`: its service, for its task, and its
/// users' ends. Its port is lent to its run. It is `interface` there, and its first sequence numbers
/// begin from `seed`.
/// Every number of it is compared as this builds, so nothing of it is refused.
pub fn network<
    W: Birth<1>,
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    D: Diagnostics,
    S: Serves,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    const POOL: usize,
    const GIVEN: usize,
    const WINDOW: usize,
    const SEGMENTS: usize,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<
        B,
        P,
        D,
        S,
        SIZE,
        CREDITS,
        DATAGRAMS,
        NEIGHBORS,
        POOL,
        GIVEN,
        WINDOW,
        SEGMENTS,
    >,
    interface: Interface<S>,
    seed: u64,
    diagnostics: D,
) -> Made<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS> {
    let table = &mut places.table;
    let secret = Secret::new([seed, !seed]);
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, W, SIZE, 1> = born(right, &mut places.blocks, table, TERMS, secret);
    // Nobody stops this network: its image runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let (seats, [server]) = seats.open(SeatStorage::place(&mut places.seats));
    let lanes = SocketLanes::place(&mut places.lanes);
    let (service, udp) = Service::place_with::<W, 1>(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface,
            tcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop,
            producer: (),
            diagnostics,
            seats,
        },
        Group::shared(),
        lanes,
    );
    let ends = Ends { udp, tcp: server };
    Made { service, ends }
}
