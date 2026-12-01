#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]

//! An open serial port's descriptor, as an `OwnedFd`.
//!
//! `serialport` hands a port's descriptor over only as a raw number. This
//! crate is the one place that takes ownership of it; it is a crate of its
//! own so that the root fixture installer, which links `oer-tools-os-process`,
//! does not link `serialport`.

use std::os::fd::{FromRawFd as _, IntoRawFd as _, OwnedFd};

/// The descriptor of `port`, which closes when the result drops.
#[allow(
    unsafe_code,
    reason = "adopts the port descriptor serialport hands over"
)]
pub fn owned_descriptor(port: serialport::TTYPort) -> OwnedFd {
    // SAFETY: `TTYPort::into_raw_fd` forgets the port and returns its open
    // descriptor, transferring sole ownership, which the `OwnedFd` takes once.
    unsafe { OwnedFd::from_raw_fd(port.into_raw_fd()) }
}
