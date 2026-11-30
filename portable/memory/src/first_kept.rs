//! The first word kept: one keeper offers words, the first offered after the
//! slot is empty is kept, and one reader takes it, which empties the slot.
//! The keeper's answer says which: the word kept, or a word kept earlier
//! still there. No lock and no cell: two atomic words, each written by one
//! side, so a keeper above the reader (a handler above its task) never
//! waits for it.
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The slot, in its static. [`FirstKept::split`] gives its two ends once.
#[derive(Default)]
pub struct FirstKept {
    word: AtomicU32,
    /// Written `true` by the keeper alone, after the word; `false` by the
    /// reader alone, after reading it.
    full: AtomicBool,
}

/// What an offer did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "an offer says whether the word was kept"]
pub enum Kept {
    /// The slot was empty: the word is kept now, until the reader takes it.
    Now,
    /// A word kept earlier is still there: this one is not kept.
    Earlier,
}

impl FirstKept {
    /// The empty slot.
    pub const fn new() -> Self {
        Self {
            word: AtomicU32::new(0),
            full: AtomicBool::new(false),
        }
    }

    /// The keeper's end and the reader's: the static's one split.
    pub fn split(&'static mut self) -> (KeepFirst, TakeKept) {
        let slot: &'static Self = self;
        (KeepFirst { slot }, TakeKept { slot })
    }
}

/// The keeper's end. Neither `Copy` nor `Clone`: one keeper.
pub struct KeepFirst {
    slot: &'static FirstKept,
}

/// The reader's end. Neither `Copy` nor `Clone`: one reader.
pub struct TakeKept {
    slot: &'static FirstKept,
}

impl KeepFirst {
    /// Keep `word` if the slot is empty. Only the keeper writes the word, and
    /// only while the slot is empty: the reader does not read it then.
    pub fn offer(&mut self, word: u32) -> Kept {
        if self.slot.full.load(Ordering::Acquire) {
            return Kept::Earlier;
        }
        self.slot.word.store(word, Ordering::Relaxed);
        self.slot.full.store(true, Ordering::Release);
        Kept::Now
    }
}

impl TakeKept {
    /// The kept word, the slot empty again; `None` when nothing is kept.
    /// Only the reader empties the slot, after its read of the word, so the
    /// keeper writes no word the reader is reading.
    pub fn take(&mut self) -> Option<u32> {
        if !self.slot.full.load(Ordering::Acquire) {
            return None;
        }
        let word = self.slot.word.load(Ordering::Relaxed);
        self.slot.full.store(false, Ordering::Release);
        Some(word)
    }
}

#[cfg(test)]
mod tests;
