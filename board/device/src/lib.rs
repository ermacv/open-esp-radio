//! One board plugged into this computer: found over USB (`boards`,
//! `discovery`, `device`), its serial port (`port`), its console (`console`),
//! its resets (`reset`), its flash (`flash`, `image`), and its JTAG by OpenOCD
//! (`openocd`). A board is named by its MAC ([`DeviceId`]).
//!
//! Nothing here knows who else uses a board, or how its power is switched:
//! that is a laboratory's (`tools/lab`), which stands on this crate.
//!
//! A write goes through `image::write`, which invalidates the board's receipt
//! before the flash changes and publishes the whole bundle's receipt after:
//! no writer leaves a stale claim of what a board holds.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "host tool: the rule covers the code an image reaches"
)]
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod boards;
pub mod console;
pub mod device;
pub mod discovery;
pub mod flash;
pub mod host;
pub mod image;
pub mod openocd;
pub mod port;
pub mod reset;

pub use device::{Device, devices, find};
pub use image::Receipt;
pub use oer_board_identity::DeviceId;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
