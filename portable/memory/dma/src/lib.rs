#![expect(clippy::cast_possible_truncation, reason = "the rows no step rewrites")]
#![no_std]
#![expect(clippy::arithmetic_side_effects, reason = "the rows no step rewrites")]

//! Memory the hardware reads or writes.
//!
//! This crate knows of no chip and no engine: the chip names its window, its
//! layouts and the static that places an arena.
//! [`DmaRef`] and [`DmaWindowAddress`] name placed objects and buffers;
//! [`VolatileCell`] gives generated memory layouts volatile words.
//! [`arena`] gives the custody of buffers the hardware reads or writes: a
//! handle the CPU holds, lent to the hardware and given back only by a
//! release proof. [`placed`] is the static the link places in a window,
//! given for its right with its address, which gives the addresses of its parts.

pub mod arena;
mod dma_address;
pub mod placed;
mod volatile_cell;

pub use dma_address::{DmaLayout, DmaRef, DmaWindow, DmaWindowAddress};
pub use volatile_cell::VolatileCell;
