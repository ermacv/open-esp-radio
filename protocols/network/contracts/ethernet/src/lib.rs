#![no_std]
#![forbid(unsafe_code)]

//! What a network and the port under it agree on.
//!
//! **A port lends, and refuses nothing.** The network says for which station and priority something
//! waits ([`FramePort::raise`]); the port chooses who goes next, and lends a free buffer for the
//! length of one call ([`FramePort::lend`]), in which the network writes the oldest frame that the
//! buffer is for ([`Asked`]) where the device sends it
//! from, and answers what became of the buffer ([`Answer`]). So a frame is written once, a buffer
//! cannot be kept or answered twice, and what waits lies with the network alone. A driver of a
//! plain Ethernet device is such a port too: it lends its own buffers, as the cable of the image
//! `hil-network` does.
//!
//! **Acceptance.** A work is the network's until its answer says that it was written; from then
//! on the frame is the port's.
//!
//! A received frame is read where it lies ([`FrameSource`]). No queue, no Wi-Fi type and no
//! execution context is named here.

mod device;
mod frame;
mod slot;
pub use device::{CopyReason, EthernetFrame, EthernetFrameView, LinkSnapshot};

pub use frame::{
    Answer, Asked, Class, CopiedFrame, CopyPlace, FramePort, FrameSource, Holding, Keep, Lent,
    More, NeverHeld, NoPlace, PortWakes, Priorities, Priority, Reaches, Ready, Taken, Way,
};
pub use slot::{Filled, Held, Slot};

/// Link availability observed at the radio/network boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkState {
    Down,
    Up,
}

/// Why a held frame cannot be shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameLengthError {
    /// Its payload is no longer inside its owner's storage: the storage broke its
    /// stable-bytes contract.
    OutsideStorage,
}
