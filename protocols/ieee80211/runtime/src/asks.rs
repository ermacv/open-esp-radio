//! What the tasks that have a radio's controller share of their dealings with an application: a question that is in work, a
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
