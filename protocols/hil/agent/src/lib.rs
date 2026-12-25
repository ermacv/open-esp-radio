#![forbid(unsafe_code)]
#![cfg_attr(not(test), no_std)]
//! What an image under a hardware test serves besides its own services, on any chip: the
//! [evidence](evidence) of its boot; and the [line](line) by which its commands ask its worker.
//!
//! The link itself is the [device's half](oer_protocols_host_link_device) of the common one. The
//! chip's agent (`hil/agent`) mounts both.

pub mod evidence;
pub mod line;

#[doc(hidden)]
pub use oer_protocols_host_link_device;
