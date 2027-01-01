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
//! **Whoever asks is told, also when nobody answers.** A question lies in its place until it is
//! answered. A [`Reply`] that is let go gives it back to the asker, as [`LetGo`], and so does an
//! answering end that is gone, with the question that was in work and with each one after it. What the
//! answering side keeps of a question it takes in the one step that answers it ([`Reply::answer`]): so an
//! owner that went with a question is the asker's or the answerer's, and never lost between them.
//!
//! **An owner that asks again and again has the asking end as a [`Line`]**: it asks by `&mut self`, and a wait that is let
//! go loses nothing.
//!
//! **Both places are erased as they are emptied**, by whoever takes a question or an answer out, the split that
//! drops what an earlier pair left among them. So either may carry a secret that erases itself where it is
//! taken to: none of its octets waits here for the next one.
//!
//! The ends wake through their notifies: `N` the answering end's (a question
//! arrived), `M` the asking end's (its answer arrived). [`AtomicWaker`] is the
//! default; which one an end takes says [`QueueNotify`].
#![forbid(unsafe_code)]

use core::future::poll_fn;
use core::sync::atomic::Ordering;
use core::task::{Context, Poll};

use crate::queue::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use oer_portable_memory_waker::AtomicWaker;
use oer_portable_memory_waker::cell::AtomicU8;

use crate::waking::QueueNotify;

mod line;
pub use line::Line;

/// The answering end takes what lies in the questions' place.
const SERVED: u8 = 0;
/// It let the question that lies there go: that is the asker's again, who writes [`SERVED`] when it
/// took it.
const LET_GO: u8 = 1;
/// It is gone, for as long as this pair of ends lives: every question that has no answer is the
/// asker's again. A bit of its own beside [`LET_GO`]'s, which the asker clears.
const GONE: u8 = 2;

/// What lies beside the two places, which each end reaches by one reference: what the answering end says of itself to the
/// asker, and the notifies of both.
struct Side<N, M> {
    /// One of [`SERVED`], [`LET_GO`] and [`GONE`].
    stands: AtomicU8,
    asked: N,
    answered: M,
}

/// The question comes back: whoever was to answer it does not.
///
/// It is no fault of the answering side's code, which answers each question it takes. An application
/// lets a future go: a radio's session that waits for the PHY's registration or for its waking while the
/// port waits for the session, and that is run anew over the same ends. The question is of the run that
/// is no more. Whether it is asked again is the asker's.
#[must_use = "the question, with what it carries, is the asker's again"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LetGo<Q>(pub Q);

/// The two places, for questions `Q` and answers `A`. The composition places
/// it once and splits it once.
pub struct Exchange<Q, A, N = AtomicWaker, M = AtomicWaker> {
    questions: AffineSpscQueue<Q, 1>,
    answers: AffineSpscQueue<A, 1>,
    side: Side<N, M>,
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
            side: Side {
                stands: AtomicU8::new(SERVED),
                asked,
                answered,
            },
        }
    }

    /// The asking end and the answering end, nothing in work: what an earlier
    /// pair of ends left in the places is dropped here.
    pub fn split(&mut self) -> Ends<'_, Q, A, N, M> {
        let (question, asked) = self.questions.split();
        let (answer, answered) = self.answers.split();
        drop((
            asked.try_receive_and_erase(),
            answered.try_receive_and_erase(),
        ));
        // ORDERING: Relaxed: no end exists yet, and what carries one to another context orders the two.
        self.side.stands.store(SERVED, Ordering::Relaxed);
        (
            Asking {
                questions: question,
                answers: answered,
                side: &self.side,
            },
            Answering {
                questions: asked,
                answers: answer,
                side: &self.side,
            },
        )
    }
}

/// What `look` finds, or the notify registered for the next look.
fn poll_found<T, N: QueueNotify>(
    notify: &N,
    cx: &mut Context<'_>,
    look: impl FnOnce() -> Option<T>,
) -> Poll<T> {
    // ORDERING: the registration, then the look; the other side puts the value, or its word, then
    // notifies. Both the registration (`Acquire`) and the notify (`Release`) change the waker's one word
    // by a read-modify-write, so one of them is first in it. The notify first: the registration acquires
    // what it released, and the look below finds it. The registration first: the notify takes this waker
    // and wakes it. A look before the registration would lose what was put between them, and its notify,
    // which found no waker. No fence is needed: nothing is decided from two words. A level's line keeps
    // its pend, whenever it came.
    notify.register(cx);
    look().map_or(Poll::Pending, Poll::Ready)
}

/// The asking end, no question of its in work.
#[must_use = "the asking end is the only way to ask"]
pub struct Asking<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    questions: AffineSpscSender<'a, Q, 1>,
    answers: AffineSpscReceiver<'a, A, 1>,
    side: &'a Side<N, M>,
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
        self.puts(question);
        Asked { end: self }
    }

    /// Asks `question`, with `cx` woken by what comes of it: for a task that looks for the answer as it is
    /// woken and not behind this call. [`Self::ask`] leaves that to the next look.
    pub fn ask_woken(self, question: Q, cx: &mut Context<'_>) -> Asked<'a, Q, A, N, M> {
        // ORDERING: nothing comes of a question before it lies there, so what does finds this waker: the
        // question's publication is behind the registration, and the other side's notify is behind its
        // look at the question.
        self.side.answered.register(cx);
        self.ask(question)
    }
}

/// An answer, or the question that nobody answers, with the asking end that it gives back.
pub type Given<'a, Q, A, N, M> = (Result<A, LetGo<Q>>, Asking<'a, Q, A, N, M>);

impl<Q, A, N: QueueNotify, M> Asking<'_, Q, A, N, M> {
    /// Lay `question` in its place, none of this end being in work.
    fn puts(&self, question: Q) {
        // The place is free: what came of the last question was taken, or there was none.
        self.questions.send_in_turn(question);
        self.side.asked.notify();
    }
}

impl<Q, A, N, M> Asking<'_, Q, A, N, M> {
    /// What became of the question of this end, which is in work; `None` while it is.
    fn came(&self) -> Option<Result<A, LetGo<Q>>> {
        if let Some(answer) = self.answers.try_receive_and_erase() {
            return Some(Ok(answer));
        }
        // ORDERING: Acquire: pairs with the answering side's `Release` store of either word, behind all
        // that side did in the two places: the answer it gave before it went is seen below, and else its
        // last look at the question comes before this side takes that.
        let stands = self.side.stands.load(Ordering::Acquire);
        if stands == SERVED {
            return None;
        }
        // An answer that was given between the look above and that word.
        if let Some(answer) = self.answers.try_receive_and_erase() {
            return Some(Ok(answer));
        }
        // Nobody answers it, and nobody took it: only an answer does.
        let question = self.questions.take_back_in_turn()?;
        // The one bit is cleared: an end that went meanwhile stays gone.
        // ORDERING: Release: the take above comes before it, so the answering end, which sees the word by
        // `Acquire`, finds the place empty.
        self.side.stands.fetch_and(!LET_GO, Ordering::Release);
        Some(Err(LetGo(question)))
    }

    /// Whether something came of it, which stays where it is.
    fn has_come(&self) -> bool {
        // ORDERING: Relaxed: nothing is taken by it; `came` has the order.
        !self.answers.is_empty() || self.side.stands.load(Ordering::Relaxed) != SERVED
    }
}

/// The asking end while its question is in work.
#[must_use = "the answer gives the asking end back"]
pub struct Asked<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    end: Asking<'a, Q, A, N, M>,
}

impl<'a, Q, A, N: QueueNotify, M: QueueNotify> Asked<'a, Q, A, N, M> {
    /// The answer or the question back, and the asking end, once either is there.
    ///
    /// # Errors
    ///
    /// Neither yet: the question stays in work, and `cx` is woken by what comes of it.
    pub fn poll(self, cx: &mut Context<'_>) -> Result<Given<'a, Q, A, N, M>, Self> {
        match poll_found(&self.end.side.answered, cx, || self.end.came()) {
            Poll::Ready(came) => Ok((came, self.end)),
            Poll::Pending => Err(self),
        }
    }

    /// The answer or the question back, and the asking end, if either is there now.
    ///
    /// # Errors
    ///
    /// Neither yet: the question stays in work.
    pub fn try_answered(self) -> Result<Given<'a, Q, A, N, M>, Self> {
        match self.end.came() {
            Some(came) => Ok((came, self.end)),
            None => Err(self),
        }
    }

    /// Waits until something came of the question, without taking it: a task that waits
    /// for something else beside it, its deadline, takes it by [`Self::try_answered`].
    /// Let go, it has taken nothing.
    pub async fn arrived(&mut self) {
        let end = &self.end;
        poll_fn(|cx| poll_found(&end.side.answered, cx, || end.has_come().then_some(()))).await;
    }

    /// The answer or the question back, and the asking end, waited for.
    pub async fn answered(self) -> Given<'a, Q, A, N, M> {
        let Self { end } = self;
        let came = poll_fn(|cx| poll_found(&end.side.answered, cx, || end.came())).await;
        (came, end)
    }
}

/// The answering end: each question with the right to answer it. Let go, it gives back the question
/// that is in work and each one after it.
pub struct Answering<'a, Q, A, N: QueueNotify = AtomicWaker, M: QueueNotify = AtomicWaker> {
    questions: AffineSpscReceiver<'a, Q, 1>,
    answers: AffineSpscSender<'a, A, 1>,
    side: &'a Side<N, M>,
}

impl<Q, A, N: QueueNotify, M: QueueNotify> Drop for Answering<'_, Q, A, N, M> {
    fn drop(&mut self) {
        self.side.says(GONE);
    }
}

impl<N, M: QueueNotify> Side<N, M> {
    /// The answering end reaches the questions' place no more, or not before the asker's turn there.
    fn says(&self, stands: u8) {
        // ORDERING: Release: what this side read and wrote in the two places comes before it.
        self.stands.store(stands, Ordering::Release);
        self.answered.notify();
    }
}

impl<'q, Q, A, N: QueueNotify, M: QueueNotify> Answering<'q, Q, A, N, M> {
    /// Whether a question lies in its place for this end. One that was let go does not.
    fn is_asked(&self) -> Option<()> {
        // ORDERING: Acquire: pairs with the asker's `Release` as it took a question back, so the look
        // at the place below does not find that one.
        let served = self.side.stands.load(Ordering::Acquire) == SERVED;
        (served && !self.questions.is_empty()).then_some(())
    }

    /// Waits until a question lies in its place, without taking it: a task that
    /// waits for something else beside it takes the question where it uses it
    /// ([`Self::next`], which then ends at once).
    pub async fn arrived(&mut self) {
        poll_fn(|cx| self.poll_arrived(cx)).await;
    }

    /// Ready once a question lies in its place, which stays there; else `cx` is woken by the next that
    /// does: for a task that answers several askers.
    pub fn poll_arrived(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        poll_found(&self.side.asked, cx, || self.is_asked())
    }

    /// Lends the question that lies in its place to `look`, if one does. It stays there, and nothing is
    /// owed yet: for a task that works on a question over many turns, and takes the [`Reply`]
    /// ([`Self::try_next`]) once it has the answer.
    pub fn look<V>(&mut self, look: impl FnOnce(&Q) -> V) -> Option<V> {
        let mut reply = self.try_next()?;
        let seen = reply.look(look);
        // It owes nothing for a look: the question is this end's as before.
        reply.owes.answer = Owed::Given;
        Some(seen)
    }

    /// The [`Reply`] to the next question, if one lies in its place now: for a context
    /// that has no executor and looks by itself.
    pub fn try_next(&mut self) -> Option<Reply<'_, 'q, Q, A, N, M>> {
        self.is_asked()?;
        Some(self.reply())
    }

    /// The [`Reply`] to the next question, once the asker asks. It
    /// borrows this end: no next question before it is consumed. A call let
    /// go before a question came has taken nothing.
    ///
    /// ```compile_fail,E0499
    /// use oer_portable_memory_hand_over::exchange::Exchange;
    /// async fn two_in_work() {
    ///     let mut exchange = Exchange::<u8, u8>::new();
    ///     let (_asking, mut answering) = exchange.split();
    ///     let first = answering.next().await;
    ///     let second = answering.next().await;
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
    ///     Reply { end: todo!(), owes: todo!() }
    /// }
    /// ```
    pub async fn next(&mut self) -> Reply<'_, 'q, Q, A, N, M> {
        self.arrived().await;
        self.reply()
    }

    /// The reply to the question that lies in its place.
    fn reply(&mut self) -> Reply<'_, 'q, Q, A, N, M> {
        Reply {
            owes: Owes {
                side: self.side,
                answer: Owed::Yet,
            },
            end: self,
        }
    }
}

/// The answering end while it owes the answer of one question, which lies in its place. Let go, it
/// gives the question back to the asker ([`LetGo`]).
#[must_use = "answer the question, or its asker has it back"]
pub struct Reply<'e, 'q, Q, A, N: QueueNotify = AtomicWaker, M: QueueNotify = N> {
    end: &'e mut Answering<'q, Q, A, N, M>,
    owes: Owes<'q, N, M>,
}

/// Whether the answer is owed still.
enum Owed {
    Yet,
    Given,
}

/// The part of a reply that tells the asker of its end.
struct Owes<'q, N, M: QueueNotify> {
    side: &'q Side<N, M>,
    answer: Owed,
}

impl<N, M: QueueNotify> Drop for Owes<'_, N, M> {
    fn drop(&mut self) {
        if let Owed::Yet = self.answer {
            self.side.says(LET_GO);
        }
    }
}

impl<'e, 'q, Q, A, N: QueueNotify, M: QueueNotify> Reply<'e, 'q, Q, A, N, M> {
    /// Lends the question to `look`. It stays in its place.
    pub fn look<V>(&self, look: impl FnOnce(&Q) -> V) -> V {
        self.end.questions.look_in_turn(look)
    }

    /// The question, of plain words.
    pub fn question(&self) -> Q
    where
        Q: Copy,
    {
        self.look(|question| *question)
    }

    /// Answers the question by `answer`, which has the question itself for it and may keep of it what
    /// it wants: that is given back beside the end, for the next question. It is one step, in which
    /// nobody is let go. A task that keeps the end itself lets it go.
    pub fn answer<K>(
        self,
        answer: impl FnOnce(Q) -> (A, K),
    ) -> (&'e mut Answering<'q, Q, A, N, M>, K) {
        let Self { end, mut owes } = self;
        // From here on the question is out of its place, and nobody gives it back.
        owes.answer = Owed::Given;
        let (answer, kept) = answer(end.questions.receive_in_turn());
        // The place is free: the question came after the last answer was taken.
        end.answers.send_in_turn(answer);
        end.side.answered.notify();
        (end, kept)
    }

    /// Answers with `answer`, and drops the question.
    pub fn give(self, answer: A) -> &'e mut Answering<'q, Q, A, N, M> {
        self.answer(|_| (answer, ())).0
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
