//! The asking end of an exchange in the commanding value's place.
//!
//! The console lends its commanding value to a command by `&mut`, and asking
//! spends the asking end until its answer. [`Line`] holds the end in either
//! state, and the call's borrow keeps a second question out.

use core::future::poll_fn;
use core::task::Poll;

use oer_portable_memory_hand_over::exchange::{Asked, Asking, LetGo};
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
    ///
    /// # Errors
    ///
    /// The worker let the question go: it is given back.
    pub async fn call(&mut self, question: Q) -> Result<A, LetGo<Q>> {
        self.came().await;
        #[expect(
            clippy::disallowed_methods,
            reason = "the asking end is given away for the question it asks, and put back"
        )]
        if let Some(End::Free(end)) = self.end.take() {
            self.end = Some(End::Asked(end.ask(question)));
        }
        loop {
            if let Some(came) = self.came().await {
                return came;
            }
        }
    }

    /// What came of the question in work, and the end free again; `None` when
    /// it is free already.
    #[expect(
        clippy::disallowed_methods,
        reason = "a poll gives the asking end away and puts it back before it ends"
    )]
    async fn came(&mut self) -> Option<Result<A, LetGo<Q>>> {
        poll_fn(|cx| match self.end.take() {
            Some(End::Asked(asked)) => match asked.poll(cx) {
                Ok((came, end)) => {
                    self.end = Some(End::Free(end));
                    Poll::Ready(Some(came))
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
