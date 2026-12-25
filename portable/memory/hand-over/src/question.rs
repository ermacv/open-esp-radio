//! A question and its one answer between an asker and the one who answers
//! it, without a lock and without a refusal.
//!
//! The asker holds the one permit to ask ([`Ask`]), made by the split. A
//! question takes it ([`Asker::ask`] gives [`Asked`] for it), and only the
//! answer's take gives it back, so a second question before the answer
//! cannot be written. The answer is `W` words. Each word of the place is
//! written by the side its state names: the answerer while the question is
//! out, the asker after the answer is in.
#![forbid(unsafe_code)]

use core::sync::atomic::Ordering;

use oer_portable_memory_waker::cell::{AtomicU8, AtomicU32};

const IDLE: u8 = 0;
const ASKED: u8 = 1;
const ANSWERED: u8 = 2;

/// The place of one question and its answer of `W` words, in its static.
pub struct Question<const W: usize> {
    state: AtomicU8,
    words: [AtomicU32; W],
}

impl<const W: usize> Default for Question<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const W: usize> Question<W> {
    /// No question out.
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(IDLE),
            words: [const { AtomicU32::new(0) }; W],
        }
    }

    /// The asker's end, the answerer's and the one permit to ask: the
    /// static's one split.
    pub fn split(&'static mut self) -> (Asker<W>, Answerer<W>, Ask) {
        let place: &'static Self = self;
        (Asker { place }, Answerer { place }, Ask(()))
    }
}

/// The one permit to ask. Neither `Copy` nor `Clone`.
#[must_use = "the permit to ask is given back only by an answer"]
pub struct Ask(());

/// A question out: the permit's place until its answer is taken.
#[must_use = "a question's answer gives the permit back"]
pub struct Asked(());

/// The asker's end. Neither `Copy` nor `Clone`: one asker.
pub struct Asker<const W: usize> {
    place: &'static Question<W>,
}

/// The answerer's end. Neither `Copy` nor `Clone`: one answerer.
pub struct Answerer<const W: usize> {
    place: &'static Question<W>,
}

/// The permit of one answer, given with the question.
#[must_use = "a question unanswered stays out"]
pub struct AnswerPermit<'a, const W: usize> {
    place: &'a Question<W>,
}

impl<const W: usize> Asker<W> {
    /// Ask, with the permit: the question is out until its answer is taken.
    pub fn ask(&mut self, ask: Ask) -> Asked {
        let Ask(()) = ask;
        // ORDERING: Release: the asker's loads of the last answer's words come
        // before it, so the answerer, which sees `ASKED` by `Acquire`, writes
        // the next answer after them.
        self.place.state.store(ASKED, Ordering::Release);
        Asked(())
    }

    /// The answer and the permit back, once it is in; the question still
    /// out otherwise.
    ///
    /// # Errors
    ///
    /// Not answered yet: the question, still out.
    pub fn answer(&mut self, asked: Asked) -> Result<([u32; W], Ask), Asked> {
        // ORDERING: Acquire: pairs with the answerer's `Release` store of
        // `ANSWERED`, so the words it stored before are seen by the loads
        // below.
        if self.place.state.load(Ordering::Acquire) != ANSWERED {
            return Err(asked);
        }
        let Asked(()) = asked;
        // ORDERING: Relaxed: the `Acquire` load of `ANSWERED` above orders
        // these loads after the answerer's stores of the words.
        let words = self
            .place
            .words
            .each_ref()
            .map(|word| word.load(Ordering::Relaxed));
        // ORDERING: Release, stronger than it needs: the answerer acts only on
        // `ASKED`, whose `Release` store publishes the loads above; on `IDLE`
        // it reads nothing.
        self.place.state.store(IDLE, Ordering::Release);
        Ok((words, Ask(())))
    }
}

impl<const W: usize> Answerer<W> {
    /// The question, when one is out and not yet answered, with the permit
    /// of its answer.
    pub fn question(&mut self) -> Option<AnswerPermit<'_, W>> {
        // ORDERING: Acquire: pairs with the asker's `Release` store of `ASKED`,
        // so the asker's loads of the previous answer come before the words
        // this side writes.
        (self.place.state.load(Ordering::Acquire) == ASKED)
            .then_some(AnswerPermit { place: self.place })
    }
}

impl<const W: usize> AnswerPermit<'_, W> {
    /// Answer `words`: the answer is in, for the asker to take.
    pub fn answer(self, words: [u32; W]) {
        for (word, value) in self.place.words.iter().zip(words) {
            // ORDERING: Relaxed: the `Release` store of `ANSWERED` below
            // publishes the words.
            word.store(value, Ordering::Relaxed);
        }
        // ORDERING: Release: the words stored above are seen by the asker's
        // `Acquire` load of `ANSWERED`.
        self.place.state.store(ANSWERED, Ordering::Release);
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
