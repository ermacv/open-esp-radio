#![no_std]
#![expect(clippy::arithmetic_side_effects, reason = "761/6")]

//! Where a value lies and who may enter it there.
//!
//! This crate knows of no chip, executor, network stack or allocator; crates
//! above use its safe capabilities alone. [`zeroed`] gives
//! statics in regions the boot zeroes an initializer that is all zero bytes;
//! [`Place`] gives a static's memory once, for the program's one right to it
//! ([`Rights`]). [`ClaimCell`] lends one value to one holder at a time, without waiting,
//! until one keeps it for good.
//! [`OnceValue`] is written once and lends its value from then on.
//! [`retained`] holds records in memory
//! that survives a reset, one holder at a time.
//! [`Occupied`] is a place that holds a value, the handle that says so: let go, it
//! drops the value, and its vacating gives the value and the empty place back.
//! [`Ground`] is octets that name no type: the empty place of one value after another,
//! whose types no static can name.
//! [`Uncached`] is a borrow whose type says that its value lies in memory that no cache stands before.
//! [`pinned!`] lays a value in a local and pins it there.
//!
//! Memory the hardware reads or writes is `portable/memory/dma`'s, a hand-over
//! between contexts `portable/memory/hand-over`'s.

mod claim_cell;
mod ground;
mod occupied;
mod once_value;
mod pinned;
pub mod retained;
mod right;
mod uncached;
pub mod zeroed;

pub use claim_cell::{Claim, ClaimCell, Held, HoldKey, KEYS, KeyOutOfRange};
pub use ground::Ground;
pub use occupied::Occupied;
pub use once_value::{Asked, OnceValue};
pub use right::{Next, Place, Placed, Program, Right, Rights, Single, Sole};
#[cfg(any(test, feature = "test-support"))]
pub use right::{OfOneTest, Once, Own, Test};
pub use uncached::{Uncached, UncachedRef, UncachedShared, UncachedStatic};
