#![no_std]
#![forbid(unsafe_code)]

//! The front end of Espressif's radio: the channel's frequency, the tones, the correction of I and
//! Q, the converters, the estimator of a receive, the power detector and the parallel bus to the RF
//! circuits. The unit names no chip: a chip's register model makes the instance a type, binds what
//! the block asks for, and says which divisions have an owner.
//!
//! An operation is a method of the division whose words it reaches: [`registers::Pbus`],
//! [`registers::PbusMemory`], [`registers::Estimator`], [`registers::ReceiveDcOffset`],
//! [`registers::Clocks`], [`registers::Baseband`], [`registers::Frequency`], [`registers::Agc`],
//! [`registers::FrontEndData`]. A table, a decision and a wait between two operations are the caller's.
//!
//! [`registers`] is rendered from the unit's facts (`../facts/`): each register's fields, each
//! division's type with its accessors, and in `registers::layouts` the records of the frequency's
//! memory.

mod agc;
pub mod clocks;
pub mod estimator;
pub mod frequency;
pub mod front_end;
pub mod iq_correction;
pub mod pbus;
pub mod pbus_memory;
pub mod power_detector;
mod receive_dc_offset;
pub mod tones;
pub mod transmit_dc_offset;

/// The registers, the divisions and the layouts, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
