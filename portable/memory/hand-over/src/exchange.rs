//! One question in work at a time between an asking task and an answering
//! task, and its one answer back.
//!
//! An [`Exchange`] is two places of depth one: questions one way, answers the
//! other. It splits into the asking end ([`Asking`]) and the answering end
//! ([`Answering`]), each held by its one task.
//!
//! **Each end is spent while a question is in work.** Asking takes the asking
//! end and gives [`Asked`], which offers nothing but the answer, and the answer
//! comes with the end. The answering end gives each question with its
//! [`Reply`], which is that end while it owes the answer: answering consumes it
//! and gives the end back. So a second question before the answer, a second
//! question taken before the first is answered, and an answer without a question
//! do not compile, and both places are free whenever they are written: nothing
//! waits for room, and nothing is refused.
//!
//! The question of a [`Reply`] that is dropped is never answered, and its asker
//! waits: whoever takes a question answers it.
//!
//! The ends wake through their notifies: `N` the answering end's (a question
//! arrived), `M` the asking end's (its answer arrived). [`AtomicWaker`] is the
//! default; which one an end takes says [`QueueNotify`].

use core::future::poll_fn;
use core::task::{Context, Poll};

use crate::queue::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use oer_portable_memory_waker::AtomicWaker;

use crate::waking::QueueNotify;

/// The two places, for questions `Q` and answers `A`. The composition places
/// it once and splits it once.
pub struct Exchange<Q, A, N = AtomicWaker, M = AtomicWaker> {
    questions: AffineSpscQueue<Q, 1>,
    answers: AffineSpscQueue<A, 1>,
    asked: N,
    answered: M,
}

impl<Q, A> Exchange<Q, A> {
    /// An exchange whose two ends wake through ordinary wakers.
    pub const fn new() -> Self {
        Self::with_notifies(AtomicWaker::new(), AtomicWaker::new())
    }
}

impl<Q, A> Default for Exchange<Q, A> {
    fn default() -> Self {
        Self::new()
    }
}

/// The two ends of one exchange, as [`Exchange::split`] gives them.
pub type Ends<'a, Q, A, N, M> = (Asking<'a, Q, A, N, M>, Answering<'a, Q, A, N, M>);

impl<Q, A, N: QueueNotify, M: QueueNotify> Exchange<Q, A, N, M> {
    /// An exchange whose answering end wakes through `asked`, and whose
    /// asking end through `answered`.
    pub const fn with_notifies(asked: N, answered: M) -> Self {
        Self {
            questions: AffineSpscQueue::new(),
            answers: AffineSpscQueue::new(),
            asked,
            answered,
        }
    }

    /// The asking end and the answering end, nothing in work: what an earlier
    /// pair of ends left in the places is dropped here.
    pub fn split(&mut self) -> Ends<'_, Q, A, N, M> {
        let (question, asked) = self.questions.split();
        let (answer, answered) = self.answers.split();
        drop((asked.try_receive(), answered.try_receive()));
        (
            Asking {
                questions: question,
                answers: answered,
                asked: &self.asked,
                answered: &self.answered,
            },
            Answering {
                questions: asked,
                answers: answer,
                asked: &self.asked,
                answered: &self.answered,
            },
        )
    }
}

/// Takes the value of `place` once it is there.
fn poll_arrived<T, N: QueueNotify>(
    place: &AffineSpscReceiver<'_, T, 1>,
    notify: &N,
    cx: &mut Context<'_>,
) -> Poll<T> {
    // ORDERING: the registration, then the test of the place; the other side
    // puts the value, then notifies. Both the registration (`Acquire`) and the
    // notify (`Release`) change the waker's one word by a read-modify-write, so
    // one of them is first in it. The notify first: the registration acquires
    // what it released, and the test below finds the value. The registration
    // first: the notify takes this waker and wakes it. A test before the
    // registration would lose the value put between them, and its notify, which
    // found no waker. No fence is needed: nothing is decided from two words. A
    // level's line keeps its pend, whenever it came.
    notify.register(cx);
    match place.try_receive() {
        Ok(value) => Poll::Ready(value),
        Err(_) => Poll::Pending,
    }
}

/// Whether a value lies in `place`, which stays there.
fn poll_there<T, N: QueueNotify>(
    place: &AffineSpscReceiver<'_, T, 1>,
    notify: &N,
    cx: &mut Context<'_>,
) -> Poll<()> {
    // ORDERING: the registration, then the test, as in `poll_arrived`.
    notify.register(cx);
    if place.is_empty() {
        Poll::Pending
    } else {
        Poll::Ready(())
    }
}

/// The asking end, no question of its in work.
#[must_use = "the asking end is the only way to ask"]
pub struct Asking<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    questions: AffineSpscSender<'a, Q, 1>,
    answers: AffineSpscReceiver<'a, A, 1>,
    asked: &'a N,
    answered: &'a M,
}

impl<'a, Q, A, N: QueueNotify, M: QueueNotify> Asking<'a, Q, A, N, M> {
    /// Asks `question`. The end is spent until the answer comes.
    ///
    /// ```compile_fail,E0382
    /// use oer_portable_memory_hand_over::exchange::Exchange;
    /// let mut exchange = Exchange::<u8, u8>::new();
    /// let (asking, _answering) = exchange.split();
    /// let first = asking.ask(1);
    /// let second = asking.ask(2);
    /// drop((first, second));
    /// ```
    pub fn ask(self, question: Q) -> Asked<'a, Q, A, N, M> {
        // The place is free: this end came back with the last question's answer.
        self.questions.send_in_turn(question);
        self.asked.notify();
        Asked { end: self }
    }
}

/// An answer, with the asking end it gives back.
pub type Given<'a, Q, A, N, M> = (A, Asking<'a, Q, A, N, M>);

/// The asking end while its question is in work.
#[must_use = "the answer gives the asking end back"]
pub struct Asked<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    end: Asking<'a, Q, A, N, M>,
}

impl<'a, Q, A, N: QueueNotify, M: QueueNotify> Asked<'a, Q, A, N, M> {
    /// The answer and the asking end, once it is there.
    ///
    /// # Errors
    ///
    /// No answer yet: the question stays in work, and `cx` is woken by its
    /// answer.
    pub fn poll(self, cx: &mut Context<'_>) -> Result<Given<'a, Q, A, N, M>, Self> {
        match poll_arrived(&self.end.answers, self.end.answered, cx) {
            Poll::Ready(answer) => Ok((answer, self.end)),
            Poll::Pending => Err(self),
        }
    }

    /// The answer and the asking end, if it is there now.
    ///
    /// # Errors
    ///
    /// No answer yet: the question stays in work.
    pub fn try_answered(self) -> Result<Given<'a, Q, A, N, M>, Self> {
        match self.end.answers.try_receive() {
            Ok(answer) => Ok((answer, self.end)),
            Err(_) => Err(self),
        }
    }

    /// Waits until the answer lies in its place, without taking it: a task that waits
    /// for something else beside it, its deadline, takes it by [`Self::try_answered`].
    /// Let go, it has taken nothing.
    pub async fn arrived(&mut self) {
        poll_fn(|cx| poll_there(&self.end.answers, self.end.answered, cx)).await;
    }

    /// The answer and the asking end, waited for.
    pub async fn answered(self) -> Given<'a, Q, A, N, M> {
        let Self { end } = self;
        let answer = poll_fn(|cx| poll_arrived(&end.answers, end.answered, cx)).await;
        (answer, end)
    }
}

/// The answering end: each question with the right to answer it.
pub struct Answering<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    questions: AffineSpscReceiver<'a, Q, 1>,
    answers: AffineSpscSender<'a, A, 1>,
    asked: &'a N,
    answered: &'a M,
}

impl<'q, Q, A, N: QueueNotify, M: QueueNotify> Answering<'q, Q, A, N, M> {
    /// Waits until a question lies in its place, without taking it: a task that
    /// waits for something else beside it takes the question where it uses it
    /// ([`Self::next`], which then ends at once).
    pub async fn arrived(&mut self) {
        poll_fn(|cx| poll_there(&self.questions, self.asked, cx)).await;
    }

    /// The next question and its [`Reply`], if one lies in its place now: for a context
    /// that has no executor and looks by itself.
    pub fn try_next(&mut self) -> Option<(Q, Reply<'_, 'q, Q, A, N, M>)> {
        let question = self.questions.try_receive().ok()?;
        Some((question, Reply { end: self }))
    }

    /// The next question and its [`Reply`], once the asker asks. The reply
    /// borrows this end: no next question before it is consumed. A call let
    /// go before a question came has taken nothing.
    ///
    /// ```compile_fail,E0499
    /// use oer_portable_memory_hand_over::exchange::Exchange;
    /// async fn two_in_work() {
    ///     let mut exchange = Exchange::<u8, u8>::new();
    ///     let (_asking, mut answering) = exchange.split();
    ///     let (_, first) = answering.next().await;
    ///     let (_, second) = answering.next().await;
    ///     drop((first, second));
    /// }
    /// ```
    ///
    /// A reply comes only from here: an answer without a question does not
    /// compile.
    ///
    /// ```compile_fail,E0451
    /// use oer_portable_memory_hand_over::exchange::Reply;
    /// fn forged() -> Reply<'static, 'static, u8, u8> {
    ///     Reply { end: todo!() }
    /// }
    /// ```
    pub async fn next(&mut self) -> (Q, Reply<'_, 'q, Q, A, N, M>) {
        let question = poll_fn(|cx| poll_arrived(&self.questions, self.asked, cx)).await;
        (question, Reply { end: self })
    }
}

/// The answering end while it owes the answer of one question.
#[must_use = "answer the question: its asker waits for it"]
pub struct Reply<'e, 'q, Q, A, N = AtomicWaker, M = N> {
    end: &'e mut Answering<'q, Q, A, N, M>,
}

impl<'e, 'q, Q, A, N: QueueNotify, M: QueueNotify> Reply<'e, 'q, Q, A, N, M> {
    /// Answers the question, and gives the end back for the next one. A task
    /// that keeps the end itself lets it go.
    pub fn answer(self, answer: A) -> &'e mut Answering<'q, Q, A, N, M> {
        let Self { end } = self;
        // The place is free: the question came after the last answer was taken.
        end.answers.send_in_turn(answer);
        end.answered.notify();
        end
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
