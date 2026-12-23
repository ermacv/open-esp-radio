#![forbid(unsafe_code)]
//! Chip-independent HIL target logic.
//!
//! The HIL target runtimes compose these modules with their executor and
//! console; host tests exercise the same compiled code.
#![cfg_attr(not(test), no_std)]

pub mod base;
pub mod console;
pub mod line;
pub mod serve;

#[cfg(test)]
mod test_messages;

#[doc(hidden)]
pub use oer_protocols_hil_protocol;
