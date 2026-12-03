//! The one path to a stand board: discovery, the boards attached over USB
//! (`boards`) and the hub port that powers each (`hub`), serial ports,
//! console captures, resets, OpenOCD, hub power (`power`) and the stand file's
//! board with every operation on it (`stand`). What is known of a board
//! apart from its hardware (reset paths, the ladder, ROM lines, the
//! reference peers' line grammar) is the stand model's
//! (`oer_tools_lab_model::rom`, `oer_tools_lab_model::peer_line`). `devices` finds boards by port, MAC and known
//! chip. Only the LAB service (`oer-tools-lab-service`), the one owner of the
//! stand's hardware, runs these operations.
//!
//! A write goes through `image::write`,
//! which invalidates the board's receipt before the flash changes and
//! publishes the whole bundle's receipt after; `cargo fw` therefore leaves
//! no stale image state for the stand or HIL, without depending on them.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::as_underscore,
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
pub mod hub;
pub mod power;
pub mod stand;

pub mod console;
pub mod discovery;
pub mod openocd;
pub mod port;
pub mod reset;

pub mod device;
pub mod flash;
pub mod image;

pub use device::{Device, devices, find};
pub use image::Receipt;
pub use oer_tools_lab_model::device_id::DeviceId;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
