//! The network behind a radio: its numbers, by the longest chain that the image's radio sends.

use oer::network::core::{
    Asking, Brand, CopyPlaces, Group, Interface, KeepAlive, Mtu, NetworkClaim, NoServer,
    PlaceOfBlocks, Serves,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{Birth, Datagrams, Listen, Plan, Share, Sizes, Socket, Waiting};
use oer_portable_time_values::Duration;

use crate::place::{self, ONE_WAITS, SOCKET, listen};

include!(concat!(env!("OUT_DIR"), "/chain.rs"));
/// A block holds a frame's packet.
pub const SIZE: usize = 1500;
/// The blocks that the port has to copy into.
pub const COPIES: usize = 4;
/// Two of the radio's longest chains: one on the air and one that is written meanwhile. Sixteen at the least: with
/// eight, which leave five for the commands and three ahead, a chain of four went half as fast (15.6 Mbit/s for 32.5).
pub const DATAGRAMS: usize = if CHAIN > 8 { 2 * CHAIN } else { 16 };
/// Of their blocks, those that the socket holds ready as it sends; the others are out with its credits. **Both together
/// are no more than its datagrams**, however fast it sends.
pub(crate) const AHEAD: usize = DATAGRAMS / 8 * 3;
pub const CREDITS: usize = DATAGRAMS - AHEAD;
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

/// Of an access point one for each client, and one more: with fewer a client that is sent to would wait for another's place.
/// Of a station its access point, and a few behind it.
const NEIGHBORS: usize = match CLIENTS {
    Some(clients) => clients + 1,
    None => 4,
};

const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const SHARE: Share = match Share::new(SENT, WINDOW, READ) {
    Some(share) => share,
    None => panic!("a share has some of each"),
};
/// One seat, a server's, and one stranger who waits for it.
struct Shares;

impl Plan<1> for Shares {
    const SEATS: [Share; 1] = [SHARE];
    const WAITING: Waiting = ONE_WAITS;
    /// The socket's, a whole chain that comes meanwhile, and those that the port copies into.
    const DATAGRAMS: usize = DATAGRAMS + CHAIN + COPIES;
}

/// A silent peer is asked after 10 s, again each 5 s, and is gone 5 s behind the third question: 25 s, well before
/// [`IDLE`](crate::echo::IDLE).
const ASKS: KeepAlive = match Asking::new(Duration::from_secs(10), Duration::from_secs(5), 3) {
    Some(asking) => KeepAlive::Asks(asking),
    None => panic!("a peer is asked twice at least"),
};

impl Birth<1> for Shares {
    const LISTEN: Listen = listen(ASKS);
    const SOCKET: Datagrams = SOCKET;
}

/// All that the network has, over port `P`; `S` is its DHCP server, if it has one.
pub type Places<B, P, S = NoServer> = place::Places<
    B,
    P,
    (),
    S,
    SIZE,
    CREDITS,
    DATAGRAMS,
    NEIGHBORS,
    { Shares::POOL },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
>;
/// The network, made.
pub type Made<B, P, S = NoServer> = place::Made<B, P, (), S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
pub type Tcp<B> = place::Tcp<B, SIZE>;

/// Make the network of `right` in `places` ([`place::network`]), which is `interface` behind the radio and whose port copies into blocks
/// of its.
pub fn network<
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    S: Serves,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, S>,
    interface: Interface<S>,
    seed: u64,
) -> Made<B, P, S> {
    let mut made = place::network::<Shares, B, P, (), S, SIZE, CREDITS, DATAGRAMS, _, _, _, _, _>(
        right,
        places,
        interface,
        seed,
        (),
    );
    made.service.copy_into(Group::shared(), PLACES);
    made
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
