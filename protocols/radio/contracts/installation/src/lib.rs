#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! The vocabulary radio ports share: an installation's parts,
//! issued once ([`Mint`], [`PoolSet`]), and an instant of
//! the radio's clock ([`RadioStamp`]).

mod clock;
mod identity;
pub mod pool;

pub use clock::RadioStamp;
pub use identity::{LocalId, PathIdentity};
pub use pool::{Child, Mint, PoolBuilder, PoolPath, PoolSet, Pools, Root, branded};

#[cfg(test)]
mod tests;
