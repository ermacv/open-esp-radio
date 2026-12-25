#![forbid(unsafe_code)]
#![cfg_attr(not(test), no_std)]
//! The device's half of the host link (`README.md`): the one task that holds the stream, hears
//! the host's requests and writes the program's answers, and what a program declares its
//! services with; and the lanes of its log ([`lanes`]).
//!
//! It names no chip and no service of anyone's: the program gives it the stream
//! ([`link::Transport`]), who it is ([`link::Identity`]) and its handlers ([`serve`]).

pub mod lanes;
pub mod link;
pub mod serve;
pub mod service;

#[cfg(test)]
mod test_messages;

#[doc(hidden)]
pub use oer_protocols_host_link_line;
#[doc(hidden)]
pub use oer_protocols_host_link_wire;
