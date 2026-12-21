#![expect(clippy::cast_possible_truncation, reason = "transmit")]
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

//! Audited storage primitives for radio pipelines.
//!
//! This crate deliberately does not know about a chip, executor, network
//! stack, descriptor layout or allocator. [`DmaRef`] and
//! [`DmaWindowAddress`] name placed DMA objects and buffers; [`VolatileCell`]
//! gives generated memory layouts volatile words. Higher protocol
//! and integration crates use only these safe capabilities. [`zeroed`] gives
//! statics in regions the boot zeroes an initializer that is all zero bytes;
//! [`HandlerCell`] in such a static hands one value to an interrupt handler;
//! [`ClaimCell`] lends one value to one holder at a time, without waiting,
//! until one keeps it for good.
//! [`ContextCell`] lends executor-owned state with a private [`ContextProof`]
//! or checked [`Entered`] proof of an [`ExecutionContext`], refusing nested
//! access without consuming payload. Host contexts keep cells !Send/!Sync.
//! [`signal`] owns the coalesced fact word, task cell and intrusive list;
//! scheduling and interrupt policy stay with its callers.
//! [`RequestSlot`] carries one request at a time from a client to a server
//! and its answer back, in one place and without a lock. [`retained`] holds records in memory
//! that survives a reset, one holder at a time.
//! [`init_in_place!`] initializes a complete struct directly in borrowed
//! storage, cleaning up its initialized fields if construction stops early.
//! [`WakingSpscQueue`] wakes the sole consumer and producer task of an
//! `oer-portable-hand-over` queue through ordinary atomic wakers.
//! [`arena`] gives the custody of buffers the hardware reads or writes: a
//! handle the CPU holds, lent to the hardware and given back only by a
//! release proof.
//! [`Occupied`] is a place that holds a value, the handle that says so; its
//! vacating gives the value and the empty place back.
//! [`StaticPlace`] reserves static backing for short-lived values and pinned
//! futures without extending their input loans.

#[doc(hidden)]
pub extern crate core as __core;

pub mod arena;
mod claim_cell;
mod context_cell;
mod dma_address;
mod dma_bytes;
mod exchange;
mod execution_context;
mod init_in_place;
mod occupied;
mod once_value;
mod request_slot;
pub mod retained;
pub mod signal;
mod volatile_cell;
mod waking_spsc;
pub mod zeroed;

pub use request_slot::{InPlaceClient, InPlaceServer, RequestSlot};

pub use claim_cell::{Claim, ClaimCell, Held, HoldKey, KEYS, KeyOutOfRange};
pub use context_cell::{ContextCell, ContextProof};
pub use dma_address::{DmaLayout, DmaRef, DmaWindow, DmaWindowAddress};
pub use dma_bytes::DmaBytes;
pub use exchange::{Answered, Answering, Asking, Exchange, Reply};
#[cfg(any(test, feature = "test-support"))]
pub use execution_context::HostContext;
pub use execution_context::{Entered, ExecutionContext, Never};
#[doc(hidden)]
pub use init_in_place::__InitField;
pub use occupied::Occupied;
/// The local notify of a queue end: the default of every queue's notifies.
pub use oer_portable_waker::AtomicWaker;
pub use once_value::OnceValue;
pub use volatile_cell::VolatileCell;
pub use waking_spsc::{
    QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSendPermit, WakingSpscSender,
};

mod placed;
pub use placed::{PlaceLoan, Placed, PollPlaced, init_array, poll_placed};
