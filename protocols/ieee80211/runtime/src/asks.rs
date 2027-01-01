//! What the task that has a radio's controller and its roles share of their dealings with an application: a question that is in work, a
//! permission that is spent or here, an answer, and the wait between two turns.

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::exchange::{Answering, Asked, Asking, LetGo};
use oer_portable_memory_placement::pinned;
use oer_protocols_ieee80211_core_controller::permission::Permission;

/// A question of one kind that is in work, and nothing between two: whoever asks the next has the end, which
/// the answer brought back.
pub(crate) enum InWork<'e, Q, A> {
    Nothing,
    Out(Asked<'e, Q, A>),
}

/// An answer, or the question that nobody answers, and the end to ask by.
pub(crate) type Answered<'e, Q, A> = (Result<A, LetGo<Q>>, Asking<'e, Q, A>);

impl<'e, Q, A> InWork<'e, Q, A> {
    /// Ask `question` by `end`, whose holder has none in work: `cx` is woken by what comes of it, for a turn looks
    /// for that before it asks.
    pub(crate) fn ask(&mut self, end: Asking<'e, Q, A>, question: Q, cx: &mut Context<'_>) {
        *self = Self::Out(end.ask_woken(question, cx));
    }

    /// What came of the question, if one is in work; else `cx` is woken by it.
    pub(crate) fn answer(&mut self, cx: &mut Context<'_>) -> Option<Answered<'e, Q, A>> {
        match core::mem::replace(self, Self::Nothing) {
            Self::Nothing => None,
            Self::Out(asked) => match asked.poll(cx) {
                Ok(answered) => Some(answered),
                Err(asked) => {
                    *self = Self::Out(asked);
                    None
                }
            },
        }
    }
}

/// The application's permission of one kind.
pub(crate) enum Permit<'id, Kind> {
    Here(Permission<'id, Kind>),
    /// Its command is in work.
    Out,
}

impl<'id, Kind> Permit<'id, Kind> {
    pub(crate) const fn is_here(&self) -> bool {
        matches!(self, Self::Here(_))
    }

    pub(crate) fn take(&mut self) -> Option<Permission<'id, Kind>> {
        match core::mem::replace(self, Self::Out) {
            Self::Here(permission) => Some(permission),
            Self::Out => None,
        }
    }
}

/// Answer the question that lies there: it stayed in its place while its command was in work.
pub(crate) fn give<Q, A>(end: &mut Answering<'_, Q, A>, answer: A) {
    if let Some(reply) = end.try_next() {
        reply.give(answer);
    }
}

/// Wait until this task is polled again, or until `time`. Whoever has something for it was given its waker
/// before.
pub(crate) async fn woken_or(time: impl Future<Output = ()>) {
    pinned!(mut time = time);
    let mut asleep = false;
    // The first `Ready` ends the wait: `time` is not polled after its end.
    poll_fn(|cx| {
        if asleep || time.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        asleep = true;
        Poll::Pending
    })
    .await;
}

#[cfg(test)]
mod tests {
    extern crate std;

    use core::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::task::Wake;

    use oer_portable_memory_hand_over::exchange::Exchange;

    use super::*;

    struct Woken(AtomicU32);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The order of a controller's turn: it looks for what came, asks, and sleeps. The answer wakes it, the first of all
    /// as the next.
    #[test]
    fn what_comes_of_a_question_wakes_a_turn_that_looked_before_it_asked() {
        let woken = Arc::new(Woken(AtomicU32::new(0)));
        let waker = woken.clone().into();
        let cx = &mut Context::from_waker(&waker);
        let mut exchange = Exchange::<u8, u8>::new();
        let (asking, mut answering) = exchange.split();
        let (mut work, mut end) = (InWork::Nothing, Some(asking));
        for turn in 1..=3 {
            if let Some((came, back)) = work.answer(cx) {
                assert!(matches!(came, Ok(1)));
                end = Some(back);
            }
            work.ask(end.take().unwrap(), 0, cx);
            give(&mut answering, 1);
            assert_eq!(woken.0.load(Ordering::SeqCst), turn);
        }
    }
}
