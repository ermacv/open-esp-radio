#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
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

//! What is computed over an AES-128 engine: [`ccm`], [`cmac`] and
//! [`rfc3394`]'s key wrap, one copy of each algorithm.
//!
//! An operation is a function over what its caller lends it for the call: the
//! engine or its keyed view (`oer-portable-crypto-contracts-engine`'s `Aes128Engine`,
//! `BlockEngine`), the key and the buffer it works in place. An engine may
//! stop; a key unwrap answers its plaintext as a slice of the buffer, and a
//! refusal clears what it must.

#[cfg(test)]
extern crate std;

pub mod ccm;
pub mod cmac;
mod compare;
#[cfg(any(test, feature = "test-support"))]
pub mod conformance;
pub mod rfc3394;
#[cfg(test)]
mod test_engine;
#[cfg(test)]
mod tests;
