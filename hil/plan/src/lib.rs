#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! The plan of the network of a HIL image: what its socket and its server are opened as, and behind a radio ([`radio`]) all
//! that follows from the image's numbers of it. It knows the network's core and runtime, and no chip, no entry and no image.

use oer_portable_time_values::Duration;
use oer_protocols_network_core::{ClosedWindow, Coalesce, ConnectionOptions, KeepAlive, TcpTerms};
use oer_protocols_network_runtime::{Datagrams, Listen, Waiting};
use oer_protocols_network_wire::ip::Dscp;

#[cfg(feature = "radio")]
pub mod radio;

/// The echoes' port, over UDP and over TCP (RFC 862).
pub const ECHO: u16 = 7;
const BEST_EFFORT: Dscp = match Dscp::new(0) {
    Some(dscp) => dscp,
    None => panic!("a code point of six bits"),
};
/// The connections: the one seat's, and that of the stranger.
pub const CONNECTIONS: usize = 2;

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
pub const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60))
{
    Ok(terms) => terms,
    Err(_) => panic!("an acknowledgement waits for less than half a second"),
};
