#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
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

//! The vocabulary radio ports share: capacity as values ([`Mint`], [`Slot`],
//! [`PoolSet`]) and the radio clock ([`ClockInfo`], [`RadioStamp`],
//! [`ClockSample`], [`ClockError`]).

mod clock;
mod identity;
pub mod pool;
mod work;

pub use clock::{ClockInfo, ClockSample, RadioStamp};
pub use identity::{LocalId, SlotIdentity};
pub use pool::{Child, Mint, PoolBuilder, PoolPath, PoolSet, Pools, Root, Slot, Slots, branded};
pub use work::ClockError;

#[cfg(test)]
mod tests;
