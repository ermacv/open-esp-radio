//! The network's storage, and its making: all of it lies in one static.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::Eui48;
use oer::network::core::{
    Asking, BlockStorage, Brand, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage,
    CopyPlaces, Group, Interface, KeepAlive, Mtu, NetworkClaim, PlaceOfBlocks, Secret, TcpTerms,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{
    Birth, Born, Datagrams, Listen, LongestTurn, MemoryPolicy, Opening, Plan, RoomOf, SeatStorage,
    Server, Service, Share, Sizes, Socket, SocketLanes, StopLane, Waiting, WithTcp, born,
};
use oer::network::wire::ip::Dscp;
use oer_portable_memory_placement::Occupied;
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
const NEIGHBORS: usize = 4;
pub(crate) const CREDITS: usize = DATAGRAMS - AHEAD;
/// What a stream has under way to its peer, in texts: a chain and a half, 70 KiB, so that some are left to write while a chain
/// is on the air. On one hart it sends 44 Mbit/s so, and 39 with one chain, 32: that one waits for the air behind each chain that
/// has them all, and sends the rest in short ones, whose segments cost more.
const SENT: usize = if CHAIN > 8 { CHAIN / 2 * 3 } else { 4 };
/// What its peer has under way to it, in texts: 32, 47 KiB. On one hart it receives 34 with 16 and 40 with 32. Four beside a
/// radio of short chains, whose image is to be small.
const WINDOW: usize = if CHAIN > 8 { 32 } else { 4 };
/// The texts that its reader has at once: as many as a turn of the network reads. The window that a reading frees is told
/// each turn, and that is a frame of its own: with two for the reader two of three segments had one, and one hart received
/// 13 Mbit/s.
const READ: usize = if CHAIN > 8 { 8 } else { 2 };

const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const SHARE: Share = match Share::new(SENT, WINDOW, READ) {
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
    /// The socket's, a whole chain that comes meanwhile, and those that the port copies into.
    const DATAGRAMS: usize = DATAGRAMS + CHAIN + COPIES;
}

/// An acknowledgement waits 40 ms at the most, and a pair rests a minute.
const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60)) {
    Ok(terms) => terms,
    Err(_) => panic!("an acknowledgement waits for less than half a second"),
};

/// A silent peer is asked after 10 s, again each 5 s, and is gone 5 s behind the third question: 25 s, well before
/// [`IDLE`](crate::echo::IDLE).
const ASKS: KeepAlive = match Asking::new(Duration::from_secs(10), Duration::from_secs(5), 3) {
    Some(asking) => KeepAlive::Asks(asking),
    None => panic!("a peer is asked twice at least"),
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
            keep_alive: ASKS,
        },
    };
    const SOCKET: Datagrams = Datagrams {
        port: ECHO,
        dscp: BEST_EFFORT,
    };
}

type Storage<B> = ConnectionStorage<
    'static,
    'static,
    B,
    SIZE,
    { Shares::PLACES },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
    2,
    1,
>;
type Lanes<B> = SocketLanes<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
/// The network's service, over port `P`.
pub type Net<B, P> = Service<'static, B, SIZE, 1, CREDITS, DATAGRAMS, NEIGHBORS, P, WithTcp>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
pub type Tcp<B> = Server<'static, 'static, B, SIZE>;

/// All that the network has. Places alone, so the boot's zeroes are the whole of
/// it, and nothing is moved in.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>> + 'static,
> {
    blocks: BlockStorage<'static, SIZE, { Shares::POOL }>,
    table: Storage<B>,
    seats: MaybeUninit<SeatStorage<'static, 'static, B, SIZE, 1>>,
    lanes: MaybeUninit<Lanes<B>>,
    stop: MaybeUninit<StopLane>,
    service: RoomOf<Net<B, P>>,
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
    pub service: Occupied<'static, Net<B, P>>,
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
) -> Made<B, P> {
    let table = &mut places.table;
    let secret = Secret::new([seed, !seed]);
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, Shares, SIZE, 1> = born(right, &mut places.blocks, table, TERMS, secret);
    let interface = Interface::dhcp(own, Mtu::ETHERNET, AGE, seed);
    // Nobody stops this network: its image runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let (seats, [server]) = seats.open(SeatStorage::place(&mut places.seats));
    let lanes = SocketLanes::place(&mut places.lanes);
    let (mut service, udp) = Service::place_with::<Shares, 1>(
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
        let server = SENT + WINDOW + READ + 1;
        let left = Shares::POOL - (CREDITS + AHEAD) - COPIES - server;
        assert!(left >= CHAIN, "{left} of {}", Shares::POOL);
    }
}
