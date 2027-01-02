//! The asking end in its owner's place, asked by `&mut self`.

use core::future::poll_fn;
use core::task::{Context, Poll};

use super::{Asking, LetGo, poll_found};
use crate::AtomicWaker;
use crate::waking::QueueNotify;

/// Whether a question of the line is in work: the call's, or one whose wait was let go.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Work {
    Nothing,
    Out,
}

/// The asking end of an [`Exchange`](super::Exchange), for an owner that asks again and again and may let a wait go.
///
/// Asking spends the end until its answer. Here it stays in its owner's place through that, so a call borrows it, and the
/// borrow keeps a second question out. **A wait that is let go loses neither the end nor the next answer**: its question
/// stays in work, and what comes of it is taken first by whoever asks next, so no call takes another's.
pub struct Line<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    /// It is never moved: a question and an answer go between their places and the caller alone.
    end: Asking<'a, Q, A, N, M>,
    work: Work,
}

impl<'a, Q, A, N: QueueNotify, M: QueueNotify> Line<'a, Q, A, N, M> {
    /// The line over an asking end, no question in work.
    pub const fn new(end: Asking<'a, Q, A, N, M>) -> Self {
        Self {
            end,
            work: Work::Nothing,
        }
    }

    /// Ask `question` and wait for its answer. What comes of an earlier one, whose wait was let go, comes first and is
    /// dropped.
    ///
    /// # Errors
    ///
    /// Nobody answers it: it is given back.
    pub fn call(&mut self, question: Q) -> impl Future<Output = Result<A, LetGo<Q>>> {
        // Apart from the call, which keeps nothing of its own: the question lies in the future once.
        let line = self;
        async move {
            line.rests().await;
            line.puts(question);
            poll_fn(|cx| line.poll_answer(cx)).await
        }
    }

    /// Ask `question` and wait for nothing.
    ///
    /// # Errors
    ///
    /// Another is in work: this one is given back.
    pub fn ask(&mut self, question: Q) -> Result<(), Q> {
        if !self.is_free() {
            return Err(question);
        }
        self.puts(question);
        Ok(())
    }

    /// Lay `question` in its place, which is free: none is in work.
    fn puts(&mut self, question: Q) {
        self.end.puts(question);
        self.work = Work::Out;
    }

    /// Whether no question is in work, nor what came of one left to take.
    pub const fn is_free(&self) -> bool {
        matches!(self.work, Work::Nothing)
    }

    /// Wait until no question is in work. What came of the one that was is dropped.
    pub async fn rests(&mut self) {
        poll_fn(|cx| {
            if self.is_free() {
                return Poll::Ready(());
            }
            self.poll_answer(cx).map(drop)
        })
        .await;
    }

    /// What came of the question in work, for a task that looks as it is woken: ready with `None` where none is in work, and
    /// else `cx` is woken by what comes.
    pub fn poll_came(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<A, LetGo<Q>>>> {
        if self.is_free() {
            return Poll::Ready(None);
        }
        self.poll_answer(cx).map(Some)
    }

    /// What came of the question in work, if something did by now.
    pub fn try_came(&mut self) -> Option<Result<A, LetGo<Q>>> {
        if self.is_free() {
            return None;
        }
        let came = self.end.came()?;
        self.work = Work::Nothing;
        Some(came)
    }

    /// The answer to the question that is in work.
    fn poll_answer(&mut self, cx: &mut Context<'_>) -> Poll<Result<A, LetGo<Q>>> {
        let came = poll_found(&self.end.side.answered, cx, || self.end.came());
        if came.is_ready() {
            self.work = Work::Nothing;
        }
        came
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
