//! A serial NOR flash, as a package, a module or a board carries it beside
//! the SoC: the read commands a command port sends it and those a
//! cache-side port maps its memory by, the register model's type
//! `SPI_NOR_FLASH` (its facts, `../facts/`, rendered by this crate's
//! recipe). It names no chip: the driver that joins it to a chip's blocks
//! is the chip's.
//!
//! Each read is a function of its address and of the length less one of
//! the data it reads (`commands`), and an access a cache-side port writes
//! to read the memory by it (`mapped`); which read a chip sends is its
//! boot's mode, a fact of the chip.
#![no_std]
#![forbid(unsafe_code)]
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

#[cfg(test)]
extern crate std;

include!(concat!(env!("OUT_DIR"), "/device.rs"));

#[cfg(test)]
mod tests;
