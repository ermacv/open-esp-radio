#![expect(
    clippy::cast_possible_truncation,
    reason = "the radio's controller and the roles"
)]
#![no_std]
#![forbid(unsafe_code)]
#![deny(clippy::let_underscore_must_use, clippy::let_underscore_untyped)]
#![cfg_attr(
    test,
    allow(
        clippy::let_underscore_must_use,
        clippy::let_underscore_untyped,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::else_if_without_else,
        clippy::use_debug,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Executor- and chip-independent IEEE 802.11 data plane.
//!
//! It holds the interface's data engine ([`engine`]), the station's data
//! transmission over the port's book ([`plane`]) and the records it lays
//! there ([`record`]), the link's transmit numbers that plane and the
//! link's holder draw from ([`numbers`]), the MAC's transmit queues
//! ([`queues`]) and what the plane reports ([`events`]).
//!
//! An MSDU comes in the network's memory as its Ethernet frame, and is
//! copied once into a buffer of the port as one MPDU: the plane writes its
//! front from the link's template and its payload behind it, and the
//! network's memory goes home at once. What one attempt costs on the air
//! is the plane's arithmetic ([`cost`]).

#[cfg(test)]
extern crate std;

/// The length of an Ethernet header: destination, source and EtherType.
const ETHERNET_HEADER_LEN: usize = 14;

/// The protection of a link's data MPDUs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataProtection<K> {
    /// An ordinary open MPDU, without a CCMP header or key.
    Open,
    /// A CCMP MPDU using the link's pairwise key.
    Ccmp(K),
}

/// The calibrated power every attempt takes, which its port must offer:
/// checked when the caller's type is built, so a port without it builds no
/// caller.
pub const fn calibrated_power<K: oer_protocols_ieee80211_contracts_port::Ieee80211Capabilities>()
-> oer_protocols_ieee80211_contracts_port::SupportedPower<K> {
    const {
        match oer_protocols_ieee80211_contracts_port::SupportedPower::new(
            oer_protocols_ieee80211_contracts_port::TxPower::Calibrated,
        ) {
            Some(power) => power,
            None => panic!("a port sends an attempt at its calibrated power"),
        }
    }
}

mod aggregate;
pub use aggregate::{AggregateRetry, MAX_AGGREGATE, PpduLimit};
pub mod cost;
pub mod engine;
pub mod events;
mod mpdu;
pub mod numbers;
pub mod plane;
pub mod queues;
pub mod record;

#[cfg(test)]
mod model;
