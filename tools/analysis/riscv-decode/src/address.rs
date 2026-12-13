//! Positions in an analysed RV32 address space and the distances in code
//! between them.
//!
//! An [`Address`] is a position in one space, named by its marker: the
//! linked image's ([`Image`], its VMAs) or one section's of a relocatable
//! object ([`Section`], numbered from the section's start, as a relocatable
//! ELF gives its symbols). An [`Offset`] is the bytes from one position to
//! a later one in the same space. Both are 32 bits wide: everything
//! analysed is RV32, whose addresses wrap at 2^32. A file's wider field
//! becomes an address or an offset at its reader ([`Address::of_field`],
//! [`Offset::of_field`]), which refuses what does not fit.
//!
//! The arithmetic is an address less an address (an offset, or none where
//! the right one lies after the left), an address and an offset (an
//! address, or none past the space), and comparison within one space;
//! nothing else. A branch's target is a register value the machine
//! computes; it becomes an address where it is used as one.
//!
//! Positions of two sections are one type and compare: a reader that
//! meets two sections at once keeps each position beside its section's
//! index, as the ELF reader gives them, and compares positions only of the
//! same index.

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;
use core::ops::{Add, Sub};

use crate::Length;

/// The linked image's address space: its VMAs.
#[derive(Clone, Copy, Debug)]
pub enum Image {}

/// One section's address space in a relocatable object, numbered from the
/// section's start. Positions of two sections are this one type; their
/// reader keeps each beside its section's index.
#[derive(Clone, Copy, Debug)]
pub enum Section {}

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

    /// The position as a record or a file writes it.
    pub const fn get(self) -> u32 {
        self.value
    }
}

impl<S> Sub for Address<S> {
    type Output = Option<Offset>;

    /// The bytes from `start` to `self`: none where `start` lies after it.
    fn sub(self, start: Self) -> Option<Offset> {
        self.value.checked_sub(start.value).map(Offset)
    }
}

impl<S> Add<Offset> for Address<S> {
    type Output = Option<Self>;

    /// The position `offset` bytes after `self`: none past the space.
    fn add(self, offset: Offset) -> Option<Self> {
        self.value.checked_add(offset.0).map(Self::new)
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

/// The bytes from one position to a later one in the same space.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Offset(u32);

impl Offset {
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

    /// The offset as a record or a file writes it.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<Length> for Offset {
    /// An instruction's length: the offset of the next one.
    fn from(length: Length) -> Self {
        Self(match length {
            Length::Bits16 => 2,
            Length::Bits32 => 4,
        })
    }
}

impl fmt::LowerHex for Offset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests;
