#![no_std]
#![forbid(unsafe_code)]

//! What is computed over an engine, one copy of each algorithm: by AES-128 [`ccm`], [`cmac`]
//! and [`rfc3394`]'s key wrap; by SHA-1 or SHA-256 the [`hash`] of a message, [`hmac`],
//! [`hkdf`] and [`pbkdf2`].
//!
//! An operation is a function over what its caller lends it for the call: the
//! engine or its keyed view (`oer-portable-crypto-contracts-engine`'s `Aes128Engine`,
//! `BlockEngine`), the key and the buffer it works in place. An engine may
//! stop; a key unwrap answers its plaintext as a slice of the buffer, and a
//! refusal clears what it must. What a hash answers goes into its caller's place, and what
//! an algorithm held on the way is erased on every exit.

#[cfg(test)]
extern crate std;

pub mod ccm;
pub mod cmac;
mod compare;
#[cfg(any(test, feature = "test-support"))]
pub mod conformance;
pub mod hash;
pub mod hkdf;
pub mod hmac;
pub mod pbkdf2;
pub mod rfc3394;
#[cfg(test)]
mod test_engine;
#[cfg(test)]
mod test_hash;
#[cfg(test)]
mod tests;
