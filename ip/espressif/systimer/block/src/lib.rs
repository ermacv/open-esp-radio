#![no_std]
#![forbid(unsafe_code)]

//! Espressif's system timer: a counter that runs from its reset on, and three comparators.
//! The unit names no chip: a chip's register model makes the instance a type, binds what
//! [`registers::Outputs`] asks of it, and says how fast its counter steps.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`).
//! - [`Counter`]: the latch that every context reads.
//! - A comparator's two parts: its target ([`Target0`]) and its interrupt ([`Interrupt0`]).
//! - [`SystemTimer`]: the block whole, whose start writes the words that the comparators share,
//!   once, and gives [`Started`].
//!
//! In what order the latch is read and a comparator loaded is
//! `oer-ip-espressif-systimer-access-order`'s, whose traits the devices fulfil.

#[cfg(test)]
extern crate std;

/// What the unit's facts say of each word, for a test's journal.
#[cfg(test)]
pub mod facts {
    include!(concat!(env!("OUT_DIR"), "/words.rs"));
}

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
mod timer;

pub use timer::{
    Alarm, Alarms, Counter, Divisions, Enables, Interrupt0, Interrupt1, Interrupt2, Started,
    SystemTimer, Target0, Target1, Target2,
};
