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

//! The hand-over between two contexts: a place, split once into its two ends,
//! each held by its one context. No lock lives inside, and the wake is apart: a
//! pend whose raisers its type names, or a notify the composition names. The
//! contexts may preempt each other; [`one_executor`] is for two that do not.
//! The forms (see the README):
//!
//! - [`AffineSpscQueue`]: values moved one way, in order. Its sender may
//!   reserve a slot before it gives up its value.
//! - [`Latch`]: a set of facts ORed in by one raiser and taken whole by
//!   one reader.
//! - [`Question`]: one question and its answer of words; the permit to ask
//!   comes back only with the answer.
//! - [`Circulation`]: a memory's tickets, down by a queue with a value and
//!   up by a latch; neither end refuses, by the brand of a [`Grant`].
//! - [`WakingSpscQueue`]: the queue whose ends wait, each told by a notify.
//! - [`exchange`]: a question and its answer over two such places.
//! - [`RequestSlot`]: one request at a time from a client to a server and its
//!   answer back, in one place the server works in.
//! - [`PriorityWaker`]: the notify of a consumer that may preempt the one that
//!   tells it.

#[cfg(test)]
extern crate std;

pub mod exchange;
mod latch;
pub mod one_executor;
mod priority;
mod question;
mod queue;
mod request_slot;
mod waking;
mod word;

/// The local notify of a queue's end: the default of every queue's notifies.
pub use oer_portable_memory_waker::AtomicWaker;

pub use latch::{Latch, LatchRaise, LatchSet, LatchTake};
pub use priority::PriorityWaker;
pub use question::{AnswerPermit, Answerer, Ask, Asked, Asker, Question};
pub use queue::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSendPermit, AffineSpscSender,
    AffineSpscTryReceiveError, AffineSpscTrySendError, Circulating, Circulation, CirculationRaise,
    CirculationReceive, CirculationSend, CirculationTake, Ends, Grant, Ticket, Tickets, Whole,
    generation,
};
pub use request_slot::{InPlaceClient, InPlaceServer, RequestSlot};
pub use waking::{
    NotifyCell, QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSendPermit,
    WakingSpscSender,
};
pub use word::Word;
