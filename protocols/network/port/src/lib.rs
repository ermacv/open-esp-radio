#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Adapter-neutral values and the owned Ethernet device contract at the network/radio ownership boundary.
//!
//! `NetDevice` and `OwnedTransmit` transfer Ethernet owners and report link epochs without a
//! queue implementation, allocator, Wi-Fi type or execution context.

mod device;
mod frame;
mod slot;
pub use device::{
    CopyReason, EthernetFrame, EthernetFrameView, FrameStorage, LentFrame, LentParts, LinkSnapshot,
    NetDevice, ReceivedFrame, StorageAdvanceRefused, TxStorage,
};

pub use frame::{
    Class, FrameMeta, FramePort, FrameSource, Holding, Keep, NeverHeld, OwnedTransmit, PortRefusal,
    PortWakes, Ready, Taken, Unpublished, WorkLeft,
};
pub use slot::{Held, Slot};

/// Link availability observed at the radio/network boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkState {
    Down,
    Up,
}

/// Why a byte slice cannot be represented by an owned Ethernet frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameLengthError {
    /// The slice is shorter than an Ethernet header.
    TooShort,
    /// The slice exceeds the configured frame storage.
    TooLong,
    /// A lent frame's payload is no longer inside its owner's storage: the
    /// storage broke its stable-bytes contract.
    OutsideStorage,
    /// The device holds no copy for the frame that stood for one: the
    /// device broke its in-order contract.
    MissingCopy,
}

/// Why a received frame was not admitted to a network integration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxEnqueueError {
    /// The supplied Ethernet frame length is invalid.
    InvalidLength(FrameLengthError),
    /// The fixed receive queue is full.
    QueueFull,
    /// The receive packet pool has no free owner. The radio adapter's pool
    /// notification contract determines whether to wait or drop this frame.
    PoolExhausted,
    /// The logical network interface is not active.
    LinkDown,
}
