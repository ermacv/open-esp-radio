//! The network behind a radio: its numbers, by the longest chain that the image's radio sends and the clients that it has
//! places for.

use oer_portable_time_values::Duration;
use oer_protocols_network_core::{Asking, CopyPlaces, KeepAlive, Mtu};
use oer_protocols_network_runtime::{Birth, Datagrams, Listen, Plan, Share, Waiting};

use crate::{ONE_WAITS, SOCKET, listen};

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
pub const AHEAD: usize = DATAGRAMS / 8 * 3;
pub const CREDITS: usize = DATAGRAMS - AHEAD;
/// What a stream has under way to its peer, in texts: a chain and a half, 70 KiB, so that some are left to write while a chain
/// is on the air. On one hart it sends 44 Mbit/s so, and 39 with one chain, 32: that one waits for the air behind each chain that
/// has them all, and sends the rest in short ones, whose segments cost more.
const SENT: usize = match named(option_env!("OER_SENT")) {
    Some(sent) => sent,
    None if CHAIN > 8 => CHAIN / 2 * 3,
    None => 4,
};
/// A number of the measurement's, by its name in the build's environment.
const fn named(number: Option<&str>) -> Option<usize> {
    match number {
        Some(number) => match usize::from_str_radix(number, 10) {
            Ok(number) => Some(number),
            Err(_) => panic!("a number"),
        },
        None => None,
    }
}
/// What its peer has under way to it, in texts. Four beside a radio of short chains, whose image is to be small.
///
/// A network that shares its hart with the radio has 32, 47 KiB: it receives 50 Mbit/s with them, and 49 with 64 or 96, for what
/// came and was not read yet fills whatever window there is. One with a hart of its own reads as fast as it comes, and there the
/// window is what an access point can gather of: with 32 its chains had nine frames and the stream went at 77 Mbit/s, and with
/// 64, 94 KiB, they have sixteen and it goes at 96.
const WINDOW: usize = match (CHAIN > 8, cfg!(feature = "long-window")) {
    (true, true) => match named(option_env!("OER_WINDOW")) {
        Some(window) => window,
        None => 64,
    },
    (true, false) => 32,
    (false, _) => 4,
};
/// The texts that its reader has at once. The room that it gives back is told its peer as it comes back, and each such word is
/// a frame that a hart makes, sends and hears the end of. With two, two of three segments had one, and one hart received
/// 13 Mbit/s; with 8 one of eight and 49 Mbit/s, and with 16, 12 KiB more, one of fifteen and 61. 32 bring 62.
///
/// A network that has a long window for it reads as fast as what comes keeps 8: it was measured with no other number.
const READ: usize = match (CHAIN > 8, cfg!(feature = "long-window")) {
    (true, false) => 16,
    (true, true) => match named(option_env!("OER_READ")) {
        Some(read) => read,
        None => 8,
    },
    (false, _) => 2,
};

/// Of an access point one for each client, and one more: with fewer a client that is sent to would wait for another's place.
/// Of a station its access point, and a few behind it.
pub const NEIGHBORS: usize = match CLIENTS {
    Some(clients) => clients + 1,
    None => 4,
};

pub const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
const SHARE: Share = match Share::new(SENT, WINDOW, READ) {
    Some(share) => share,
    None => panic!("a share has some of each"),
};
/// One seat, a server's, and one stranger who waits for it.
pub struct Shares;

impl Plan<1> for Shares {
    const SEATS: [Share; 1] = [SHARE];
    const WAITING: Waiting = ONE_WAITS;
    /// The socket's, a whole chain that comes meanwhile, and those that the port copies into.
    const DATAGRAMS: usize = DATAGRAMS + CHAIN + COPIES;
}

/// A silent peer is asked after 10 s, again each 5 s, and is gone 5 s behind the third question: 25 s, well before
/// the echo's own end of an idle stream.
const ASKS: KeepAlive = match Asking::new(Duration::from_secs(10), Duration::from_secs(5), 3) {
    Some(asking) => KeepAlive::Asks(asking),
    None => panic!("a peer is asked twice at least"),
};

impl Birth<1> for Shares {
    const LISTEN: Listen = listen(ASKS);
    const SOCKET: Datagrams = SOCKET;
}

#[cfg(test)]
mod tests {
    use oer_protocols_network_runtime::Sizes as _;

    use super::*;

    /// A block is out with each command and each is held that may be, and the port and the server have theirs.
    #[test]
    fn a_sender_leaves_a_whole_chain_s_blocks_to_what_comes() {
        let server = SENT + WINDOW + READ + 1;
        let left = Shares::POOL - (CREDITS + AHEAD) - COPIES - server;
        assert!(left >= CHAIN, "{left} of {}", Shares::POOL);
    }
}
