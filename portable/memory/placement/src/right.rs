//! The rights of one program to its places.
//!
//! A program has a series of rights ([`Rights`]), each of a type of its own, and a
//! static names the right it is given for ([`Place`]). So its memory is given once
//! with no flag, no refusal and no panic: there is one right of each type.
//!
//! ```
//! use oer_portable_memory_placement::{Next, Place, Program, Rights};
//! type Counts = Program;
//! type Line = Next<Counts>;
//! static COUNTS: Place<Counts, [u32; 4]> = Place::new([0; 4]);
//! static LINE: Place<Line, [u8; 80]> = Place::new([b' '; 80]);
//!
//! fn start(rights: Rights<Program>) -> (&'static mut [u32; 4], &'static mut [u8; 80]) {
//!     let (counts, rights) = rights.next();
//!     let (line, _rest) = rights.next();
//!     (COUNTS.take(counts), LINE.take(line))
//! }
//! ```

use core::cell::UnsafeCell;
use core::marker::PhantomData;

use bytemuck::Zeroable;

/// Whose a right is: invariant, so no other's stands for it.
type Of<N> = PhantomData<fn(N) -> N>;

/// The first right of a program's series.
#[derive(Debug)]
pub enum Program {}

/// The one after `N`.
#[derive(Debug)]
pub struct Next<N>(Of<N>);

/// A type of which one value at most comes to be in the life of a program: whoever
/// holds it holds a right. A [`Right`] of the program's own series is one.
///
/// # Safety
///
/// No code makes a second value of the type, whatever became of the first.
#[expect(unsafe_code, reason = "that a value is single is its maker's contract")]
pub unsafe trait Single {}

#[expect(unsafe_code, reason = "a program's series gives each right once")]
// SAFETY: `N` is of the program's own series (sealed), which begins once and gives
// each right once.
unsafe impl<N: Placed> Single for Right<N> {}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Program {}
    impl<N: Sealed> Sealed for super::Next<N> {}
}

/// A right of the program's own series, which alone opens a [`Place`]: of each
/// there is one. No other type is of it:
///
/// ```compile_fail,E0277
/// struct Mine;
/// impl oer_portable_memory_placement::Placed for Mine {}
/// ```
pub trait Placed: sealed::Sealed {}
impl<N: sealed::Sealed> Placed for N {}

/// One right. It is used up by what it opens, and nothing copies it:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_placement::{Place, Program, Right};
/// static PLACE: Place<Program, u32> = Place::new(0);
/// fn twice(right: Right<Program>) {
///     PLACE.take(right);
///     PLACE.take(right);
/// }
/// ```
///
/// Nobody makes one by hand:
///
/// ```compile_fail,E0423
/// use oer_portable_memory_placement::{Program, Right};
/// let right: Right<Program> = Right(core::marker::PhantomData);
/// ```
#[derive(Debug)]
#[must_use = "what a dropped right opens stays shut"]
pub struct Right<N>(Of<N>);

/// The rights from `N` on. A step uses the series up, so no right comes twice:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_placement::{Program, Rights};
/// fn twice(rights: Rights<Program>) {
///     let first = rights.next();
///     let again = rights.next();
/// }
/// ```
#[derive(Debug)]
#[must_use = "the rights after a dropped series are lost"]
pub struct Rights<N>(Of<N>);

impl Rights<Program> {
    /// The program's series, from its beginning.
    ///
    /// ```compile_fail,E0133
    /// let rights = oer_portable_memory_placement::Rights::begin();
    /// ```
    ///
    /// # Safety
    ///
    /// It is called once at most in the life of a program: two series would open
    /// each place twice.
    #[expect(unsafe_code, reason = "a program's series begins once by contract")]
    pub const unsafe fn begin() -> Self {
        Self(PhantomData)
    }
}

impl<N> Rights<N> {
    /// Right `N`, and those after it.
    pub const fn next(self) -> (Right<N>, Rights<Next<N>>) {
        (Right(PhantomData), Rights(PhantomData))
    }
}

/// The memory of a static, given for right `N` once.
///
/// The right of another place does not open it:
///
/// ```compile_fail,E0308
/// use oer_portable_memory_placement::{Next, Place, Program, Right};
/// static SECOND: Place<Next<Program>, u32> = Place::new(0);
/// fn first(right: Right<Program>) {
///     SECOND.take(right);
/// }
/// ```
///
/// A value made here lies in the image whole, unless all of it is zero or
/// uninitialized: one word that is not sends the static to the initialized data.
/// [`zeroed`](crate::zeroed::zeroed) makes a value that costs the image nothing.
#[derive(Zeroable)]
#[zeroable(bound = "T: Zeroable")]
pub struct Place<N, T> {
    value: UnsafeCell<T>,
    of: Of<N>,
}

#[expect(unsafe_code, reason = "the place gives its value for its one right")]
// SAFETY: a shared place offers no access but `take` and `share`, which give the value to
// one caller in the program's life. The value was made by the compiler or by the boot's
// zeroes and by no thread; handing the `&'static mut T` or the `Sole<T>` on needs
// `T: Send` by the ordinary rules. `ZeroedStatic` rests on the same argument.
unsafe impl<N, T> Sync for Place<N, T> {}

impl<N, T> Place<N, T> {
    /// The place, with `value` in it.
    pub const fn new(value: T) -> Self {
        Self {
            value: UnsafeCell::new(value),
            of: PhantomData,
        }
    }

    /// The value, for the right this place names.
    #[expect(unsafe_code, reason = "the one right gives the only reference")]
    #[expect(
        clippy::mut_from_ref,
        reason = "the right is used up here, and there is one"
    )]
    pub fn take(&'static self, right: Right<N>) -> &'static mut T
    where
        N: Placed,
    {
        drop(right);
        // SAFETY: `N` is of the program's own series, which begins once and gives
        // each right once, so one `Right<N>` exists in the program's life. It is
        // used up here: of all places that name `N`, this one call gives a
        // reference to a value, and it is the only one to it.
        unsafe { &mut *self.value.get() }
    }

    /// The value, for the right this place names, where hardware writes it too: shared from
    /// here on, since an exclusive reference would promise that nobody else writes it.
    #[expect(unsafe_code, reason = "the one right gives the only reference")]
    pub fn share(&'static self, right: Right<N>) -> Sole<T>
    where
        N: Placed,
    {
        drop(right);
        // SAFETY: as in `take`: the one right is used up here, so no exclusive reference
        // to the value exists or will be made.
        Sole(unsafe { &*self.value.get() })
    }
}

/// The one reference to a place's value, shared though nobody else
/// has it: whoever else writes the value, a device, breaks no promise of it.
/// What the value lets a shared reference change (a volatile cell), its holder
/// changes.
///
/// It is not copied, so there stays one:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_placement::Sole;
/// fn both(one: Sole<u32>) {
///     let other = one;
///     let _both = (one, other);
/// }
/// ```
pub struct Sole<T: 'static>(&'static T);

#[expect(unsafe_code, reason = "the one reference goes where its value may")]
// SAFETY: a `Sole` is made only for its place's one right (`Place::share`), or of an
// exclusive reference given up for it (`host`), and is neither
// `Clone` nor `Copy`; `deref` lends no longer than it is borrowed, and
// `into_ref` ends it. So the value has no other reference on the thread it
// leaves, and sending it is sending the value. A test's `beside` leaves others,
// of a value that is `Sync`.
unsafe impl<T: Send> Send for Sole<T> {}

impl<T> Sole<T> {
    /// A test's own value, whose exclusive reference is given up.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn host(value: &'static mut T) -> Self {
        Self(value)
    }

    /// A test's own value, which its model of a device has beside the holder.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn beside(value: &'static T) -> Self
    where
        T: Sync,
    {
        Self(value)
    }

    /// The reference itself, which stays on its thread unless `T: Sync`.
    pub const fn into_ref(self) -> &'static T {
        self.0
    }
}

impl<T> core::ops::Deref for Sole<T> {
    type Target = T;

    #[optimize(speed)] fn deref(&self) -> &T {
        self.0
    }
}

/// A test's own series, told from others by its type `T`.
///
/// It opens no place, so a second one of a type breaks no memory: it is two rights
/// of one name in one test, that test's own mistake. A test makes its places on its
/// heap.
///
/// ```compile_fail,E0277
/// use oer_portable_memory_placement::{Place, Right, Test};
/// struct Mine;
/// static PLACE: Place<Test<Mine>, u32> = Place::new(0);
/// fn open(right: Right<Test<Mine>>) {
///     PLACE.take(right);
/// }
/// ```
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
pub struct Test<T>(Of<T>);

#[cfg(any(test, feature = "test-support"))]
impl<T> Rights<Test<T>> {
    /// The series of the test that `T` names.
    pub const fn of_a_test() -> Self {
        Self(PhantomData)
    }
}

/// What a test has once in its program: a series of rights of its own, which opens places.
///
/// [`own_series!`](crate::own_series!) declares it.
#[cfg(any(test, feature = "test-support"))]
pub trait Once: 'static {
    /// Whether the series was begun: one static of the type's own.
    const BEGUN: &'static core::sync::atomic::AtomicBool;
}

/// The series of `T`, which begins once in the life of the test's program and opens places as
/// the program's own does.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
pub struct Own<T>(Of<T>);

#[cfg(any(test, feature = "test-support"))]
impl<T: Once> sealed::Sealed for Own<T> {}

#[cfg(any(test, feature = "test-support"))]
impl<T: Once> Rights<Own<T>> {
    /// The series, from its beginning.
    ///
    /// # Panics
    ///
    /// It was begun before: two series would open each place twice.
    pub fn of_one_test() -> Self {
        // ORDERING: Relaxed: nothing is published with it, one swap alone answers `false`.
        let begun = T::BEGUN.swap(true, core::sync::atomic::Ordering::Relaxed);
        assert!(!begun, "a test begins its own series once");
        Self(PhantomData)
    }
}

/// A right that a test takes of a series of its own: the first.
#[cfg(any(test, feature = "test-support"))]
pub trait OfOneTest: Placed + Sized {
    /// The right.
    ///
    /// # Panics
    ///
    /// The series was begun before.
    fn right() -> Right<Self>;
}

#[cfg(any(test, feature = "test-support"))]
impl<T: Once> OfOneTest for Own<T> {
    fn right() -> Right<Self> {
        Rights::<Self>::of_one_test().next().0
    }
}

/// Declares the types whose series of rights a test begins once
/// ([`Rights::of_one_test`](crate::Rights::of_one_test)).
#[cfg(any(test, feature = "test-support"))]
#[macro_export]
macro_rules! own_series {
    ($($vis:vis $name:ident;)*) => {$(
        $vis enum $name {}

        impl $crate::Once for $name {
            const BEGUN: &'static ::core::sync::atomic::AtomicBool = {
                static BEGUN: ::core::sync::atomic::AtomicBool =
                    ::core::sync::atomic::AtomicBool::new(false);
                &BEGUN
            };
        }
    )*};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Claim, ClaimCell, OnceValue, zeroed};
    use core::mem::MaybeUninit;
    use static_assertions::assert_not_impl_any;

    /// The one series of this test program: no other test begins one.
    #[test]
    fn a_place_gives_the_value_it_was_made_with_and_keeps_what_is_written() {
        type Counts = Program;
        type Blocks = Next<Counts>;
        type Kept = Next<Blocks>;
        type Said = Next<Kept>;
        static COUNTS: Place<Counts, [u32; 2]> = Place::new([3, 4]);
        // Neither `Send` nor made of zeroes by its type: the place asks for none.
        static BLOCKS: Place<Blocks, MaybeUninit<*const u8>> = Place::new(MaybeUninit::uninit());
        #[expect(unsafe_code, reason = "the test program's one series")]
        // SAFETY: this test alone begins a series, and it runs once.
        let rights = unsafe { Rights::begin() };
        let (counts, rights) = rights.next();
        let (blocks, rights) = rights.next();
        let (kept, rights) = rights.next();
        let (said, _rest) = rights.next();
        let counts = COUNTS.take(counts);
        assert_eq!(*counts, [3, 4]);
        counts[0] += 1;
        assert_eq!(*counts, [4, 4]);
        assert!(blocks_of(BLOCKS.take(blocks)).is_null());
        // A cell its right filled lends as one that was asked.
        let cell = ClaimCell::<u32, Right<Kept>>::new();
        assert_eq!(cell.lend(|_| ()), Err(Claim::Empty));
        cell.fill(kept, 7);
        assert_eq!(cell.lend(|value| core::mem::replace(value, 8)), Ok(7));
        assert_eq!(cell.take(), Ok(8));
        assert_eq!(cell.take(), Err(Claim::Kept));
        let once = OnceValue::<u32, Right<Said>>::new();
        assert_eq!((once.is_requested(), once.get()), (false, None));
        let said: &u32 = once.publish(said, 9);
        assert_eq!(
            (once.is_requested(), once.get()),
            (true, Some(said)),
            "what it gives is what every reader finds"
        );
        assert!(once.get().is_some_and(|read| core::ptr::eq(read, said)));
    }

    crate::own_series! { Shared; Written; Twice; }

    #[test]
    fn a_shared_place_is_written_through_its_one_reference() {
        use core::sync::atomic::{AtomicU32, Ordering};
        static WORDS: Place<Own<Shared>, [AtomicU32; 4]> = Place::new(zeroed::zeroed());
        let words = WORDS.share(Own::right());
        words[1].store(7, Ordering::Relaxed);
        assert_eq!(words.into_ref()[1].load(Ordering::Relaxed), 7);
    }

    #[test]
    fn a_write_from_outside_leaves_a_shared_place_whole() {
        static WORD: Place<Own<Written>, UnsafeCell<u32>> = Place::new(UnsafeCell::new(0));
        let value = WORD.share(Own::right());
        // The device's own way to the place, made of the static and not of what it gave.
        let device = WORD.value.get().cast::<u32>();
        // The holder writes first: an exclusive reference above it would be in
        // use from here, and the device's write would end it.
        #[expect(unsafe_code, reason = "the holder's write of its cell")]
        // SAFETY: one thread, and no exclusive reference to the word.
        unsafe {
            value.get().write_volatile(3);
        }
        #[expect(unsafe_code, reason = "the test is the device")]
        // SAFETY: the static's own word; no reference to it is live over the
        // write but the holder's, whose word is a cell.
        unsafe {
            device.write_volatile(5);
        }
        #[expect(unsafe_code, reason = "the holder's read of its cell")]
        // SAFETY: one thread, and no exclusive reference to the word.
        let read = unsafe { value.get().read_volatile() };
        assert_eq!(read, 5);
    }

    #[test]
    #[should_panic(expected = "a test begins its own series once")]
    fn a_tests_own_series_does_not_begin_twice() {
        let _first = Rights::<Own<Twice>>::of_one_test();
        let _second = Rights::<Own<Twice>>::of_one_test();
    }

    fn blocks_of(place: &mut MaybeUninit<*const u8>) -> *const u8 {
        *place.write(core::ptr::null())
    }

    #[test]
    fn a_place_is_the_boots_zeroes_when_its_value_is() {
        let place: Place<Program, [u8; 16]> = zeroed::zeroed();
        assert_eq!(place.value.into_inner(), [0; 16]);
    }

    // A place gives its memory for its right without a look at a flag: a second one
    // would give it twice.
    assert_not_impl_any!(Right<()>: Clone, Copy, Default);

    // A second series would give each right twice.
    assert_not_impl_any!(Rights<()>: Clone, Copy, Default);

    // It is sent as the value is: a second one would stay behind on the thread the
    // value left, and a value that stays on its thread stays with it.
    assert_not_impl_any!(Sole<()>: Clone, Copy);
    assert_not_impl_any!(Sole<*mut ()>: Send);
}
