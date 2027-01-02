//! A linker script as typed rows, checked and rendered.
//!
//! A script is a list of [`Item`]s: directives, the regions of memory with
//! their attributes, blocks of output sections, symbols and assertions.
//! Every row carries its [`Source`], the fact it states and the file that
//! holds it, which the rendered text names in a comment before the row.
//!
//! The engine chooses nothing. An output section names its region and its
//! [`Requirement`] of memory; [`check`] refuses a section whose region's
//! attributes do not meet it, naming both facts. An output section's
//! address and load address are derived from its [`Place`] and [`Load`]:
//! one that follows takes the end of the latest thing the script put in
//! its region, aligned to its alignments and its inputs' own; a copied
//! range's first member loads after the latest thing loaded into its load
//! region, aligned to the copy's step; a range's later members take the
//! region's location counter, and the linker keeps the range's load offset.
//! A block that the linker inserts into another script's
//! (`INSERT AFTER`) holds only such later members, between an opening and
//! a closing section of that script.
//!
//! The engine names no chip, family or vendor: what the regions are, what
//! a section requires and where it lies are the caller's rows. Its one
//! fixed part is what every linked ELF holds and no memory takes: the
//! debugging sections, the toolchain's comment and frame records and the
//! symbol tables ([`fixed`]), rendered at the end of every entry script.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod check;
mod expr;
pub mod fixed;
mod render;

#[cfg(test)]
mod tests;

use alloc::{boxed::Box, string::String, vec::Vec};

pub use check::{Error, Refusal, check};
pub use expr::{Expr, Op};
pub use render::render;

/// The fact a row states and the file that holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    pub fact: String,
    pub file: String,
}

impl Source {
    pub fn new(fact: impl Into<String>, file: impl Into<String>) -> Self {
        Self {
            fact: fact.into(),
            file: file.into(),
        }
    }
}

/// What a region allows, or what a section needs, of reading, writing and
/// executing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    R,
    Rw,
    Rx,
    Rwx,
}

impl Access {
    fn writes(self) -> bool {
        matches!(self, Self::Rw | Self::Rwx)
    }

    fn executes(self) -> bool {
        matches!(self, Self::Rx | Self::Rwx)
    }

    /// Whether it allows everything `need` needs.
    pub fn grants(self, need: Self) -> bool {
        (self.writes() || !need.writes()) && (self.executes() || !need.executes())
    }

    pub(crate) fn letters(self) -> &'static str {
        match self {
            Self::R => "R",
            Self::Rw => "RW",
            Self::Rx => "RX",
            Self::Rwx => "RWX",
        }
    }
}

/// A region of memory: its bounds, what it allows and the properties its
/// facts give it (that a bus master reaches it, that it survives a reset,
/// that it is cached), each a name the caller's facts define.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Region {
    pub name: String,
    pub origin: u64,
    pub length: u64,
    pub access: Access,
    pub properties: Vec<String>,
    pub source: Source,
}

/// What a section's consumer requires of the memory it lies in: an access
/// and properties the region must have and must not have.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Requirement {
    pub access: Access,
    pub present: Vec<String>,
    pub absent: Vec<String>,
    pub source: Source,
}

/// Where an output section lies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Place {
    /// After the latest thing the script put in its region, or a copied
    /// range's location counter for a range's later member.
    Follows,
    /// At its region's origin.
    Origin,
    /// At an address the facts fix.
    At(Expr),
}

/// The kind of a range of output sections the entry treats as one span.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Range {
    /// Loaded elsewhere and copied to where it lies.
    Copied,
    /// Neither loaded nor copied.
    Zeroed,
}

/// What an output section's bytes are and where they are loaded from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Contents {
    /// Loaded where it lies.
    InPlace,
    /// The first member of a range loaded into `into` and copied to where
    /// it lies, loaded on the copy's `step`.
    Copied { into: String, step: Expr },
    /// Neither loaded nor copied: zeroed or kept by its owner. It opens a
    /// zeroed range.
    Zeroed,
    /// A later member of the range of this kind before it.
    Continues(Range),
}

impl Contents {
    /// The kind of range it opens or continues; none for a section loaded
    /// in place.
    pub fn range(&self) -> Option<Range> {
        match self {
            Self::InPlace => None,
            Self::Copied { .. } => Some(Range::Copied),
            Self::Zeroed => Some(Range::Zeroed),
            Self::Continues(range) => Some(*range),
        }
    }
}

/// One statement inside an output section.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Statement {
    /// Input sections by name patterns, of every file.
    Inputs(Vec<String>),
    /// One input section of one file, by its exact names: what an
    /// analysis of a link selects.
    Selected { file: String, section: String },
    /// The statements of a file that the linker finds on its search path, which its writer makes
    /// for one link: what it has not, no check here sees.
    Include(String, Source),
    /// A symbol's definition.
    Symbol(Symbol),
    /// `. = ALIGN(alignment)`, for the reader its source names.
    Align(Expr, Source),
    /// `. = value`.
    Dot(Expr, Source),
    /// A 32-bit word of data (`LONG`).
    Word(Expr, Source),
    /// A byte of data (`BYTE`).
    Byte(Expr, Source),
}

/// A symbol and its value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub value: Expr,
    pub source: Source,
}

impl Symbol {
    /// The symbol at the location counter: `name = ABSOLUTE(.)`.
    pub fn here(name: impl Into<String>, source: Source) -> Self {
        Self {
            name: name.into(),
            value: Expr::Dot.absolute(),
            source,
        }
    }
}

/// An output section that takes memory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Output {
    pub name: String,
    pub region: String,
    pub place: Place,
    pub contents: Contents,
    /// Its owners' alignments of its address, beside its inputs' own.
    pub align: Vec<Expr>,
    pub body: Vec<Statement>,
    pub requirement: Requirement,
    pub source: Source,
}

/// An entry of a block of output sections.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    Output(Box<Output>),
    /// A section of metadata that takes no memory, at address 0 (`INFO`).
    Info {
        name: String,
        /// Zeros before its first input.
        begins: u32,
        source: Source,
    },
    /// A section the linker keeps unallocated as its inputs are, at
    /// address 0: the debugging sections and the symbol tables.
    Unallocated {
        name: String,
        source: Source,
    },
    /// Input sections the link drops.
    Discard {
        inputs: Vec<String>,
        source: Source,
    },
    /// A symbol between sections.
    Symbol(Symbol),
}

/// Where the linker puts a block of another script's: after or before an
/// output section of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Insert {
    After(String),
    Before(String),
}

/// A block of output sections (`SECTIONS`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sections {
    pub entries: Vec<Entry>,
    /// Where the linker puts it in another script's, or `None` for a block
    /// of the script's own order.
    pub insert: Option<Insert>,
}

/// A directive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Directive {
    Arch(String),
    Entry(String),
    Extern(String),
    Include(String),
}

/// A linker assertion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Assert {
    pub condition: Expr,
    pub message: String,
    pub source: Source,
}

/// A row of a script.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Item {
    Directive(Directive, Source),
    Memory(Vec<Region>),
    Sections(Sections),
    Symbol(Symbol),
    Assert(Assert),
}

/// Whether a script is what the linker is given (`-T`) or a part an entry
/// includes or the linker inserts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// An entry: it ends with the [`fixed`] part.
    Entry,
    Part,
}

/// A script: its first comment (who writes it), its kind and its rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Script {
    pub header: String,
    pub kind: Kind,
    pub items: Vec<Item>,
}
