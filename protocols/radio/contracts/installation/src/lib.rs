#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! The vocabulary radio ports share: an installation's parts,
//! issued once ([`Mint`], [`PoolSet`]), and the radio clock ([`ClockInfo`], [`RadioStamp`],
//! [`ClockSample`], [`ClockError`]).

mod clock;
mod identity;
pub mod pool;
mod work;

pub use clock::{ClockInfo, ClockSample, RadioStamp};
pub use identity::{LocalId, PathIdentity};
pub use pool::{Child, Mint, PoolBuilder, PoolPath, PoolSet, Pools, Root, branded};
pub use work::ClockError;

#[cfg(test)]
mod tests;
