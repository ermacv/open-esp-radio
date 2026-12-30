//! The network's storage, and its making: all of it lies in one static.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::Eui48;
use oer::network::core::{
    BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage, Connections,
    CopyPlaces, Group, Interface, KeepAlive, Mtu, NetworkClaim, NoServer, PlaceOfBlocks, Secret,
    TcpTerms,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{
    Birth, Born, Datagrams, Listen, LongestTurn, MemoryPolicy, Opening, Plan, SeatStorage, Seats,
    Server, Service, Share, Socket, SocketLanes, StopLane, Waiting, born,
};
use oer::network::wire::ip::Dscp;
use oer_portable_time_values::Duration;

/// What waits longer than this is for nobody.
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

/// A block holds a frame's packet.
pub const SIZE: usize = 1500;
/// The blocks that the port has to copy into.
pub const COPIES: usize = 4;
/// Two of the radio's longest chains: one on the air and one that is written meanwhile. Sixteen at the least: with
/// eight, which leave five for the commands and three ahead, a chain of four went half as fast (15.6 Mbit/s for 32.5).
pub(crate) const DATAGRAMS: usize = if CHAIN > 8 { 2 * CHAIN } else { 16 };
include!(concat!(env!("OUT_DIR"), "/chain.rs"));
/// Of their blocks, those that the socket holds ready as it sends; the others are out with its credits. **Both together
/// are no more than its datagrams**, however fast it sends.
pub(crate) const AHEAD: usize = DATAGRAMS / 8 * 3;
/// Beyond them the pool has blocks for a whole chain that comes meanwhile.
const COMES: usize = CHAIN;
/// The seat's, one stranger who waits, the datagrams', what comes, and those that the port copies into.
const POOL: usize = GIVEN + WINDOW + READ + 1 + DATAGRAMS + COMES + COPIES;
const NEIGHBORS: usize = 4;
pub(crate) const CREDITS: usize = DATAGRAMS - AHEAD;
const RECEIVED: usize = DATAGRAMS;
/// A command for each credit, one that asks for blocks and the socket's end.
const REQUESTS: usize = CREDITS + 2;
/// What a stream has under way each way, in texts: sixteen, 23 KiB, by which one that comes back at 30 Mbit/s bears a
/// round trip of 6 ms. Four beside a radio of short chains, whose image is to be small.
const GIVEN: usize = if CHAIN > 8 { 16 } else { 4 };
const WINDOW: usize = GIVEN;
const READ: usize = 2;
const SEGMENTS: usize = 2 * GIVEN;
const CONNECTIONS: usize = 2;

const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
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
    const DATAGRAMS: usize = DATAGRAMS + COMES;
}

/// An acknowledgement waits 40 ms at the most, and a pair rests a minute.
const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60)) {
    Ok(terms) => terms,
    Err(_) => panic!("an acknowledgement waits for less than half a second"),
};

/// The echoes' two ports, which the network has open from its birth.
impl Birth<1> for Shares {
    const LISTEN: Listen = Listen {
        port: ECHO,
        waiting: 1,
        options: ConnectionOptions {
            dscp: BEST_EFFORT,
            coalesce: Coalesce::Never,
            user_timeout: Duration::from_secs(60),
            closed_window: ClosedWindow::Forever,
            keep_alive: KeepAlive::Never,
        },
    };
    const SOCKET: Datagrams = Datagrams {
        port: ECHO,
        dscp: BEST_EFFORT,
    };
}

type Table<B> = Connections<'static, 'static, B, SIZE>;
type Storage<B> =
    ConnectionStorage<'static, 'static, B, SIZE, CONNECTIONS, GIVEN, WINDOW, SEGMENTS, 2, 2, 1>;
type Lanes<B> = SocketLanes<'static, 'static, B, SIZE, REQUESTS, RECEIVED, CREDITS>;
/// The network's service, over port `P`.
pub type Net<B, P> = Service<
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
    (),
    NoServer,
    &'static mut Table<B>,
    Seats<'static, 'static, B, SIZE>,
>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, REQUESTS, RECEIVED, CREDITS>;
pub type Tcp<B> = Server<'static, 'static, B, SIZE>;

/// All that the network has. Places alone, so the boot's zeroes are the whole of
/// it, and nothing is moved in.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>> + 'static,
> {
    blocks: BlockStorage<'static, SIZE, POOL>,
    table: MaybeUninit<Storage<B>>,
    seats: MaybeUninit<SeatStorage<'static, 'static, B, SIZE, 1>>,
    lanes: MaybeUninit<Lanes<B>>,
    stop: MaybeUninit<StopLane>,
    service: MaybeUninit<Net<B, P>>,
}

/// What the network's users have of it.
pub struct Ends<B: 'static> {
    pub udp: Udp<B>,
    pub tcp: Tcp<B>,
}

/// The network, made.
pub struct Made<
    B: 'static,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>> + 'static,
> {
    /// For its task, once.
    pub service: &'static mut Net<B, P>,
    pub ends: Ends<B>,
}

/// Make the network of `right` in `places`: its service, for its task, and its
/// users' ends. Its port is lent to its run. It is `own` there and leases its
/// address by DHCP; its transaction numbers and its first sequence numbers
/// begin from `seed`.
/// Every number of it is compared as this builds, so nothing of it is refused.
pub fn network<B: Brand, P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P>,
    (own, seed): (Eui48, u64),
    turn: LongestTurn,
) -> Made<B, P> {
    let table = ConnectionStorage::place(&mut places.table);
    let secret = Secret::new([seed, !seed]);
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, Shares, SIZE, POOL, 1> =
        born(right, &mut places.blocks, table, TERMS, secret);
    let interface = Interface::dhcp(own, Mtu::ETHERNET, AGE, seed);
    // Nobody stops this network: its image runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let (seats, [server]) = seats.open(SeatStorage::place(&mut places.seats));
    let lanes = SocketLanes::place(&mut places.lanes);
    let (service, udp) = Service::place_with::<Shares, 1>(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface,
            tcp,
            memory: MemoryPolicy::KEEP,
            turn,
            stop,
            producer: (),
            diagnostics: (),
            seats,
        },
        Group::shared(),
        lanes,
    );
    service.copy_into(Group::shared(), PLACES);
    let ends = Ends { udp, tcp: server };
    Made { service, ends }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block is out with each command and each is held that may be, and the port and the server have theirs.
    #[test]
    fn a_sender_leaves_a_whole_chain_s_blocks_to_what_comes() {
        let server = GIVEN + WINDOW + READ + 1;
        let left = POOL - (CREDITS + AHEAD) - COPIES - server;
        assert!(left >= CHAIN, "{left} of {POOL}");
    }
}
