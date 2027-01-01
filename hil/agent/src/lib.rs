#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
//! The HIL agent: what every image that speaks the HIL protocol serves
//! besides its handlers, a probe and a test image on `oer` alike.
//!
//! A probe differs from a scenario only in what it is allowed to use; the
//! work between the device and the host is done through this agent. The
//! agent stands over the chip's console and
//! records: an image hands [`serve`] its boot identity and how the last start
//! ended. It holds:
//!
//! - [`Writer`]: the state of the image's half of the host link, which the image places once and
//!   only the link's task touches;
//! - on the chip, [`serve`]: the link over the chip's
//!   USB console, which says who the image is and answers the evidence of its
//!   boot from the image's boot identity and records, calls the image's
//!   handlers ([`Mount`]: what observes, answered in the step that decoded
//!   the request, and what commands, awaited one at a time).
//!
//! The boot evidence says how the last start ended, as one value, and how many
//! came in a row. Of an exception it has the trap's
//! registers apart from what the chip read after the stop.

pub use oer_protocols_hil_agent::lent;
pub use oer_protocols_host_link_device::lanes;
pub use oer_protocols_host_link_device::link::Writer;
pub use oer_protocols_host_link_device::serve;
/// The requests of two services, one behind the other, and of none.
pub use oer_protocols_host_link_device::service::{Either, NoRequests};

#[cfg(target_arch = "riscv32")]
mod esp32s31;
/// What the chip's radio told of its own stops, as the host hears it.
#[cfg(all(target_arch = "riscv32", feature = "radio"))]
pub use esp32s31::RadioTells;
#[cfg(target_arch = "riscv32")]
pub use esp32s31::{Image, Mount, SaysWell, boot_identity, profile, serve};
