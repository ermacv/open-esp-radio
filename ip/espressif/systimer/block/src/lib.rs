#![no_std]
#![forbid(unsafe_code)]

//! Espressif's system timer: a counter that runs from its reset on, and three comparators.
//! The unit names no chip: a chip's register model makes the instance a type, binds what
//! [`registers::Outputs`] asks of it, and says how fast its counter steps.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`).
//! - The counter: [`Counter`], the latch that every context reads, and the read of it
//!   ([`read`], [`count`]), over whatever is a [`CounterLatch`].
//! - A comparator as a one-shot alarm: its target's words ([`AlarmTarget`]) and its
//!   interrupt's ([`AlarmPart`]), and what a load comes to ([`arm`], [`silence`]).
//! - The block whole: [`SystemTimer`], whose start writes the words that the comparators
//!   share, once, and gives [`Started`].
//!
//! When a target is loaded, and which hart has which comparator, is its user's.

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
mod alarm;
mod counter;
mod timer;

pub use alarm::{AlarmPart, AlarmTarget, Loaded, NEAR, arm, silence};
pub use counter::{
    Count, CounterLatch, Counts, LATCH_SETTLE_POLLS, LatchStuck, READ_ROUNDS, Rate, Unverified,
    check, count, read,
};
pub use timer::{
    Alarm, Alarms, Counter, Divisions, Enables, Interrupt0, Interrupt1, Interrupt2, Started,
    SystemTimer, Target0, Target1, Target2,
};
