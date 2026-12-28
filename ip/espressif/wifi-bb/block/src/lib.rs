#![no_std]
#![forbid(unsafe_code)]

//! The Wi-Fi baseband of Espressif's radio: the receiver's gain control, the channel, the
//! thresholds of a busy channel, the noise floor and the settings of the transmitter, with the
//! receive block behind them. The unit names no chip: a chip's register model makes the instance a
//! type, binds what the block asks for, and says which divisions have an owner.
//!
//! [`registers`] is rendered from the unit's facts (`../facts/`): each register's fields and each
//! division's type with its accessors.

pub mod agc;
pub mod channel;
mod clock;
pub mod clocked;
pub mod configuration;
mod low_rate;
pub mod noise_floor;
mod receiver_agc;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
