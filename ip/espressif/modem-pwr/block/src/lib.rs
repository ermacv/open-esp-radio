#![no_std]
#![forbid(unsafe_code)]

//! The power block of Espressif's modem: Wi-Fi's timers with their interrupt bank, and the
//! low-power timer, which is Bluetooth's. The unit names no chip: a chip's register model makes
//! the instance a type, binds what the block asks for, and says which divisions have an owner.
//!
//! [`registers`] is rendered from the unit's facts (`../facts/`): each register's fields, and
//! each division's type with its accessors.

#[cfg(test)]
extern crate std;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

#[cfg(test)]
mod tests;
