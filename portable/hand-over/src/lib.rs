#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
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

//! The hand-over between two contexts that preempt each other: a place in
//! a static, split once into its two ends, each held by its one context.
//! No lock and no waker lives inside: the wake is apart, a pend whose
//! raisers its type names. Four forms (see the README):
//!
//! - [`AffineSpscQueue`]: values moved one way, in order. Its sender may
//!   reserve a slot before it gives up its value.
//! - [`Latch`]: a set of facts ORed in by one raiser and taken whole by
//!   one reader.
//! - [`Question`]: one question and its answer of words; the permit to ask
//!   comes back only with the answer.
//! - [`Circulation`]: a memory's tickets, down by a queue with a value and
//!   up by a latch; neither end refuses, by the brand of a [`Grant`].

#[cfg(test)]
extern crate std;

mod latch;
mod question;
mod queue;

pub use latch::{Latch, LatchRaise, LatchSet, LatchTake};
pub use question::{AnswerPermit, Answerer, Ask, Asked, Asker, Question};
pub use queue::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSendPermit, AffineSpscSender,
    AffineSpscTryReceiveError, AffineSpscTrySendError, Circulating, Circulation, CirculationRaise,
    CirculationReceive, CirculationSend, CirculationTake, Ends, Grant, Ticket, Tickets, Whole,
    generation,
};
