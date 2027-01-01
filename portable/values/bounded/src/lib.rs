//! What is closed when it compiles: a number below a bound, a length of at
//! most one, a number of exactly a width of bits, and a set of an enum's
//! named members; each made only by a
//! checked constructor, a field cut by its geometry or a conversion that
//! loses nothing. The register code takes
//! its array indices from here, and the sans-IO layers their bounded
//! values (a priority of sixteen, the last word of a chunk), so a bound
//! proven once crosses every layer as a type. Beside them [`copy`], the
//! block copy of the shorter of two lengths.

#![no_std]
#![forbid(unsafe_code)]

use core::num::NonZeroUsize;

pub mod bits;
mod copy;
mod length;
mod octet;
mod row;
pub mod set;

pub use copy::copy;
pub use length::{Length, LengthError};
pub use octet::IndexOctet;
pub use row::{Entries, Filled, Row, RowIndex};
pub use set::{Member, Set};

/// A number below `COUNT`: an element of a register array, or any number
/// the type bounds (a lane, the last word of a chunk, a table entry).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Index<const COUNT: usize>(usize);

/// An index outside its array.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndexError {
    /// The refused index.
    pub index: usize,
    /// The array's element count.
    pub count: usize,
}

impl<const COUNT: usize> Index<COUNT> {
    /// The index `index`, if it is below `COUNT`.
    pub const fn new(index: usize) -> Result<Self, IndexError> {
        if index < COUNT {
            Ok(Self(index))
        } else {
            Err(IndexError {
                index,
                count: COUNT,
            })
        }
    }

    /// The index `I`, checked at compile time: the bound itself refuses
    /// to build (`tests/ui/constant_at_the_bound.rs`).
    pub const fn constant<const I: usize>() -> Self {
        const {
            if !(I < COUNT) {
                panic!("the index lies inside the array");
            }
        };
        Self(I)
    }

    /// The index as a number below `COUNT`.
    pub const fn get(self) -> usize {
        self.0
    }

    /// The number as a byte: every number below `COUNT` is one, checked
    /// where it is monomorphized (`tests/ui/a_byte_of_a_wider_bound.rs`).
    pub const fn to_u8(self) -> u8 {
        const {
            if COUNT > 1 << 8 {
                panic!("every number below the bound is a byte");
            }
        };
        // Below 256 (checked above): the low byte is the whole number.
        let [byte, ..] = self.0.to_le_bytes();
        byte
    }

    /// The number as a 16-bit word: every number below `COUNT` is one,
    /// checked where it is monomorphized.
    pub const fn to_u16(self) -> u16 {
        const {
            if COUNT > 1 << 16 {
                panic!("every number below the bound is a 16-bit word");
            }
        };
        // Below 2^16 (checked above): the low two bytes are the whole
        // number.
        let [b0, b1, ..] = self.0.to_le_bytes();
        u16::from_le_bytes([b0, b1])
    }

    /// The number as a 32-bit word: every number below `COUNT` is one,
    /// checked where it is monomorphized.
    pub const fn to_u32(self) -> u32 {
        const {
            if COUNT as u64 > 1 << 32 {
                panic!("every number below the bound is a 32-bit word");
            }
        };
        // Below 2^32 (checked above): the low four bytes are the whole
        // number, on a 32- or a 64-bit target.
        let [b0, b1, b2, b3, ..] = self.0.to_le_bytes();
        u32::from_le_bytes([b0, b1, b2, b3])
    }

    /// Every index below `COUNT`, in order. The walk counts and builds nothing;
    /// [`Self::array`] is for who wants them all at once.
    pub fn every() -> impl DoubleEndedIterator<Item = Self> + ExactSizeIterator + Clone {
        (0..COUNT).map(Self)
    }

    /// Every index below `COUNT` in an array, each at its own position: what a
    /// table is made of, an entry a place. A walk is [`Self::every`]'s.
    pub fn array() -> [Self; COUNT] {
        core::array::from_fn(Self)
    }

    /// The number of ones in `word`, when every such number (at most 64)
    /// is below `COUNT`. A smaller bound refuses to build:
    ///
    /// ```compile_fail,E0080
    /// let ones = oer_portable_values_bounded::Index::<64>::ones(7);
    /// # let _ = ones;
    /// ```
    pub const fn ones(word: u64) -> Self {
        const {
            if COUNT <= u64::BITS as usize {
                panic!("every count of a word's ones is below the bound");
            }
        };
        // At most 64: the low byte is the whole number.
        let [byte, ..] = word.count_ones().to_le_bytes();
        Self(byte as usize)
    }

    /// The length of `word`'s run of ones from its lowest bit, when every
    /// such number (at most 64) is below `COUNT`. A smaller bound refuses to
    /// build:
    ///
    /// ```compile_fail,E0080
    /// let run = oer_portable_values_bounded::Index::<64>::trailing_ones(7);
    /// # let _ = run;
    /// ```
    pub const fn trailing_ones(word: u64) -> Self {
        const {
            if COUNT <= u64::BITS as usize {
                panic!("every run of a word's ones is below the bound");
            }
        };
        // At most 64: the low byte is the whole number.
        let [byte, ..] = word.trailing_ones().to_le_bytes();
        Self(byte as usize)
    }

    /// The number of zeros below `word`'s lowest one, 128 for an empty
    /// word, when every such number (at most 128) is below `COUNT`. A
    /// smaller bound refuses to build:
    ///
    /// ```compile_fail,E0080
    /// let zeros = oer_portable_values_bounded::Index::<128>::trailing_zeros(8);
    /// # let _ = zeros;
    /// ```
    pub const fn trailing_zeros(word: u128) -> Self {
        const {
            if COUNT <= u128::BITS as usize {
                panic!("every count of a word's trailing zeros is below the bound");
            }
        };
        // At most 128: the low byte is the whole number.
        let [byte, ..] = word.trailing_zeros().to_le_bytes();
        Self(byte as usize)
    }

    /// `value`'s remainder by `COUNT`. A bound of zero has none and refuses
    /// to build:
    ///
    /// ```compile_fail,E0080
    /// let index = oer_portable_values_bounded::Index::<0>::residue(7);
    /// # let _ = index;
    /// ```
    pub fn residue(value: usize) -> Self {
        Self(value % Self::LENGTH)
    }

    /// The first index. A bound of zero has none and refuses to build.
    pub const FIRST: Self = {
        if COUNT == 0 {
            panic!("the bound is not zero");
        }
        Self(0)
    };

    /// The table's length as the divisor of a read: not zero.
    const LENGTH: NonZeroUsize = match NonZeroUsize::new(COUNT) {
        Some(length) => length,
        None => panic!("the bound is not zero"),
    };

    /// The index after this one; `None` past the last.
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) if next < COUNT => Some(Self(next)),
            _ => None,
        }
    }

    /// The index before this one; `None` at the first.
    pub const fn previous(self) -> Option<Self> {
        match self.0.checked_sub(1) {
            Some(previous) => Some(Self(previous)),
            None => None,
        }
    }

    /// `amount` indices on, wrapping at `COUNT`: a ring's walk.
    #[must_use]
    pub fn advance(self, amount: usize) -> Self {
        let amount = amount % Self::LENGTH;
        // `self.0 < COUNT`, so `COUNT - self.0` does not wrap.
        let remaining = COUNT.wrapping_sub(self.0);
        Self(if amount >= remaining {
            amount.wrapping_sub(remaining)
        } else {
            self.0.wrapping_add(amount)
        })
    }

    /// The index before, wrapping at `COUNT`: a ring's step back.
    #[must_use]
    pub const fn retreat(self) -> Self {
        Self(if self.0 == 0 {
            COUNT.wrapping_sub(1)
        } else {
            self.0.wrapping_sub(1)
        })
    }

    /// How many indices on `end` lies around the ring, below `COUNT`.
    #[must_use]
    pub const fn distance_to(self, end: Self) -> usize {
        if end.0 >= self.0 {
            end.0.wrapping_sub(self.0)
        } else {
            COUNT.wrapping_sub(self.0).wrapping_add(end.0)
        }
    }

    /// The index `value`, or the last one past the bound. A bound of zero
    /// has no last index and refuses to build.
    pub const fn clamped(value: usize) -> Self {
        let last = const {
            if COUNT == 0 {
                panic!("the bound is not zero");
            }
            COUNT - 1
        };
        Self(if value > last { last } else { value })
    }

    /// The same index under a bound `WIDER` at least as large; a narrower
    /// one refuses to build.
    pub const fn widen<const WIDER: usize>(self) -> Index<WIDER> {
        const {
            if WIDER < COUNT {
                panic!("a wider bound holds every index of this one");
            }
        };
        Index(self.0)
    }

    /// The index without its table's length, for a value that is given out and names none:
    /// [`RowIndex::within`] is the way back.
    #[must_use]
    pub const fn erased(self) -> RowIndex {
        RowIndex::of(self.0)
    }

    /// The index under a bound `COARSE` that divides `COUNT` evenly, each of
    /// its indices covering `COUNT / COARSE` of these. Any other bound
    /// refuses to build.
    pub fn coarse<const COARSE: usize>(self) -> Index<COARSE> {
        let step = const {
            if COARSE == 0 || !COUNT.is_multiple_of(COARSE) {
                panic!("a coarse bound divides this one evenly");
            }
            match NonZeroUsize::new(COUNT / COARSE) {
                Some(step) => step,
                None => panic!("a coarse index covers at least one index"),
            }
        };
        Index(self.0 / step)
    }

    /// The entry of `table` at this index, by value; [`Self::entry`] reads
    /// it.
    pub fn read<T: Copy>(self, table: &[T; COUNT]) -> T {
        *self.entry(table)
    }

    /// The entry of `table` at this index. The index is reduced below the
    /// table's length where it is read, so the read has no bounds check and
    /// no panic path.
    ///
    /// A table of another length than the bound is refused:
    ///
    /// ```compile_fail,E0308
    /// let index = oer_portable_values_bounded::Index::<4>::FIRST;
    /// let entry = index.entry(&[0_u8; 5]);
    /// # let _ = entry;
    /// ```
    #[expect(
        clippy::indexing_slicing,
        reason = "the index is reduced below the table's length, a nonzero constant"
    )]
    pub fn entry<T>(self, table: &[T; COUNT]) -> &T {
        &table[self.0 % Self::LENGTH]
    }

    /// The entry of `table` at this index, to write; reduced as
    /// [`Self::entry`] is.
    #[expect(
        clippy::indexing_slicing,
        reason = "the index is reduced below the table's length, a nonzero constant"
    )]
    pub fn slot<T>(self, table: &mut [T; COUNT]) -> &mut T {
        &mut table[self.0 % Self::LENGTH]
    }

    /// The entry of `table` at this index, to write, and those before and behind it, to read beside it.
    ///
    /// ```
    /// use oer_portable_values_bounded::Index;
    /// let mut table = [1, 2, 3, 4];
    /// let (this, [before, behind]) = Index::<4>::constant::<1>().apart(&mut table);
    /// *this = before.iter().chain(behind).sum();
    /// assert_eq!(table, [1, 8, 3, 4]);
    /// ```
    #[expect(
        clippy::indexing_slicing,
        clippy::disallowed_methods,
        reason = "the index is reduced below the table's length, so what begins at it has one entry at least"
    )]
    pub fn apart<T>(self, table: &mut [T; COUNT]) -> (&mut T, [&[T]; 2]) {
        let (before, rest) = table.split_at_mut(self.0 % Self::LENGTH);
        let (this, behind) = rest.split_at_mut(1);
        (&mut this[0], [before, behind])
    }

    /// The index a number of `WIDTH` bits names, when the width's every
    /// value is an index: `COUNT` is `2^WIDTH`, checked where it is
    /// monomorphized. Another bound refuses to build:
    ///
    /// ```compile_fail,E0080
    /// use oer_portable_values_bounded::{bits::U32, Index};
    /// let index = Index::<31>::of_number(U32::<5>::constant::<3>());
    /// # let _ = index;
    /// ```
    pub const fn of_number<const WIDTH: u32>(number: bits::U32<WIDTH>) -> Self {
        const {
            if !(WIDTH < usize::BITS && COUNT == 1 << WIDTH) {
                panic!("the bound is two to the number's width");
            }
        };
        // The number is below `2^WIDTH`, which is `COUNT`, a `usize`.
        Self(number.get() as usize)
    }

    /// The byte `value`, if it is below `COUNT`.
    pub const fn try_from_byte(value: u8) -> Option<Self> {
        if (value as usize) < COUNT {
            Some(Self(value as usize))
        } else {
            None
        }
    }

    /// The byte `value`, when every byte is below `COUNT`. A smaller bound
    /// refuses to build:
    ///
    /// ```compile_fail,E0080
    /// let index = oer_portable_values_bounded::Index::<255>::from_byte(7);
    /// # let _ = index;
    /// ```
    pub const fn from_byte(value: u8) -> Self {
        const {
            if COUNT < 256 {
                panic!("every byte is below the bound");
            }
        };
        Self(value as usize)
    }
}

#[cfg(test)]
mod tests;

/// MEASURE (tasks/766, 13): 0, as the product; 1, an access point without HE; 2, HE PPDUs without packet padding.
pub static MEASURE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// MEASURE: the padding's word as the MAC's last start left it.
pub static SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
