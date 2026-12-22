#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::multiple_unsafe_ops_per_block,
        clippy::mem_forget,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(clippy::arithmetic_side_effects, reason = "transmit")]

//! Where a value lies and who may enter it there.
//!
//! This crate knows of no chip, executor, network stack or allocator; crates
//! above use its safe capabilities alone. [`zeroed`] gives
//! statics in regions the boot zeroes an initializer that is all zero bytes;
//! [`ClaimCell`] lends one value to one holder at a time, without waiting,
//! until one keeps it for good.
//! [`ContextCell`] lends executor-owned state with a private [`ContextProof`]
//! or checked [`Entered`] proof of an [`ExecutionContext`], refusing nested
//! access without consuming payload. Host contexts keep cells !Send/!Sync.
//! [`signal`] owns the coalesced fact word, task cell and intrusive list;
//! scheduling and interrupt policy stay with its callers.
//! [`retained`] holds records in memory
//! that survives a reset, one holder at a time.
//! [`Occupied`] is a place that holds a value, the handle that says so; its
//! vacating gives the value and the empty place back.
//!
//! Memory the hardware reads or writes is `portable/memory/dma`'s, a hand-over
//! between contexts `portable/memory/hand-over`'s.

mod claim_cell;
mod context_cell;
mod execution_context;
mod occupied;
mod once_value;
pub mod retained;
pub mod signal;
pub mod zeroed;

pub use claim_cell::{Claim, ClaimCell, Held, HoldKey, KEYS, KeyOutOfRange};
pub use context_cell::{ContextCell, ContextProof};
#[cfg(any(test, feature = "test-support"))]
pub use execution_context::HostContext;
pub use execution_context::{Entered, ExecutionContext, Never};
pub use occupied::Occupied;
pub use once_value::OnceValue;
