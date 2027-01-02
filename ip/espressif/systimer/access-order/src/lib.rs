#![no_std]
#![forbid(unsafe_code)]

//! The order in which the words of Espressif's system timer are reached, without a register:
//! the atoms are its block's (`oer-ip-espressif-systimer-block`), which fulfils the traits here.
//!
//! - The counter: its read by every context ([`read`], [`count`]) over a [`CounterLatch`], and
//!   the types of its axis ([`Count`], [`Counts`], [`Rate`]).
//! - The counter's way forward by a time in which it stood ([`forward`]), over its [`CounterLoad`].
//! - A comparator as a one-shot alarm: its target's words ([`AlarmTarget`]), its interrupt's
//!   ([`AlarmPart`]), and what a load comes to ([`arm`], [`silence`]).
//!
//! How fast the counter steps is its chip's to say. When a target is loaded, and which hart has
//! which comparator, is its user's.

#[cfg(test)]
extern crate std;

mod alarm;
mod counter;

pub use alarm::{AlarmPart, AlarmTarget, Loaded, NEAR, arm, silence};
pub use counter::{
    Count, CounterLatch, CounterLoad, Counts, Forwarded, LATCH_SETTLE_POLLS, LEAST_FORWARD,
    LatchStuck, READ_ROUNDS, Rate, Stepped, Unverified, check, count, forward, read,
};
