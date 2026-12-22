//! The asking end of an exchange in the commanding value's place.
//!
//! The console lends its commanding value to a command by `&mut`, and asking
//! spends the asking end until its answer. [`Line`] holds the end in either
//! state, and the call's borrow keeps a second question out.

use core::future::poll_fn;
use core::task::Poll;

use oer_portable_memory_hand_over::exchange::{Asked, Asking};
use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};

/// The asking end, in the state it is in.
enum End<'a, Q, A, N, M> {
    Free(Asking<'a, Q, A, N, M>),
    /// A question is in work: the call's, or one whose call was let go.
    Asked(Asked<'a, Q, A, N, M>),
}

/// The asking end of the exchange with the image's worker, for commands that
/// are lent it one at a time.
pub struct Line<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    /// Absent only inside a poll of [`Self::call`], which changes the state
    /// by giving the end away through `&mut self` and puts it back.
    end: Option<End<'a, Q, A, N, M>>,
}

impl<'a, Q, A, N: QueueNotify, M: QueueNotify> Line<'a, Q, A, N, M> {
    /// The line over an exchange's asking end.
    pub const fn new(end: Asking<'a, Q, A, N, M>) -> Self {
        Self {
            end: Some(End::Free(end)),
        }
    }

    /// Asks `question` and waits for its answer. The answer of a call that was
    /// let go comes first and is dropped, so that no call takes another's.
    pub async fn call(&mut self, question: Q) -> A {
        self.answer().await;
        if let Some(End::Free(end)) = self.end.take() {
            self.end = Some(End::Asked(end.ask(question)));
        }
        loop {
            if let Some(answer) = self.answer().await {
                return answer;
            }
        }
    }

    /// The answer of the question in work, and the end free again; `None` when
    /// it is free already.
    async fn answer(&mut self) -> Option<A> {
        poll_fn(|cx| match self.end.take() {
            Some(End::Asked(asked)) => match asked.poll(cx) {
                Ok((answer, end)) => {
                    self.end = Some(End::Free(end));
                    Poll::Ready(Some(answer))
                }
                Err(asked) => {
                    self.end = Some(End::Asked(asked));
                    Poll::Pending
                }
            },
            free => {
                self.end = free;
                Poll::Ready(None)
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests;
