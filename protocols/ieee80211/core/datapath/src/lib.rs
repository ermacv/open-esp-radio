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

/// The calibrated power every attempt takes, which its port must offer:
/// checked when the caller's type is built, so a port without it builds no
/// caller.
pub const fn calibrated_power<
    K: oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities,
>() -> oer_protocols_ieee80211_contracts_lower_mac::SupportedPower<K> {
    const {
        match oer_protocols_ieee80211_contracts_lower_mac::SupportedPower::new(
            oer_protocols_ieee80211_contracts_lower_mac::TxPower::Calibrated,
        ) {
            Some(power) => power,
            None => panic!("a port sends an attempt at its calibrated power"),
        }
    }
}

mod aggregate;
mod own;
pub use aggregate::AggregateRetry;
pub mod cost;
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
