//! The count of the chip's starts, in reset-retained memory: the words the bootstrap
//! writes beside the boot's stage word ([`crate::boot_stage`]), right below it, and the
//! runtime reads.
//!
//! A start ends without a word where a watchdog expired, the supply fell or the
//! bootstrap itself failed. So the starts are counted and not their ends: the bootstrap
//! raises the number as soon as it holds the core beside the harts, which could write this
//! memory, and keeps the stage it found, which is where the start before this one ended.
//! The bootstrap alone writes these words. A start that ends before that is not counted.
//!
//! A word is checked by itself, since a reset may come between two of them and other
//! words have another writer: it lies beside its complement ([`checked`]). Memory without
//! power, all zeroes among it, holds none.

use core::num::NonZeroU32;

use crate::boot_stage::BootStage;

/// The number of a start since the count began, from one on.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Start(NonZeroU32);

impl Start {
    /// The first of a count: the memory held none before it.
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    /// The start `number` names; zero names none.
    pub const fn new(number: u32) -> Option<Self> {
        match NonZeroU32::new(number) {
            Some(number) => Some(Self(number)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The start after this one. After the last number the count begins anew.
    pub const fn next(self) -> Self {
        match self.0.checked_add(1) {
            Some(next) => Self(next),
            None => Self::FIRST,
        }
    }

    /// The start before this one; the first has none.
    pub const fn before(self) -> Option<Self> {
        match self.0.get().checked_sub(1) {
            Some(before) => Self::new(before),
            None => None,
        }
    }
}

/// `word` as retained memory holds it, beside its complement.
pub const fn checked(word: u32) -> [u32; 2] {
    [word, !word]
}

/// The word [`checked`] wrote, or none where memory holds anything else.
pub const fn read(held: [u32; 2]) -> Option<u32> {
    let [word, complement] = held;
    if complement == !word {
        Some(word)
    } else {
        None
    }
}

/// The bootstrap's words: this start's number, checked, and the stage found.
pub type StartWords = [u32; 3];

/// The words of the start that finds `held` and the stage `found`: its number is the
/// next, or the first where `held` is none.
pub const fn started(held: StartWords, found: Option<BootStage>) -> StartWords {
    let [number, complement, _] = held;
    let start = match read([number, complement]) {
        Some(number) => match Start::new(number) {
            Some(last) => last.next(),
            None => Start::FIRST,
        },
        None => Start::FIRST,
    };
    let [number, complement] = checked(start.get());
    let found = match found {
        Some(stage) => stage.word(),
        None => 0,
    };
    [number, complement, found]
}

/// This start's number, as the bootstrap wrote it; none where no bootstrap of this
/// contract did.
pub const fn number(held: StartWords) -> Option<Start> {
    let [number, complement, _] = held;
    match read([number, complement]) {
        Some(number) => Start::new(number),
        None => None,
    }
}

/// The stage the start before this one reached last; none where memory held none.
pub const fn found(held: StartWords) -> Option<BootStage> {
    let [_, _, found] = held;
    BootStage::read(found)
}

#[cfg(test)]
mod tests {
    use super::{Start, StartWords, checked, found, number, read, started};
    use crate::boot_stage::BootStage;

    #[test]
    fn each_start_has_the_next_number_and_keeps_where_the_last_one_ended() {
        let mut held: StartWords = [0; 3];
        for (count, stage) in [
            (1, None),
            (2, Some(BootStage::RuntimeEntered)),
            (3, Some(BootStage::Psram)),
        ] {
            held = started(held, stage);
            assert_eq!(number(held).map(Start::get), Some(count));
            assert_eq!(found(held), stage);
        }
    }

    #[test]
    fn a_count_that_memory_does_not_hold_begins_anew() {
        let [seven, complement] = checked(7);
        for torn in [
            [0; 3],
            [u32::MAX; 3],
            [seven, 0, 0],
            [seven, complement ^ 1, 0],
            [0, !0, 0],
        ] {
            assert_eq!(number(torn), None, "{torn:x?}");
            assert_eq!(number(started(torn, None)), Some(Start::FIRST));
        }
        assert_eq!(read(checked(0)), Some(0), "a word that is zero is one");
    }

    #[test]
    fn the_number_after_the_last_is_the_first() {
        let last = Start::new(u32::MAX).unwrap();
        assert_eq!(last.next(), Start::FIRST);
        assert_eq!(Start::FIRST.before(), None);
        assert_eq!(Start::FIRST.next().before(), Some(Start::FIRST));
    }
}
