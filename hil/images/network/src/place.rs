//! The network's storage, and its making: all of it lies in one static.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::Eui48;
use oer::network::core::{
    BlockPlace, Brand, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage, Connections,
    Group, Interface, Mtu, NetworkClaim, NoServer, Secret, TcpTerms, claim_with_tcp,
};
use oer::network::ethernet::{FramePort, FrameSource, NoPlace};
use oer::network::runtime::{
    Counters, Counting, Counts, CountsReader, Kept, Listen, MemoryPolicy, Opening, Plan,
    ReadingClock, SeatStorage, Seats, Server, Service, Share, Socket, SocketLanes, StopLane,
    Waiting, down_lane, up_lane,
};
use oer::network::wire::ip::Dscp;
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_time_values::Duration;

/// The console reads what the network writes: what waits longer than this is for nobody.
const AGE: oer::network::core::Age = match oer::network::core::Age::new(Duration::from_secs(5)) {
    Some(age) => age,
    None => panic!("it is some time"),
};
/// The echoes' port, over UDP and over TCP (RFC 862).
pub const ECHO: u16 = 7;
const BEST_EFFORT: Dscp = match Dscp::new(0) {
    Some(dscp) => dscp,
    None => panic!("a code point of six bits"),
};
/// The device's station on the wire: a local one of nobody's.
pub const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);

/// A block holds a frame's packet.
pub const SIZE: usize = 1536;
const DATAGRAMS: usize = 6;
/// The seat's (4 + 4 + 2), one stranger who waits, and the datagrams'.
const POOL: usize = 17;
const NEIGHBORS: usize = 4;
const CREDITS: usize = 4;
const RECEIVED: usize = 4;
const REQUESTS: usize = 8;
const GIVEN: usize = 4;
const WINDOW: usize = 4;
const READ: usize = 2;
const CONNECTIONS: usize = 2;
const UP: usize = up_lane(GIVEN);
const DOWN: usize = down_lane(READ);

const SHARE: Share = match Share::new(GIVEN, WINDOW, READ) {
    Some(share) => share,
    None => panic!("a share has some of each"),
};
const ONE_WAITS: Waiting = match Waiting::new(1, 1) {
    Some(waiting) => waiting,
    None => panic!("one who waits has a window"),
};

/// One seat, a server's, and one stranger who waits for it.
struct Shares;

impl Plan<1> for Shares {
    const SEATS: [Share; 1] = [SHARE];
    const WAITING: Waiting = ONE_WAITS;
    const DATAGRAMS: usize = DATAGRAMS;
}

/// An acknowledgement waits 40 ms at the most, and a pair rests a minute.
const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60)) {
    Ok(terms) => terms,
    Err(_) => panic!("an acknowledgement waits for less than half a second"),
};

const LISTEN: Listen = Listen {
    port: ECHO,
    waiting: 1,
    options: ConnectionOptions {
        dscp: BEST_EFFORT,
        coalesce: Coalesce::Never,
        user_timeout: Duration::from_secs(60),
        closed_window: ClosedWindow::Forever,
    },
};

type Table<B> = Connections<'static, 'static, B, SIZE>;
type Storage<B> =
    ConnectionStorage<'static, 'static, B, SIZE, CONNECTIONS, GIVEN, WINDOW, 8, 2, 2, 1>;
type Lanes<B> = SocketLanes<'static, 'static, B, SIZE, REQUESTS, RECEIVED, CREDITS>;
/// The network's service, over port `P`, counting by clock `C`.
pub type Net<B, P, C> = Service<
    'static,
    'static,
    B,
    SIZE,
    1,
    CREDITS,
    RECEIVED,
    NEIGHBORS,
    POOL,
    REQUESTS,
    RECEIVED,
    P,
    (),
    Counts<'static, C>,
    NoServer,
    &'static mut Table<B>,
    Seats<'static, 'static, B, SIZE, UP, DOWN, READ>,
>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, REQUESTS, RECEIVED, CREDITS>;
pub type Tcp<B> = Server<'static, 'static, B, SIZE, UP, DOWN, READ>;

/// All that the network has. Places alone, so the boot's zeroes are the whole of
/// it, and nothing is moved in.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource<CopyPlace = NoPlace> + 'static,
    C: 'static,
> {
    blocks: [BlockPlace<'static, SIZE>; POOL],
    table: MaybeUninit<Storage<B>>,
    seats: MaybeUninit<SeatStorage<'static, 'static, B, SIZE, 1, UP, DOWN, READ>>,
    lanes: MaybeUninit<Lanes<B>>,
    stop: MaybeUninit<StopLane>,
    counters: MaybeUninit<Counters>,
    service: MaybeUninit<Net<B, P, C>>,
}

/// What the network's users have of it.
pub struct Ends<B: 'static> {
    pub udp: Udp<B>,
    pub tcp: Tcp<B>,
    pub counts: CountsReader<'static>,
}

/// The network, made.
pub struct Made<B: 'static, P: FramePort + FrameSource<CopyPlace = NoPlace> + 'static, C: 'static> {
    /// For its task, once.
    pub service: &'static mut Net<B, P, C>,
    pub ends: Ends<B>,
}

/// A call of the setup was refused. Every number of the network's is compared when
/// it is built; what is left is the order of the calls, which every run shows alike.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotPlaced {
    /// The streams' port.
    Listen,
    /// The datagrams' port.
    Bind,
}

impl NotPlaced {
    /// Its reason, which the image ends by.
    pub fn reason(self) -> Name<32> {
        match self {
            Self::Listen => name!("network-listen"; 32),
            Self::Bind => name!("network-bind"; 32),
        }
    }
}

/// The reason an image ends by once its network ended: nobody stops it, and the image has nothing
/// to do without it.
pub fn ended() -> Name<32> {
    name!("network-stopped"; 32)
}

/// What the DHCP client's transaction numbers and the first sequence numbers
/// begin from. A constant: this wire has one host, which is no stranger.
pub const SEED: u64 = 0x0724_0862;

/// Make the network of `right` in `places`: its service, for its task, and its
/// users' ends. It leases its address by DHCP, asking from `seed` on.
///
/// # Errors
/// [`NotPlaced`].
pub fn network<B: Brand, P: FramePort + FrameSource<CopyPlace = NoPlace>, C: ReadingClock>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, C>,
    port: P,
    clock: C,
    seed: u64,
) -> Result<Made<B, P, C>, NotPlaced> {
    let table = ConnectionStorage::place(&mut places.table);
    let secret = Secret::new([seed, !seed]);
    let ((pool, brand), (tcp, holds)) =
        claim_with_tcp(right, &mut places.blocks, table, TERMS, secret);
    let (kept, pool) = Kept::<_, Shares, 1>::of(pool, holds);
    let interface = Interface::dhcp(STATION, Mtu::ETHERNET, AGE, seed);
    // Nobody stops this network: its image runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let (counts, reader) = places.counters.write(Counters::new()).split(clock);
    reader.switch(Counting::On);
    let (seats, [seat]) = Seats::open(kept, SeatStorage::place(&mut places.seats));
    let service = Service::place(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface,
            port,
            tcp,
            memory: MemoryPolicy::KEEP,
            stop,
            producer: (),
            diagnostics: counts,
            seats,
        },
    );
    let [tcp] = service
        .listen(LISTEN, [seat])
        .map_err(|_| NotPlaced::Listen)?;
    let lanes = SocketLanes::place(&mut places.lanes);
    let udp = service
        .bind(ECHO, BEST_EFFORT, Group::shared(), lanes)
        .map_err(|_| NotPlaced::Bind)?;
    let ends = Ends {
        udp,
        tcp,
        counts: reader,
    };
    Ok(Made { service, ends })
}
