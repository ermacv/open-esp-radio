//! The asking end of an exchange whose answers lie in one place, which the image has for its life.
//!
//! It is [`line`](crate::line)'s, for an answer that is too long to be handed from hand to hand.
//! The handle of the place is with one side at a time. It goes with the question, blank
//! ([`Blank`]), and comes back with the answer ([`Answered`]); between two questions the line has
//! it. A question that the worker lets go brings it back blank. So whoever asks and goes away takes
//! nothing with it: its future holds no handle, and the next question waits for the answer that is
//! owed.
//!
//! **A blank place can be written and not read, whatever lies there**: the first value, which the
//! composition gives, is nobody's answer, and neither is the last one's.

use core::future::{pending, poll_fn};
use core::ops::Deref;
use core::task::Poll;

use oer_portable_memory_hand_over::exchange::{Answering, Asked, Asking, Exchange, LetGo, Reply};
use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};

/// The place of an answer that is to be given: it is written and not read.
///
/// ```compile_fail,E0614
/// use oer_protocols_hil_agent::lent::Blank;
/// fn read(place: Blank<'_, u8>) -> u8 {
///     *place
/// }
/// ```
pub struct Blank<'p, T>(&'p mut T);

impl<'p, T> Blank<'p, T> {
    /// The place `place`; what lies there is no answer.
    pub const fn new(place: &'p mut T) -> Self {
        Self(place)
    }

    fn fill(self, answer: T) -> Answered<'p, T> {
        *self.0 = answer;
        Answered(self.0)
    }
}

/// The place of an answer that was given.
pub struct Answered<'p, T>(&'p mut T);

impl<'p, T> Answered<'p, T> {
    /// The place again, for the next answer: this one is read no more.
    fn blank(self) -> Blank<'p, T> {
        Blank(self.0)
    }
}

impl<T> Deref for Answered<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}

/// What a question goes with: the place of its answer.
type Question<'p, Q, T> = (Q, Blank<'p, T>);

/// The two places of questions `Q` whose answers `T` lie in a place of their own.
pub type Lent<'p, Q, T, N = AtomicWaker> =
    Exchange<Question<'p, Q, T>, Answered<'p, T>, N, AtomicWaker>;

/// A [`Lent`] exchange whose answering end lies on another level and is told by `asked`. The asking
/// end is a task of the application's.
pub const fn exchange<'p, Q, T, N: QueueNotify>(asked: N) -> Lent<'p, Q, T, N> {
    Exchange::with_notifies(asked, AtomicWaker::new())
}

/// The answering end of a [`Lent`] exchange, whose questions [`next`] takes.
pub type Asks<'a, 'p, Q, T, N = AtomicWaker> =
    Answering<'a, Question<'p, Q, T>, Answered<'p, T>, N, AtomicWaker>;

/// The next question of `asks`, and what is owed for it: a copy, since the question itself lies in the
/// exchange until its answer.
pub async fn next<'e, 'a, 'p, Q: Clone, T, N: QueueNotify>(
    asks: &'e mut Asks<'a, 'p, Q, T, N>,
) -> (Q, Owes<'e, 'a, 'p, Q, T, N>) {
    let reply = asks.next().await;
    (reply.look(|(question, _)| question.clone()), Owes { reply })
}

/// The answering end while it owes the answer of one question. Let go, it gives the question back, and
/// the answer's place with it.
#[must_use = "answer the question, or its asker has it back"]
pub struct Owes<'e, 'a, 'p, Q, T, N: QueueNotify = AtomicWaker> {
    reply: Reply<'e, 'a, Question<'p, Q, T>, Answered<'p, T>, N, AtomicWaker>,
}

impl<'e, 'a, 'p, Q, T, N: QueueNotify> Owes<'e, 'a, 'p, Q, T, N> {
    /// Answers the question in its place, and gives the end back for the next one.
    pub fn answer(self, answer: T) -> &'e mut Asks<'a, 'p, Q, T, N> {
        self.reply.answer(|(_, place)| (place.fill(answer), ())).0
    }
}

/// The asking end of a [`Lent`] exchange.
type Free<'a, 'p, Q, T, N> = Asking<'a, Question<'p, Q, T>, Answered<'p, T>, N, AtomicWaker>;

/// The asking end, in the state it is in.
enum End<'a, 'p, Q, T, N> {
    /// Nothing was asked yet, or the last question was let go.
    New(Free<'a, 'p, Q, T, N>, Blank<'p, T>),
    /// The last question was answered, and its answer lies here until the next.
    Answered(Free<'a, 'p, Q, T, N>, Answered<'p, T>),
    /// A question is in work: the call's, or one whose call was let go.
    Asked(Asked<'a, Question<'p, Q, T>, Answered<'p, T>, N, AtomicWaker>),
}

/// The asking end of the exchange with the image's worker, for commands that
/// are lent it one at a time.
pub struct Line<'a, 'p, Q, T, N = AtomicWaker> {
    /// Absent only inside a poll of [`Self::call`], which changes the state
    /// by giving the end away through `&mut self` and puts it back.
    end: Option<End<'a, 'p, Q, T, N>>,
}

impl<'a, 'p, Q, T, N: QueueNotify> Line<'a, 'p, Q, T, N> {
    /// The line over an exchange's asking end, whose answers lie at `place`.
    pub const fn new(end: Free<'a, 'p, Q, T, N>, place: Blank<'p, T>) -> Self {
        Self {
            end: Some(End::New(end, place)),
        }
    }

    /// Asks `question` and waits for its answer, which lies in its place until the next question.
    /// The answer of a call that was let go comes first and is nobody's, so that no call takes
    /// another's.
    ///
    /// # Errors
    ///
    /// The worker let the question go: there is no answer.
    #[expect(
        clippy::disallowed_methods,
        reason = "the asking end is given away for the question it asks, and put back"
    )]
    pub async fn call(&mut self, question: Q) -> Result<&T, LetGo<()>> {
        self.settled().await;
        self.end = match self.end.take() {
            Some(End::New(end, place)) => Some(End::Asked(end.ask((question, place)))),
            Some(End::Answered(end, answer)) => {
                Some(End::Asked(end.ask((question, answer.blank()))))
            }
            // Settled: nothing is in work.
            other => other,
        };
        self.settled().await;
        match &self.end {
            Some(End::Answered(_, answer)) => Ok(answer),
            Some(End::New(..)) => Err(LetGo(())),
            // Settled behind a question: something came of it.
            Some(End::Asked(_)) | None => pending().await,
        }
    }

    /// Waits until no question is in work.
    #[expect(
        clippy::disallowed_methods,
        reason = "a poll gives the asking end away and puts it back before it ends"
    )]
    async fn settled(&mut self) {
        poll_fn(|cx| match self.end.take() {
            Some(End::Asked(asked)) => match asked.poll(cx) {
                Ok((came, end)) => {
                    self.end = Some(match came {
                        Ok(answer) => End::Answered(end, answer),
                        Err(LetGo((_, place))) => End::New(end, place),
                    });
                    Poll::Ready(())
                }
                Err(asked) => {
                    self.end = Some(End::Asked(asked));
                    Poll::Pending
                }
            },
            free => {
                self.end = free;
                Poll::Ready(())
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests;
