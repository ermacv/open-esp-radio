#![no_std]
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

//! Executor- and chip-independent access-point control plane.
//!
//! [`machine::AccessPoint`] is one sans-IO machine: who is a client, in which
//! state and with which keys, for an Open, a WPA2-Personal or a WPA3-Personal
//! network. It takes frames, ends, commands and time as values and gives
//! actions as values. Frame codecs are `oer-protocols-ieee80211-wire`'s; the
//! four-way handshake, SAE and the SA Query are
//! `oer-protocols-ieee80211-core-security-rsn`'s; the data, its numbers and its
//! queues are the data engine's.

#[cfg(test)]
extern crate std;

pub mod beacon;
mod client;
pub mod machine;
pub mod policy;
pub mod profile;
pub mod security_policy;
pub mod tbtt;
