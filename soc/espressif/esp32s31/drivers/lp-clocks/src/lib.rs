#![no_std]
#![forbid(unsafe_code)]

//! The low-power domain's two clocks at boot, each a module of its own:
//!
//! - [`fast`]: LP-fast's source selected and the switch's settle held;
//! - [`slow`]: RC_SLOW's rate measured against the crystal.

#[cfg(test)]
extern crate std;

pub mod fast;
pub mod slow;
