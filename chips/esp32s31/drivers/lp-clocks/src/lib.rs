#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The low-power domain's two clocks at boot, each a module of its own:
//!
//! - [`fast`]: LP-fast's source selected and the switch's settle held;
//! - [`slow`]: RC_SLOW's rate measured against the crystal.

#[cfg(test)]
extern crate std;

pub mod fast;
pub mod slow;
