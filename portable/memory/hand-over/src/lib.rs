#![no_std]

//! The hand-over between two contexts: a place, split once into its two ends,
//! each held by its one context. No lock lives inside, and the wake is apart: a
//! pend whose raisers its type names, or a notify the composition names. The
//! contexts may preempt each other; [`one_context`] is for two that do not.
//! The forms (see the README):
//!
//! - [`AffineSpscQueue`]: values moved one way, in order. Its sender may
//!   reserve a slot before it gives up its value.
//! - [`Latch`]: a set of facts ORed in by one raiser and taken whole by
//!   one reader.
//! - [`Circulation`]: tickets, down by a queue with a value and up by another
//!   with an end; neither end refuses, by the brand of a [`Grant`].
//! - [`Lending`]: values lent out, each with a cell of its own as its way home, which
//!   cannot refuse.
//! - [`WakingSpscQueue`]: the queue whose ends wait, each told by a notify.
//! - [`LossyQueue`]: the queue whose sender never waits: what finds no room is counted, and
//!   its receiver says what is worth sending.
//! - [`Standstill`]: one side rests until a time, and the other may hold it still.
//! - [`exchange`]: a question and its answer over two such places; a question that nobody answers
//!   comes back.

#[cfg(test)]
extern crate std;

pub mod exchange;
mod latch;
mod lossy;
pub mod one_context;
mod queue;
mod standstill;
mod waking;
mod waking_latch;
mod word;

#[cfg(all(test, feature = "loom"))]
mod model;

/// The local notify of a queue's end: the default of every queue's notifies.
pub use oer_portable_memory_waker::AtomicWaker;

pub use latch::{Latch, LatchRaise, LatchSet, LatchTake};
pub use lossy::{Came, LossyQueue, LossyReceiver, LossySender, Sent, Wish};
pub use queue::{
    AffineSpscNext, AffineSpscQueue, AffineSpscReceiver, AffineSpscSendPermit, AffineSpscSender,
    AffineSpscTryReceiveError, AffineSpscTrySendError, Circulating, Circulation, CirculationRaise,
    CirculationReceive, CirculationSend, CirculationTake, Ends, Grant, HandedIn, Lender, Lending,
    Lent, Scope, Ticket, Whole, generation,
};
pub use standstill::{Answer, Held, Holder, Question, Rester, Rests, Standstill, Wish as RestWish};
pub use waking::{
    BurstPermit, BurstToAsker, NotifyCell, QueueNotify, WakingSpscQueue, WakingSpscReceiver,
    WakingSpscSendPermit, WakingSpscSender,
};
pub use waking_latch::{WakingLatch, WakingRaise, WakingTake};
pub use word::Word;
