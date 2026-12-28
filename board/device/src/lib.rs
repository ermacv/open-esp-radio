//! One board plugged into this computer: found over USB (`boards`,
//! `discovery`, `device`), its serial port (`port`), its console (`console`),
//! its resets (`reset`), its flash (`flash`, `image`), and its JTAG by OpenOCD
//! (`openocd`). A board is named by its MAC ([`DeviceId`]).
//!
//! Whoever uses a board holds it (`hold`), so that two programs that do not know each other do not meet on
//! it. Whose turn it is, and how a board's power is switched, is a laboratory's (`lab`), which stands
//! on this crate.
//!
//! A write goes through `image::write`, which invalidates the board's receipt
//! before the flash changes and publishes the whole bundle's receipt after:
//! no writer leaves a stale claim of what a board holds.
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod boards;
pub mod console;
pub mod device;
pub mod discovery;
pub mod examine;
pub mod flash;
pub mod hold;
pub mod host;
pub mod image;
pub mod openocd;
pub mod port;
pub mod reset;

pub use device::{Device, devices, find};
pub use image::Receipt;
pub use oer_board_identity::DeviceId;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
