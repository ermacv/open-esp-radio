#![no_std]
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
//! Target-neutral control and evidence protocol for hardware-in-the-loop tests.
//!
//! The wire types contain no board paths, expected image hashes or vendor ABI
//! versions. The boot evidence of [`base`] is one target's: RISC-V trap
//! registers (`mcause`, `mepc`, `mtval`, `mstatus`, `mtvec`, `mtvt`), two
//! harts, a CLIC line word, 192 interrupt sources and reset reasons named
//! after one vendor's reset sources.

// The framework: message identity, framing and the envelope.
mod envelope;
mod framing;
mod key;
pub use envelope::{Envelope, WireKind};
pub use framing::{
    Addressed, DecodeCounters, DecodeError, EncodeError, FRAMING_VERSION, Frame, FrameDecoder,
    FrameEncoder, MAX_POSTCARD_BYTES, MAX_WIRE_FRAME_BYTES, RequestIdentity,
};
pub use key::{Endpoint, Key, Message};

// The modules: each is a path prefix and a directory.
pub mod base;
#[doc(hidden)]
pub use postcard_schema;
