//! A set over the members of one enum: interrupt causes, bands, roles,
//! clock dependencies, ISA extensions; anything a caller combines and
//! tests by name.
//!
//! A member's bit is its place in its enum, given by [`Set::of_place`]
//! alone; no site writes a mask. An enum becomes a set's members through
//! [`members!`](crate::members), which keeps the enum as written, lists
//! its members in order and proves at compile time that each one's place
//! is its position and has a bit. A set's operations are `const fn`, so a
//! set of named members is built in a `const` item.
//!
//! A set's word leaves this crate only for the hand-over's latch
//! (`oer-portable-hand-over`), which keeps it in its atomic word: no crate
//! above `portable/` reads or writes a set's bits.

use core::marker::PhantomData;

use crate::Index;

/// The seal of [`Member`]: implemented by [`members!`](crate::members)
/// alone.
#[doc(hidden)]
pub mod sealed {
    /// An enum [`members!`](crate::members) declared.
    pub trait Sealed {}
}

/// The members of one enum, in their order. Sealed: only
/// [`members!`](crate::members) implements it, so each member's place is
/// its position, proven when built.
pub trait Member: sealed::Sealed + Copy + 'static {
    /// Every member, in its place's order.
    const ALL: &'static [Self];

    /// The member's place in its enum: one of the set's 32 bits.
    fn place(self) -> Index<32>;
}

/// A set of the members of `M`: a bit a member, its place's.
#[derive(Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Set<M> {
    bits: u32,
    members: PhantomData<M>,
}

impl<M> Clone for Set<M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M> Copy for Set<M> {}

impl<M> Default for Set<M> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<M> Set<M> {
    /// The set of no member.
    pub const EMPTY: Self = Self {
        bits: 0,
        members: PhantomData,
    };

    /// The set of the one member at `place`: the one function that gives a
    /// member its bit. The place is below 32 by its type, so the shift is
    /// exact.
    #[doc(hidden)]
    #[must_use]
    pub const fn of_place(place: Index<32>) -> Self {
        Self {
            bits: 1_u32 << place.to_u32(),
            members: PhantomData,
        }
    }

    /// The members of either set.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
            members: PhantomData,
        }
    }

    /// The members of both sets.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self {
            bits: self.bits & other.bits,
            members: PhantomData,
        }
    }

    /// The members of this set that are not in `other`.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self {
            bits: self.bits & !other.bits,
            members: PhantomData,
        }
    }

    /// Whether every member of `other` is in this set.
    #[must_use]
    pub const fn includes(self, other: Self) -> bool {
        self.bits & other.bits == other.bits
    }

    /// Whether the set has no member.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.bits == 0
    }

    /// The set's word, for the hand-over's latch alone: the one reader of a
    /// set's bits outside this crate, inside `portable/`.
    #[doc(hidden)]
    #[must_use]
    pub const fn latch_word(self) -> u32 {
        self.bits
    }
}

impl<M: Member> Set<M> {
    /// The set of every member.
    #[must_use]
    pub const fn all() -> Self {
        // [`members!`] declares one to 32 members: the low byte is the whole
        // count, and the shift is exact.
        let [count, ..] = M::ALL.len().to_le_bytes();
        Self {
            bits: u32::MAX.wrapping_shr(32_u32.wrapping_sub(count as u32)),
            members: PhantomData,
        }
    }

    /// The set of `word`, a union of sets' words the hand-over's latch
    /// kept: its members' bits alone.
    #[doc(hidden)]
    #[must_use]
    pub const fn of_latch_word(word: u32) -> Self {
        Self {
            bits: word & Self::all().bits,
            members: PhantomData,
        }
    }

    /// The set of `member`.
    #[must_use]
    pub fn of(member: M) -> Self {
        Self::of_place(member.place())
    }

    /// The set of `members`.
    #[must_use]
    pub fn of_each(members: impl IntoIterator<Item = M>) -> Self {
        members
            .into_iter()
            .fold(Self::EMPTY, |set, member| set.union(Self::of(member)))
    }

    /// The set of the members whose reading is present: each pair a
    /// generated reader's value and the member it names.
    #[must_use]
    pub fn of_present(readings: impl IntoIterator<Item = (bool, M)>) -> Self {
        readings
            .into_iter()
            .filter(|(present, _)| *present)
            .fold(Self::EMPTY, |set, (_, member)| set.union(Self::of(member)))
    }

    /// Whether `member` is in the set.
    #[must_use]
    pub fn contains(self, member: M) -> bool {
        self.includes(Self::of(member))
    }

    /// The set's members, in their order: a step a member, none for a
    /// place that is not in the set.
    pub fn members(self) -> impl Iterator<Item = M> {
        let mut rest = self.bits & Self::all().bits;
        core::iter::from_fn(move || {
            // An empty word has 128 trailing zeros: no member is there, and
            // the walk ends.
            let place = Index::<129>::trailing_zeros(u128::from(rest));
            let member = M::ALL.get(place.get()).copied()?;
            rest &= rest.wrapping_sub(1);
            Some(member)
        })
    }
}

impl<const COUNT: usize> sealed::Sealed for Index<COUNT> {}

/// An index of a table of at most 32 places is a member: its place is its
/// number. A wider table refuses to build.
impl<const COUNT: usize> Member for Index<COUNT> {
    const ALL: &'static [Self] = {
        if COUNT > 32 {
            panic!("a set has one bit for each of at most 32 places");
        }
        &Self::EVERY
    };

    fn place(self) -> Index<32> {
        const {
            if COUNT > 32 {
                panic!("a set has one bit for each of at most 32 places");
            }
        };
        // Below 32 (checked above): the clamp is exact.
        Index::clamped(self.get())
    }
}

impl<M: Member + core::fmt::Debug> core::fmt::Debug for Set<M> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_set().entries(self.members()).finish()
    }
}

impl<M> core::ops::BitOr for Set<M> {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

/// Make an enum the members of a [`Set`]: the enum as written (its
/// attributes and derives are its own; it is `Copy` and its members carry
/// no data), its members in order, and at compile time the proof that
/// each member's place is its position and that it has one of the 32
/// bits. Its `set()` is the set of one member, a `const fn`.
///
/// ```
/// oer_portable_bounded::members! {
///     #[derive(Clone, Copy, Debug, Eq, PartialEq)]
///     pub enum Band {
///         Low,
///         High,
///     }
/// }
/// const BOTH: oer_portable_bounded::Set<Band> = Band::Low.set().union(Band::High.set());
/// assert!(BOTH.contains(Band::High));
/// ```
///
/// A member out of its place refuses to build:
///
/// ```compile_fail,E0080
/// oer_portable_bounded::members! {
///     #[derive(Clone, Copy)]
///     pub enum Gap {
///         First = 0,
///         Third = 2,
///     }
/// }
/// let _ = Gap::First.set();
/// ```
///
/// An enum of more members than a set's word holds refuses to build:
///
/// ```compile_fail,E0080
/// oer_portable_bounded::members! {
///     #[derive(Clone, Copy)]
///     pub enum Wide {
///         M0, M1, M2, M3, M4, M5, M6, M7, M8, M9, M10, M11, M12, M13, M14, M15, M16, M17, M18, M19, M20, M21, M22, M23, M24, M25, M26, M27, M28, M29, M30, M31, M32,
///     }
/// }
/// let _ = Wide::M0.set();
/// ```
#[macro_export]
macro_rules! members {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $($(#[$member_meta:meta])* $member:ident $(= $value:expr)?),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis enum $name {
            $($(#[$member_meta])* $member $(= $value)?),+
        }

        impl $crate::set::sealed::Sealed for $name {}

        impl $crate::set::Member for $name {
            const ALL: &'static [Self] = &[$(Self::$member),+];

            fn place(self) -> $crate::Index<32> {
                // Below 32: `set` proves every member's place below 32.
                $crate::Index::clamped(self as usize)
            }
        }

        impl $name {
            /// The set of this member alone.
            #[must_use]
            pub const fn set(self) -> $crate::Set<Self> {
                const {
                    let all = <$name as $crate::set::Member>::ALL;
                    if all.len() > 32 {
                        panic!("a set's members have one bit each of 32");
                    }
                    let mut rest = all;
                    let mut position = 0_usize;
                    while let [first, tail @ ..] = rest {
                        if *first as usize != position {
                            panic!("a member's place is its position in its enum");
                        }
                        position += 1;
                        rest = tail;
                    }
                };
                // Below 32 (checked above): the clamp is exact.
                $crate::Set::of_place($crate::Index::clamped(self as usize))
            }
        }
    };
}

#[cfg(test)]
mod tests;
