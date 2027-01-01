//! Where the handles of a brand rest between two owners.
//!
//! A [`HandleSet`] has one bit for each buffer an arena may have. A handle put there is its
//! buffer's bit, set; a handle taken is the bit, cleared, and made again with the whole buffer as
//! its span. It is where handles rest and it decides nothing: it has no order, no limit of its own
//! and nothing to refuse, and what is done with a handle that came is its taker's.
//!
//! Any number of owners put, and any number take, on any level and any hart. It wakes nobody: who
//! puts a handle that somebody waits for says so by its own means.

use core::{marker::PhantomData, sync::atomic::Ordering, task::Waker};

#[cfg(not(feature = "loom"))]
use core::sync::atomic::AtomicU32;
#[cfg(feature = "loom")]
use loom::sync::atomic::AtomicU32;

use oer_portable_memory_waker::Waiter;
use oer_portable_values_bounded::Index;

use super::{Brand, Handle, MAX_BUFFERS};

/// A word's bits.
const BITS: usize = u32::BITS as usize;
/// The words of [`MAX_BUFFERS`] bits, which fill them.
const WORDS: usize = MAX_BUFFERS / BITS;
const _: () = {
    if WORDS * BITS != MAX_BUFFERS {
        panic!("the most buffers an arena has fill whole words");
    }
};

/// The handles of `B` at rest: a bit for each buffer.
///
/// A handle of a buffer exists once, or its bit is set, never both: [`put`](Self::put) takes the
/// handle and [`pick`](Self::pick) makes one of the bit that it cleared itself.
pub struct HandleSet<B: Brand> {
    words: [AtomicU32; WORDS],
    waiter: Waiter,
    brand: PhantomData<fn() -> B>,
}

impl<B: Brand> HandleSet<B> {
    /// No handle at rest.
    #[cfg(not(feature = "loom"))]
    pub const fn new() -> Self {
        Self {
            words: [const { AtomicU32::new(0) }; WORDS],
            waiter: Waiter::new(),
            brand: PhantomData,
        }
    }

    /// The same: the model checker's atomics are made at run time.
    #[cfg(feature = "loom")]
    pub fn new() -> Self {
        Self {
            words: core::array::from_fn(|_| AtomicU32::new(0)),
            waiter: Waiter::new(),
            brand: PhantomData,
        }
    }

    /// `handle` rests here from now on.
    #[optimize(speed)] pub fn put(&self, handle: Handle<B>) {
        let (word, bit) = place(handle.index);
        // ORDERING: Release: the taker's acquire of this bit sees what the handle's holder wrote
        // to the buffer and what it did with it before. Nothing is read by it, so no more.
        word.entry(&self.words).fetch_or(bit, Ordering::Release);
    }

    /// One handle that rests here, its span the whole buffer; `None` where none was seen. Which one
    /// is not said.
    ///
    /// A handle put while this looks may be missed: who puts it tells its taker after.
    #[must_use = "a buffer whose handle is let go is out of its arena for good"]
    #[optimize(speed)] pub fn pick(&self) -> Option<Handle<B>> {
        for at in Index::<WORDS>::every() {
            let word = at.entry(&self.words);
            // ORDERING: Relaxed: only where to try; the bit is owned by the clearing below.
            let mut seen = word.load(Ordering::Relaxed);
            // Each turn that takes nothing was another taker's gain, and a bit less to try.
            while seen != 0 {
                let offset = Index::<BITS>::residue(seen.trailing_zeros() as usize);
                let bit = 1 << offset.to_u32();
                // ORDERING: Acquire: pairs with the put's release, so that what was done with the
                // buffer before it rested is done for its next holder. What other buffers' puts
                // and picks did to the word meanwhile are read-modify-writes too, which carry that
                // release on. It publishes nothing: who puts next releases for itself.
                let was = word.fetch_and(!bit, Ordering::Acquire);
                if was & bit != 0 {
                    return Some(Handle::full(buffer(at, offset)));
                }
                seen &= was;
            }
        }
        None
    }

    /// One task waits for a handle that comes to rest here from now on, and `waker` wakes it, once. It looks
    /// again behind this: a handle that came before is not told.
    pub fn wait(&self, waker: &Waker) {
        self.waiter.wait(waker);
    }

    /// A handle came to rest, by a [`put`](Self::put) before this: who waits is woken. Where nobody does, this
    /// reads one word.
    ///
    /// So says also who gives back something else that the same task waits for, beside the handles, and that it
    /// looks for as it looks for them.
    pub fn tell(&self) {
        self.waiter.tell();
    }

    /// How many rest here now: a figure for a record, stale as it is read.
    pub fn resting(&self) -> usize {
        self.words.iter().fold(0, |resting, word| {
            // ORDERING: Relaxed: a count, by which nobody reaches a buffer.
            resting.wrapping_add(word.load(Ordering::Relaxed).count_ones() as usize)
        })
    }
}

#[cfg(not(feature = "loom"))]
impl<B: Brand> Default for HandleSet<B> {
    fn default() -> Self {
        Self::new()
    }
}

/// The word and the bit of the buffer `index`, which is below `COUNT` and so below
/// [`MAX_BUFFERS`]: no residue here changes it.
#[optimize(speed)] fn place(index: u16) -> (Index<WORDS>, u32) {
    let index = usize::from(index);
    let bit = Index::<BITS>::residue(index);
    (Index::residue(index / BITS), 1 << bit.to_u32())
}

/// The buffer of the bit `offset` of the word `at`: [`place`] undone, below [`MAX_BUFFERS`].
#[optimize(speed)] fn buffer(at: Index<WORDS>, offset: Index<BITS>) -> u16 {
    Index::<MAX_BUFFERS>::residue(at.get().wrapping_mul(BITS).wrapping_add(offset.get())).to_u16()
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;

#[cfg(all(test, feature = "loom"))]
mod model;
