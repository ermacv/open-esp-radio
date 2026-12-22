//! Which functions a hart was in: `(samples, ELF files) -> table`.
//!
//! A sampler interrupts a hart on a fixed schedule and tells the address it
//! interrupted, the level, and the interrupted return address. [`Images`]
//! names the functions of the addresses, and [`Table::of`] counts them: one
//! row a function and level, with what was inlined into it and who called it.
//!
//! # What the shares are worth
//!
//! A share is an estimate: of `n` samples a share `p` has the standard error
//! `sqrt(p (1 - p) / n)`, which the table prints for the greatest. And it
//! is one only while no sample was missed by a full queue: a queue fills when
//! the hart is busiest, so what is missed is no random part. Above one missed
//! in a hundred the table has counts and gives no share ([`Table::shares`]).
//!
//! # What a caller is worth
//!
//! The return address register names the caller only in a function that has
//! called nothing since it was entered: a copy, a loop, a leaf. Elsewhere it
//! holds the return from its last call, which lies in the function itself
//! and is counted as no caller; or, after a call that ended in another
//! function's jump, somewhere else.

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

mod images;
mod table;

pub use images::{Images, NamedImage};
pub use table::{Inlined, Missed, Permille, Row, Shares, Table};

use oer_portable_values_address_space::{Address, Image};

/// One tick of a sampler.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub pc: Address<Image>,
    /// The interrupted return address register, where the sampler tells it.
    pub caller: Option<Address<Image>>,
    /// The interrupted code's level.
    pub level: u8,
}

/// What the sampler says of its session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Account {
    /// The ticks of its schedule that came.
    pub ticks: u32,
    /// Those whose sample was left out.
    pub missed: u32,
}

/// The function at an address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Site {
    /// The function the linker placed.
    pub function: String,
    /// The functions inlined into it there, the outermost first; the last is
    /// the one whose source the instruction is of.
    pub inlined: Vec<String>,
}

/// Names the functions of a hart's addresses.
pub trait Code {
    /// The function at `address`; `None` where no code is known.
    ///
    /// # Errors
    ///
    /// The image's debug information cannot be read.
    fn at(&self, address: Address<Image>) -> oer_analysis_elf::Result<Option<Site>>;
}
