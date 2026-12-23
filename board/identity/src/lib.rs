//! What a board says of itself, as text: its identity, the MAC its USB serial
//! number says ([`DeviceId`]), and the line its ROM prints at a reset
//! ([`rom`]). Nothing here opens a port: who names a board and who reads its
//! console take this crate, and only who touches the board takes
//! `oer-board-device`.
#![forbid(unsafe_code)]

mod device_id;
pub mod rom;

pub use device_id::DeviceId;
