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

//! Memory the hardware reads or writes.
//!
//! This crate knows of no chip and no engine: the chip names its window, its
//! layouts and the static that places an arena.
//! [`DmaRef`] and [`DmaWindowAddress`] name placed objects and buffers;
//! [`VolatileCell`] gives generated memory layouts volatile words.
//! [`arena`] gives the custody of buffers the hardware reads or writes: a
//! handle the CPU holds, lent to the hardware and given back only by a
//! release proof.

pub mod arena;
mod dma_address;
mod volatile_cell;

pub use dma_address::{DmaLayout, DmaRef, DmaWindow, DmaWindowAddress};
pub use volatile_cell::VolatileCell;
