//! What a board says of itself, as text: its identity, the MAC its USB serial
//! number says ([`DeviceId`]), and the line its ROM prints at a reset
//! ([`rom`]). Nothing here opens a port: who names a board and who reads its
//! console take this crate, and only who touches the board takes
//! `oer-board-device`.
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

mod device_id;
pub mod rom;

pub use device_id::DeviceId;
