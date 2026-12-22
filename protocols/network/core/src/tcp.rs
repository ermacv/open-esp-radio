//! TCP's memory: what a connection keeps of the stream it sends and of the
//! one it receives, in the pool's blocks.
//!
//! SOURCE: RFC 9293, 3.4 (Sequence Numbers), 3.8 (Data Communication) and
//! 3.10.7.4 (SEGMENT ARRIVES, the seventh step).
//!
//! Both stores speak of octets of the text alone: a SYN's number and a FIN's
//! are the connection's. Neither knows a window's policy, a timer or a peer.

use oer_portable_bounded::Length;
use oer_protocols_network_wire::tcp::Span;

mod receive;
mod send;

pub use receive::{
    BadChecksum, Dropped, Entered, ISLANDS, Island, NoBlock, ReceiveStore, ReceivedText,
};
pub use send::{GiveRefusal, GiveRefused, NotHeld, SendStore};

/// The octets of a store of `cells` blocks of `size` each: some, and less
/// than the largest window there is, so that any two numbers of one store
/// have an order. `None` otherwise.
/// SOURCE: RFC 7323, 2.3 (max window < 2^30).
const fn store_span(size: usize, cells: usize) -> Option<Span> {
    const MOST: usize = (1 << 30) - 1;
    match size.checked_mul(cells) {
        None | Some(0) => None,
        Some(octets) => match Length::<MOST>::new(octets) {
            Ok(octets) => Some(Span::of(octets)),
            Err(_) => None,
        },
    }
}

#[cfg(test)]
mod tests;
