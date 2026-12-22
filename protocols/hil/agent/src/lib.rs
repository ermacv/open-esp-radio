#![forbid(unsafe_code)]
//! Chip-independent HIL target logic.
//!
//! The HIL target runtimes compose these modules with their executor and
//! console; host tests exercise the same compiled code.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod base;
pub mod console;
pub mod line;
pub mod serve;

#[cfg(test)]
mod test_messages;

#[doc(hidden)]
pub use oer_protocols_hil_protocol;
