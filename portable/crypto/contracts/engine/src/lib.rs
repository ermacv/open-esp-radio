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

//! What a protocol and whoever computes for it agree on: the AES-128 key's
//! owner, the engine, an operation on a curve and the source of random octets.
//!
//! A step of a protocol is lent the engine ([`block::Aes128Engine`]) and the
//! key ([`Aes128Key`]) for a call; what is computed over the two is
//! `oer-portable-crypto-modes`'. An engine may stop.
//!
//! [`curve`] is the other form: an operation on P-256 takes longer than a
//! step may hold its task, so it is a request and its completion.
//!
//! [`random`] is the other capability a step is lent: a source of random
//! octets whose draw may be refused.

#[cfg(test)]
extern crate std;

pub mod block;
pub mod curve;
pub mod random;

use zeroize::{Zeroize, ZeroizeOnDrop};

/// An AES-128 key, erased when dropped.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Aes128Key([u8; 16]);

impl Aes128Key {
    /// Copy key material into an owner that erases it on drop.
    pub const fn copy_from(bytes: &[u8; 16]) -> Self {
        Self(*bytes)
    }

    /// The key material, for a block primitive loading it.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}
