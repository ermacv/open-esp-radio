//! An address here is a position in a 32-bit memory address space, the
//! space an RV32 image runs in, and the distances between positions: it is
//! not a network address, neither a MAC address nor an IP address.
//!
//! An [`Address`] is a position in one space, named by its marker: the
//! linked image's ([`Image`], its VMAs) or one section's of a relocatable
//! object ([`Section`], numbered from the section's start, as a relocatable
//! ELF gives its symbols). An [`Offset`] is an offset or an extent: the
//! bytes from one position to a later one in the same space, such as the
//! extent of a function, a section, a symbol or a read, a stack's depth or
//! the size of a variable, a field or a copy. Both are 32 bits wide: everything
//! analysed is RV32, whose addresses wrap at 2^32. A file's wider field
//! becomes an address or an offset at its reader ([`Address::of_field`],
//! [`Offset::of_field`]), which refuses what does not fit. A
//! [`Displacement`] is the signed bytes from one position to another.
//!
//! The arithmetic is three named operations and comparison within one
//! space, nothing else: an address less an address
//! ([`Address::checked_sub`], an offset, or none where the start lies after
//! it), an address and an offset ([`Address::checked_add`], an address,
//! or none past the space) and an address less an offset
//! ([`Address::checked_sub_offset`], an address, or none before the
//! space). Extents have three more: a sum ([`Offset::checked_add`]), a
//! difference ([`Offset::checked_sub`], none where the second is the
//! larger) and a count of copies ([`Offset::checked_mul`]), each none past
//! 32 bits. Neither is an operator: an answer that may be
//! none is not read as plain arithmetic. A branch's target is a register value the machine
//! computes; it becomes an address where it is used as one.
//!
//! Positions of two sections are one type and compare: a reader that
//! meets two sections at once keeps each position beside its section's
//! index, as the ELF reader gives them, and compares positions only of the
//! same index.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

/// The linked image's address space: its VMAs. It is the 32-bit address
/// space the image runs in, its memory-mapped registers included: a
/// register block's base is a position of this space.
#[derive(Clone, Copy, Debug)]
pub enum Image {}

/// One section's address space in a relocatable object, numbered from the
/// section's start. Positions of two sections are this one type; their
/// reader keeps each beside its section's index.
#[derive(Clone, Copy, Debug)]
pub enum Section {}

/// `value` as 32 bits: none where a byte above the low four is not zero.
const fn low_word(value: usize) -> Option<u32> {
    let bytes = value.to_le_bytes();
    let (low, mut high): (&[u8], &[u8]) = match bytes.as_slice().split_at_checked(4) {
        Some(parts) => parts,
        None => (bytes.as_slice(), &[]),
    };
    while let [byte, rest @ ..] = high {
        if *byte != 0 {
            return None;
        }
        high = rest;
    }
    match low {
        [b0, b1, b2, b3] => Some(u32::from_le_bytes([*b0, *b1, *b2, *b3])),
        [b0, b1] => Some(u32::from_le_bytes([*b0, *b1, 0, 0])),
        _ => None,
    }
}

/// A position in the analysed RV32 address space `S`.
pub struct Address<S> {
    value: u32,
    space: PhantomData<S>,
}

/// A field of a file wider than 32 bits, refused where it would become an
/// address or an offset: its name and its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wider {
    pub field: &'static str,
    pub value: u64,
}

impl fmt::Display for Wider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:#x} lies beyond RV32's 32 bits",
            self.field, self.value
        )
    }
}

impl core::error::Error for Wider {}

impl<S> Address<S> {
    /// The position `value`: every 32-bit value is one.
    pub const fn new(value: u32) -> Self {
        Self {
            value,
            space: PhantomData,
        }
    }

    /// The position a file's `field` gives as `value`, refused where it
    /// does not fit 32 bits.
    ///
    /// # Errors
    ///
    /// [`Wider`]: `value` lies beyond `u32::MAX`.
    pub fn of_field(field: &'static str, value: u64) -> Result<Self, Wider> {
        u32::try_from(value)
            .map(Self::new)
            .map_err(|_| Wider { field, value })
    }

    /// The position a host's `usize` gives, such as a register block's base
    /// in a generated table: none where it does not fit 32 bits.
    pub const fn of_usize(value: usize) -> Option<Self> {
        match low_word(value) {
            Some(value) => Some(Self::new(value)),
            None => None,
        }
    }

    /// The bytes from `start` to this position: none where `start` lies
    /// after it.
    pub const fn checked_sub(self, start: Self) -> Option<Offset> {
        match self.value.checked_sub(start.value) {
            Some(bytes) => Some(Offset(bytes)),
            None => None,
        }
    }

    /// The position `offset` bytes after this one: none past the space.
    pub const fn checked_add(self, offset: Offset) -> Option<Self> {
        match self.value.checked_add(offset.0) {
            Some(value) => Some(Self::new(value)),
            None => None,
        }
    }

    /// The position `offset` bytes before this one: none before the space.
    pub const fn checked_sub_offset(self, offset: Offset) -> Option<Self> {
        match self.value.checked_sub(offset.0) {
            Some(value) => Some(Self::new(value)),
            None => None,
        }
    }

    /// The position `displacement` bytes from this one, either way: none
    /// outside the space.
    pub const fn checked_offset_by(self, displacement: Displacement) -> Option<Self> {
        match self.value.checked_add_signed(displacement.0) {
            Some(value) => Some(Self::new(value)),
            None => None,
        }
    }

    /// The position as a record or a file writes it.
    pub const fn get(self) -> u32 {
        self.value
    }
}

impl<S> Clone for Address<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Address<S> {}

impl<S> PartialEq for Address<S> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<S> Eq for Address<S> {}

impl<S> PartialOrd for Address<S> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<S> Ord for Address<S> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value.cmp(&other.value)
    }
}

impl<S> Hash for Address<S> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<S> fmt::Debug for Address<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.value)
    }
}

impl<S> fmt::LowerHex for Address<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.value, f)
    }
}

/// An offset or an extent: the bytes from one position to a later one in
/// the same space.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Offset(u32);

impl Offset {
    /// The bytes of an RV32 word: the stride of a table of words.
    pub const WORD: Self = Self(4);

    /// `bytes` bytes: every 32-bit value is an offset, such as a declared
    /// place in a data object.
    pub const fn new(bytes: u32) -> Self {
        Self(bytes)
    }

    /// The offset a file's `field` gives as `value`, refused where it does
    /// not fit 32 bits.
    ///
    /// # Errors
    ///
    /// [`Wider`]: `value` lies beyond `u32::MAX`.
    pub fn of_field(field: &'static str, value: u64) -> Result<Self, Wider> {
        u32::try_from(value)
            .map(Self)
            .map_err(|_| Wider { field, value })
    }

    /// The offset a host's `usize` gives, such as a length in memory: none
    /// where it does not fit 32 bits.
    pub const fn of_usize(bytes: usize) -> Option<Self> {
        match low_word(bytes) {
            Some(bytes) => Some(Self(bytes)),
            None => None,
        }
    }

    /// The offset as a record or a file writes it.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Both extents together, such as two frames on one stack; none past
    /// 32 bits.
    pub const fn checked_add(self, other: Self) -> Option<Self> {
        match self.0.checked_add(other.0) {
            Some(bytes) => Some(Self(bytes)),
            None => None,
        }
    }

    /// This extent less `other`, such as a stack less its guard; none where
    /// `other` is the larger.
    /// The bytes this extent exceeds `other` by: none where `other` is
    /// larger (what remains to reach a depth).
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    pub const fn checked_sub(self, other: Self) -> Option<Self> {
        match self.0.checked_sub(other.0) {
            Some(bytes) => Some(Self(bytes)),
            None => None,
        }
    }

    /// `count` copies of this extent, such as nested exceptions; none past
    /// 32 bits.
    pub const fn checked_mul(self, count: u32) -> Option<Self> {
        match self.0.checked_mul(count) {
            Some(bytes) => Some(Self(bytes)),
            None => None,
        }
    }
}

/// The signed bytes from a position to another in the same space: a
/// field's displacement from its root, a load's from its base register.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Displacement(i32);

impl Displacement {
    /// `bytes` bytes, after the position where positive, before it where
    /// negative.
    pub const fn new(bytes: i32) -> Self {
        Self(bytes)
    }

    /// The displacement as a record or a command line writes it.
    pub const fn get(self) -> i32 {
        self.0
    }
}

impl fmt::LowerHex for Offset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests;
