//! One request in work at a time between an asking task and an answering
//! task, and its one answer back.
//!
//! An [`Exchange`] is two places of depth one, built of [`WakingSpscQueue`]
//! alone: requests one way, answers the other. It splits once into the
//! asking end ([`Asking`]) and the answering end ([`Answering`]), each held
//! by its one task. The answering end gives each request with its
//! [`Reply`], which is that end while it owes the answer: answering consumes
//! it and gives the end back, so no next request is taken before it is
//! answered or dropped. One value crosses into whatever answers later, and
//! the next request is asked of what the answer gave back. The asker hands a request while none is in work
//! and takes its answer before it hands the next, so the answer's place is
//! free whenever a reply exists: answering neither waits nor fails.
//!
//! A [`Reply`] has no `Drop` and holds no slot. The answering end records
//! what it owes from the moment it takes a request; a reply dropped without
//! an answer (by its task, or in a future cancelled at an await) leaves the
//! request owed, and the next [`Answering::next`] pays it first as
//! [`Answered::Unanswered`]. The asker knows which request it asked: the
//! exchange carries no identity.
//!
//! The ends wake through their notifies: `N` the answering end's (a request
//! arrived, the answer's place was freed), `M` the asking end's (an answer
//! arrived, the request's place was freed). [`AtomicWaker`] is the default;
//! an end woken from a level below its own names a
//! [`PriorityWaker`](oer_portable_sync::PriorityWaker) instead.

use oer_portable_waker::AtomicWaker;

use crate::{QueueNotify, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

/// What came back for a request.
#[derive(Debug, Eq, PartialEq)]
pub enum Answered<A> {
    Given(A),
    /// Its reply was dropped without an answer.
    Unanswered,
}

/// The two places, for requests `Q` and answers `A`. The composition places
/// it once and splits it once.
pub struct Exchange<Q, A, N = AtomicWaker, M = AtomicWaker> {
    requests: WakingSpscQueue<Q, 1, N, M>,
    answers: WakingSpscQueue<Answered<A>, 1, M, N>,
}

impl<Q, A> Exchange<Q, A> {
    /// An exchange whose two ends wake through ordinary wakers.
    pub const fn new() -> Self {
        Self::with_notifies(
            AtomicWaker::new(),
            AtomicWaker::new(),
            AtomicWaker::new(),
            AtomicWaker::new(),
        )
    }
}

impl<Q, A> Default for Exchange<Q, A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Q, A, N: QueueNotify, M: QueueNotify> Exchange<Q, A, N, M> {
    /// An exchange whose answering end wakes through `requests_arrive` and
    /// `answer_room`, and whose asking end through `answers_arrive` and
    /// `request_room`.
    pub const fn with_notifies(
        requests_arrive: N,
        answer_room: N,
        answers_arrive: M,
        request_room: M,
    ) -> Self {
        Self {
            requests: WakingSpscQueue::across_harts(requests_arrive, request_room),
            answers: WakingSpscQueue::across_harts(answers_arrive, answer_room),
        }
    }

    /// The asking end and the answering end.
    pub fn split(&mut self) -> Ends<'_, Q, A, N, M> {
        let (requests, taken) = self.requests.split();
        let (answers, back) = self.answers.split();
        (
            Asking {
                requests,
                answers: back,
            },
            Answering {
                requests: taken,
                answers,
                debt: Debt::Paid,
            },
        )
    }
}

/// The two ends of one exchange, as [`Exchange::split`] gives them.
pub type Ends<'a, Q, A, N, M> = (Asking<'a, Q, A, N, M>, Answering<'a, Q, A, N, M>);

/// The asking end: it hands requests and takes their answers.
pub struct Asking<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    requests: WakingSpscSender<'a, Q, 1, N, M>,
    answers: WakingSpscReceiver<'a, Answered<A>, 1, M, N>,
}

impl<Q, A, N: QueueNotify, M: QueueNotify> Asking<'_, Q, A, N, M> {
    /// Hands `request` to the answering end without waiting.
    ///
    /// # Errors
    /// The request back while the previous one still lies in its place: the
    /// asker hands one while none is in work.
    pub fn hand(&self, request: Q) -> Result<(), Q> {
        self.requests.try_send(request).map_err(|refused| refused.0)
    }

    /// Waits until the answer of the request in work lies in its place,
    /// without taking it: a loop that selects on it takes the answer where
    /// it uses it ([`Self::take`]), so no future's output carries it.
    pub async fn arrived(&mut self) {
        self.answers.ready().await;
    }

    /// The answer in its place, taken; `None` before it arrived.
    pub fn take(&self) -> Option<Answered<A>> {
        self.answers.try_receive()
    }

    /// The answer of the request in work, once it comes back: for an asker
    /// that only awaits it.
    pub async fn answered(&mut self) -> Answered<A> {
        loop {
            self.arrived().await;
            if let Some(answered) = self.take() {
                return answered;
            }
        }
    }
}

/// What the answering end owes the asker.
#[derive(Clone, Copy)]
enum Debt {
    Paid,
    /// A request was taken and its reply not answered.
    Owed,
}

/// The answering end: each request with the permit of its answer.
pub struct Answering<'a, Q, A, N = AtomicWaker, M = AtomicWaker> {
    requests: WakingSpscReceiver<'a, Q, 1, N, M>,
    answers: WakingSpscSender<'a, Answered<A>, 1, M, N>,
    debt: Debt,
}

impl<'q, Q, A, N: QueueNotify, M: QueueNotify> Answering<'q, Q, A, N, M> {
    /// The next request and its [`Reply`], once the asker hands one. The
    /// reply borrows this end: no next request before it is consumed.
    ///
    /// A reply dropped without an answer leaves its request owed: this call
    /// pays it first, as [`Answered::Unanswered`]. A task that drops a reply
    /// and never asks again leaves the asker waiting.
    ///
    /// ```compile_fail,E0499
    /// use oer_portable_memory::Exchange;
    /// async fn two_in_work() {
    ///     let mut exchange = Exchange::<u8, u8>::new();
    ///     let (_asking, mut answering) = exchange.split();
    ///     let (_, first) = answering.next().await;
    ///     let (_, second) = answering.next().await;
    ///     drop((first, second));
    /// }
    /// ```
    ///
    /// A reply comes only from here: an answer without a request does not
    /// compile.
    ///
    /// ```compile_fail,E0451
    /// use oer_portable_memory::Reply;
    /// fn forged() -> Reply<'static, 'static, u8, u8> {
    ///     Reply { end: todo!() }
    /// }
    /// ```
    pub async fn next(&mut self) -> (Q, Reply<'_, 'q, Q, A, N, M>) {
        if let Debt::Owed = self.debt {
            // The asker waits for this answer before it hands another
            // request, so the place is free.
            self.answers.ready().await.send(Answered::Unanswered);
            self.debt = Debt::Paid;
        }
        let request = loop {
            self.requests.ready().await;
            if let Some(request) = self.requests.try_receive() {
                break request;
            }
        };
        // Owed from the moment the request is taken: a call dropped while it
        // waits for the place leaves the debt for the next call to pay.
        self.debt = Debt::Owed;
        // Waited for here, so that answering does not: the place stays free
        // while the reply holds this end, its one sender.
        drop(self.answers.ready().await);
        (request, Reply { end: self })
    }
}

/// The answering end while it owes the answer of one request. Dropped
/// without an answer, it leaves the request owed, and the next request pays
/// it as unanswered ([`Answering::next`]).
#[must_use = "answer the request; a dropped reply is paid as unanswered at the next request"]
pub struct Reply<'e, 'q, Q, A, N = AtomicWaker, M = AtomicWaker> {
    end: &'e mut Answering<'q, Q, A, N, M>,
}

impl<'e, 'q, Q, A, N: QueueNotify, M: QueueNotify> Reply<'e, 'q, Q, A, N, M> {
    /// Answers the request, and gives the end back for the next one. A task
    /// that keeps the end itself lets it go.
    pub fn answer(self, answer: A) -> &'e mut Answering<'q, Q, A, N, M> {
        let Self { end } = self;
        // The place is free ([`Answering::next`] waited for it). Were it not,
        // the request stays owed, and the next call pays it as unanswered.
        if end.answers.try_send(Answered::Given(answer)).is_ok() {
            end.debt = Debt::Paid;
        }
        end
    }
}

#[cfg(test)]
mod tests;
