//! A latch: a set of facts one raiser ORs into one word and one reader takes
//! whole. No lock and no cell: the word's `fetch_or` and `swap` are its only
//! operations, so a raiser above the reader (a handler above its task) never
//! waits for it, and a raise after a take is in the next take.
#![forbid(unsafe_code)]

use core::marker::PhantomData;
use core::sync::atomic::Ordering;

use oer_portable_memory_waker::cell::AtomicU32;

/// A set a latch holds: a value of one word whose union is the OR of its
/// words. `of_word` is given only words that are unions of `word`s, so a set
/// that names fewer than 32 members may keep only its own bits.
pub trait LatchSet: Copy {
    /// The set's word.
    fn word(self) -> u32;
    /// The set of `word`, a union of sets' words.
    fn of_word(word: u32) -> Self;
}

/// A set of an enum's members is what a latch holds, and a word taken from it keeps only
/// the members' bits. Two call these: [`Latch`] and the signal of an interrupt table.
#[expect(
    clippy::disallowed_methods,
    reason = "the latch is the one home of a set's word outside its crate"
)]
impl<M: oer_portable_values_bounded::Member> LatchSet for oer_portable_values_bounded::Set<M> {
    #[inline(always)]
    fn word(self) -> u32 {
        self.latch_word()
    }

    #[inline(always)]
    fn of_word(word: u32) -> Self {
        Self::of_latch_word(word)
    }
}

/// A latch of sets `S`, in its static. [`Latch::split`] gives its two ends
/// once.
pub struct Latch<S> {
    word: AtomicU32,
    set: PhantomData<fn() -> S>,
}

impl<S> Default for Latch<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> Latch<S> {
    /// The latch holding nothing.
    pub const fn new() -> Self {
        Self {
            word: AtomicU32::new(0),
            set: PhantomData,
        }
    }

    /// The raiser's end and the reader's: the static's one split.
    pub fn split(&'static mut self) -> (LatchRaise<S>, LatchTake<S>) {
        let latch: &'static Self = self;
        (LatchRaise { latch }, LatchTake { latch })
    }

    /// The raiser's ends of a table of latches, and the reader's.
    pub fn split_each<const N: usize>(
        latches: &'static mut [Self; N],
    ) -> ([LatchRaise<S>; N], [LatchTake<S>; N]) {
        let latches: &'static [Self; N] = latches;
        (
            latches.each_ref().map(|latch| LatchRaise { latch }),
            latches.each_ref().map(|latch| LatchTake { latch }),
        )
    }
}

/// The raiser's end of a latch. Neither `Copy` nor `Clone`: one raiser.
pub struct LatchRaise<S: 'static> {
    latch: &'static Latch<S>,
}

/// The reader's end of a latch. Neither `Copy` nor `Clone`: one reader.
pub struct LatchTake<S: 'static> {
    latch: &'static Latch<S>,
}

impl<S: LatchSet> LatchRaise<S> {
    /// Add `set` to what the latch holds. What the raiser wrote before it is
    /// seen by the reader whose take holds it (`Release`).
    #[expect(clippy::disallowed_methods, reason = "the latch keeps the set's word")]
    pub fn raise(&self, set: S) {
        // ORDERING: Release: what the raiser wrote before the raise is seen by
        // the reader whose `Acquire` take holds these bits.
        self.latch.word.fetch_or(set.word(), Ordering::Release);
    }
}

impl<S: LatchSet> LatchTake<S> {
    /// Everything raised since the last take, the latch empty again. What a
    /// raiser wrote before its raise is seen after the take (`Acquire`).
    #[expect(clippy::disallowed_methods, reason = "the latch keeps the set's word")]
    pub fn take(&mut self) -> S {
        // ORDERING: Acquire: pairs with each raise's `Release`, so what a
        // raiser wrote before the bits it raised is seen after the take.
        S::of_word(self.latch.word.swap(0, Ordering::Acquire))
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
