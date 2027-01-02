//! The numbers of the image's network, whose storage and making are the [library's](oer_hil_echo::place).

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::Eui48;
use oer::network::core::{Brand, Interface, KeepAlive, Mtu, NetworkClaim, NoServer, PlaceOfBlocks};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{
    Birth, Counters, Counting, Counts, CountsReader, Datagrams, Listen, Plan, ReadingClock, Share,
    Sizes, Socket, Waiting,
};
use oer_hil_echo::place::{self, AGE, ONE_WAITS, SOCKET, listen};

/// The device's station on the wire: a local one of nobody's.
pub const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);

/// A block holds a frame's packet.
pub const SIZE: usize = 1536;
const CREDITS: usize = 4;
const RECEIVED: usize = 4;
const GIVEN: usize = 4;
const WINDOW: usize = 4;
const READ: usize = 2;

const SHARE: Share = match Share::new(GIVEN, WINDOW, READ) {
    Some(share) => share,
    None => panic!("a share has some of each"),
};
/// One seat, a server's, and one stranger who waits for it.
struct Shares;

impl Plan<1> for Shares {
    const SEATS: [Share; 1] = [SHARE];
    const WAITING: Waiting = ONE_WAITS;
    const DATAGRAMS: usize = 6;
}

/// The echoes' two ports, which the network has open from its birth.
impl Birth<1> for Shares {
    const LISTEN: Listen = listen(KeepAlive::Never);
    const SOCKET: Datagrams = SOCKET;
}

/// Its host, and a few behind it.
const NEIGHBORS: usize = 4;

type Network<B, P, C> = place::Places<
    B,
    P,
    Counts<'static, C>,
    NoServer,
    SIZE,
    CREDITS,
    RECEIVED,
    NEIGHBORS,
    { Shares::POOL },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, RECEIVED, CREDITS>;
pub type Tcp<B> = place::Tcp<B, SIZE>;

/// All that the network has, and what it counts.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<B: Brand + 'static, P: FramePort + FrameSource + 'static, C: 'static> {
    network: Network<B, P, C>,
    counters: MaybeUninit<Counters>,
}

/// The network, made, which counts by clock `C`.
pub type Made<B, P, C> =
    place::Made<B, P, Counts<'static, C>, NoServer, SIZE, CREDITS, RECEIVED, NEIGHBORS>;

/// What the DHCP client's transaction numbers and the first sequence numbers
/// begin from. A constant: this wire has one host, which is no stranger.
pub const SEED: u64 = 0x0724_0862;

/// Make the network of `right` in `places` ([`place::network`]), and who reads what it counted. It leases its address by DHCP,
/// asking from `seed` on.
pub fn network<
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    C: ReadingClock,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, C>,
    clock: C,
    seed: u64,
) -> (Made<B, P, C>, CountsReader<'static>) {
    let (counts, reader) = places.counters.write(Counters::new()).split(clock);
    reader.switch(Counting::On);
    let made = place::network::<Shares, B, P, _, _, SIZE, CREDITS, RECEIVED, _, _, _, _, _, _>(
        right,
        &mut places.network,
        Interface::dhcp(STATION, Mtu::ETHERNET, AGE, seed),
        seed,
        counts,
    );
    (made, reader)
}
