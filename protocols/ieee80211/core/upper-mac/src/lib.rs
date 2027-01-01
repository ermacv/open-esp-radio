#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]

//! Portable IEEE 802.11 frame-exchange state above the lower-MAC port.
//!
//! One lower-MAC submission is one hardware transmission attempt
//! (`oer-protocols-ieee80211-contracts-lower-mac`). Everything a backend does not do on its own
//! lies above that port and is decided here, once for every backend:
//!
//! - [`protection`]: RTS/CTS or CTS-to-self before each PPDU;
//! - [`management`]: the transmission budget of a management frame, and its rate;
//! - [`phy_mode`]: the PHY mode of one association and the elements its
//!   request carries;
//! - [`peers`]: a table of peers that says at whom a pass has to look;
//! - [`rate_control`]: the seam of a peer's data rates, which learns from
//!   its exchanges.
//!
//! Receive owners retain duplicate history, fragment reassembly, CCMP replay
//! and Block Ack reordering. [`monitor`] selects the frames a monitor keeps and
//! the channels it visits. Transmit owners retain PN allocation,
//! the [`sequence`] number spaces and Block Ack negotiation/originator windows. Wire formats remain in
//! `oer-protocols-ieee80211-wire`.
//!
//! The package is sans-IO: completions and the radio time enter as values
//! and decisions leave as values, and nothing waits. Vendor retry schedules and
//! duration estimates are parameters a profile supplies, such as
//! `oer-soc-espressif-family-radio-ieee80211-policy`.

#[cfg(test)]
extern crate std;

pub mod management;
pub mod peers;
pub mod phy_mode;
pub mod protection;
pub mod qos;
pub mod rate_control;
pub mod sequence;

pub use protection::{ProtectionPolicy, RtsThreshold};

pub mod block_ack;

pub mod ccmp;
pub mod packet_number;

pub mod duplicate;

pub mod fragmentation;

pub mod receive;

pub mod monitor;

/// A literal test sequence number; panics outside twelve bits.
#[cfg(test)]
pub(crate) const fn seq(value: u16) -> oer_protocols_ieee80211_wire::sequence::SequenceNumber {
    match oer_protocols_ieee80211_wire::sequence::SequenceNumber::new(value) {
        Some(sequence) => sequence,
        None => panic!("test sequence number exceeds twelve bits"),
    }
}
