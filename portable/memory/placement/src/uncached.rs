//! Memory that no cache stands before, by the type of its borrow.
//!
//! Code that runs without the cache reads its state through pointers, and nothing that looks at an
//! image sees where a pointer leads. So the place says it: a static that the platform's macro lays
//! in such memory is of a type of its own, and what it gives is an [`Uncached`] or an
//! [`UncachedRef`], which nothing else makes. Code that takes one of them has its state there.
//!
//! The claim is of speed and of waiting, and no memory safety rests on it.

use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};

use crate::{Ground, Place, Placed, Right};

/// A static in memory that is not cached, given once for the right `N` as a [`Place`] is. The
/// platform's macro declares it, which names the section.
pub struct UncachedStatic<N, T>(Place<N, T>);

impl<N, T> UncachedStatic<N, T> {
    /// The static, with `value` in it: for the macro that names its section alone.
    #[doc(hidden)]
    pub const fn placed(value: T) -> Self {
        Self(Place::new(value))
    }

    /// The value, for the right that this place names.
    pub fn take(&'static self, right: Right<N>) -> Uncached<'static, T>
    where
        N: Placed,
    {
        Uncached(self.0.take(right))
    }
}

/// A static in memory that is not cached, which everybody may read. The platform's macro declares
/// it.
pub struct UncachedShared<T>(T);

impl<T: Sync> UncachedShared<T> {
    /// The static, with `value` in it: for the macro that names its section alone.
    #[doc(hidden)]
    pub const fn placed(value: T) -> Self {
        Self(value)
    }

    /// Its borrow.
    pub const fn shared(&'static self) -> UncachedRef<T> {
        UncachedRef(&self.0)
    }
}

/// The one borrow of a value that lies in memory that is not cached.
///
/// Another borrow is none:
///
/// ```compile_fail,E0423
/// use oer_portable_memory_placement::Uncached;
/// let mut anywhere = 0_u32;
/// let claimed = Uncached(&mut anywhere);
/// ```
#[derive(Debug)]
pub struct Uncached<'p, T>(&'p mut T);

impl<'p, T> Uncached<'p, T> {
    /// The borrow itself, for who keeps the value there and has asked for its place.
    pub const fn into_mut(self) -> &'p mut T {
        self.0
    }

    /// The same for as long as this is borrowed.
    pub const fn again(&mut self) -> Uncached<'_, T> {
        Uncached(self.0)
    }

    /// A test's own value: a computer's model of the code has no such memory.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn host(value: &'p mut T) -> Self {
        Self(value)
    }
}

impl<'p, const N: usize> Uncached<'p, Ground<N>> {
    /// The empty place of a `T` on this ground ([`Ground::lay`]).
    pub const fn lay<T>(self) -> Uncached<'p, MaybeUninit<T>> {
        Uncached(self.0.lay())
    }
}

impl<T> Deref for Uncached<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0
    }
}

impl<T> DerefMut for Uncached<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0
    }
}

/// A shared borrow, for the program's life, of a value that lies in memory that is not cached.
#[derive(Debug)]
pub struct UncachedRef<T: 'static>(&'static T);

impl<T> UncachedRef<T> {
    /// A test's own value: a computer's model of the code has no such memory.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn host(value: &'static T) -> Self {
        Self(value)
    }
}

impl<T> Clone for UncachedRef<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for UncachedRef<T> {}

impl<T> Deref for UncachedRef<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0
    }
}

#[cfg(test)]
mod tests;
