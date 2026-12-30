#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]

//! Executor- and chip-independent IEEE 802.11 data plane.
//!
//! It holds the interface's data engine ([`engine`]), the station's data
//! transmission over the port's book ([`plane`]) and the records it lays
//! there ([`record`]), the link's transmit numbers that plane and the
//! link's holder draw from ([`numbers`]), the MAC's transmit queues
//! ([`queues`]), the contract with the network ([`network`]) and what the plane
//! reports ([`events`]).
//!
//! The network writes an MSDU as its Ethernet frame into a buffer of the port the
//! engine lent for it, its payload where it is sent from; the plane writes the MPDU's
//! front over the Ethernet header, from the link's template. What one attempt costs on the air
//! is the plane's arithmetic ([`cost`]).

#[cfg(test)]
extern crate std;

mod aggregate;
mod own;
pub use aggregate::AggregateRetry;
pub mod cost;
/// Measure branch: the units that came out of the ring, the beacons apart: a count, then two words each.
pub static SEEN: [core::sync::atomic::AtomicU32; 257] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 257];

pub(crate) fn seen(octets: &[u8]) {
    use core::sync::atomic::Ordering::SeqCst;
    let at = |k: usize| octets.get(k).copied().unwrap_or(0);
    let count = SEEN[0].load(SeqCst);
    let slot = (count as usize % 128) * 2 + 1;
    // Of a beacon its Timestamp in time units in place of its number.
    let own = if at(0) == 0x80 {
        ((u32::from_le_bytes([at(24), at(25), at(26), at(27)]) >> 10) as u16).to_le_bytes()
    } else {
        [at(22), at(23)]
    };
    SEEN[slot].store(u32::from_le_bytes([at(0), at(1), own[0], own[1]]), SeqCst);
    let long = octets.len().min(255) as u8;
    SEEN[slot + 1].store(u32::from_le_bytes([at(9), at(15), at(21), long]), SeqCst);
    SEEN[0].store(count.wrapping_add(1), SeqCst);
}
pub mod engine;
pub mod events;
pub mod heard;
pub mod lent;
pub mod names;
pub mod network;
pub mod numbers;
pub mod plane;
pub mod queues;
pub mod record;

#[cfg(test)]
mod model;
