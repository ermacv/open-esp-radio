extern crate std;

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

use super::*;

fn poll<F: core::future::Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// The question and its reply, of an end that was asked.
macro_rules! taken {
    ($end:expr) => {
        match poll(pin!($end.next())) {
            Poll::Ready(taken) => taken,
            Poll::Pending => panic!("a question was asked"),
        }
    };
}

/// The answer and the asking end, of a question that was answered.
macro_rules! given {
    ($asked:expr) => {
        match $asked.poll(&mut Context::from_waker(Waker::noop())) {
            Ok(given) => given,
            Err(_) => panic!("the question was answered"),
        }
    };
}

/// Counts its wakes.
struct Woken(AtomicUsize);
impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn each_question_gets_its_own_answer_and_the_ends_come_back() {
    let mut exchange = Exchange::<u8, u16>::new();
    let (mut asking, mut answering) = exchange.split();
    let mut end = &mut answering;
    for question in [1, 2, 3] {
        let asked = asking.ask(question);
        let Err(asked) = asked.poll(&mut Context::from_waker(Waker::noop())) else {
            panic!("nothing before the answer");
        };
        let (taken, reply) = taken!(end);
        assert_eq!(taken, question);
        end = reply.answer(u16::from(question) * 10);
        let answer;
        (answer, asking) = given!(asked);
        assert_eq!(answer, u16::from(question) * 10);
        assert!(poll(pin!(end.next())).is_pending(), "a question once");
    }
}

/// The end comes back with the answer, before the answering task looks again:
/// the next question may lie in its place by then, and it is not lost.
#[test]
fn a_question_asked_at_once_after_the_answer_is_the_next_one_taken() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let asked = asking.ask(1);
    let (_, reply) = taken!(answering);
    let end = reply.answer(1);
    let (_, asking) = given!(asked);
    let asked = asking.ask(2);
    let (question, reply) = taken!(end);
    assert_eq!(question, 2);
    reply.answer(4);
    assert_eq!(given!(asked).0, 4);
}

/// One value goes into the place that answers later, and the next question is
/// taken of what the answer gave back; the second one's reply leaves it as what
/// it ended with, and is answered in the next.
#[test]
fn an_answer_given_in_a_later_body_gives_the_end_for_the_next_question() {
    type End<'e, 'q> = Reply<'e, 'q, u8, u16>;
    async fn body<'e, 'q>(reply: End<'e, 'q>, answer: u16) -> (u8, End<'e, 'q>) {
        reply.answer(answer).next().await
    }
    let mut exchange = Exchange::<u8, u16>::new();
    let (asking, mut answering) = exchange.split();
    let mut asked = asking.ask(1);
    let (question, mut reply) = taken!(answering);
    assert_eq!(question, 1);
    for question in [2, 3] {
        let answer = u16::from(question) * 10;
        let mut life = pin!(body(reply, answer));
        assert!(poll(life.as_mut()).is_pending(), "no question yet");
        let (given, asking) = given!(asked);
        assert_eq!(given, answer);
        asked = asking.ask(question);
        let Poll::Ready((taken, owed)) = poll(life.as_mut()) else {
            panic!("the next question was asked");
        };
        assert_eq!(taken, question);
        reply = owed;
    }
    reply.answer(40);
    assert_eq!(given!(asked).0, 40);
}

/// An asker with a deadline waits beside it, and has its question whichever comes first.
#[test]
fn an_answer_s_arrival_is_awaited_apart_from_its_take() {
    let mut exchange = Exchange::<u8, u16>::new();
    let (asking, mut answering) = exchange.split();
    let mut asked = asking.ask(1);
    assert!(poll(pin!(asked.arrived())).is_pending());
    // The deadline came first: the question is in work still, and is answered.
    let Err(mut asked) = asked.try_answered() else {
        panic!("nothing before the answer");
    };
    let (_, reply) = taken!(answering);
    reply.answer(10);
    assert_eq!(poll(pin!(asked.arrived())), Poll::Ready(()));
    assert_eq!(poll(pin!(asked.arrived())), Poll::Ready(()));
    let Ok((answer, _asking)) = asked.try_answered() else {
        panic!("the question was answered");
    };
    assert_eq!(answer, 10);
}

/// A context without an executor looks for its question by itself.
#[test]
fn a_question_is_taken_at_once_or_not_at_all() {
    let mut exchange = Exchange::<u8, u16>::new();
    let (asking, mut answering) = exchange.split();
    assert!(answering.try_next().is_none());
    let asked = asking.ask(1);
    let Some((question, reply)) = answering.try_next() else {
        panic!("a question was asked");
    };
    assert_eq!(question, 1);
    let answering = reply.answer(10);
    assert!(answering.try_next().is_none(), "a question once");
    assert_eq!(given!(asked).0, 10);
}

/// A question that arrived lies in its place until it is taken.
#[test]
fn a_question_s_arrival_is_awaited_apart_from_its_take() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    assert!(poll(pin!(answering.arrived())).is_pending());
    let _asked = asking.ask(3);
    assert_eq!(poll(pin!(answering.arrived())), Poll::Ready(()));
    assert_eq!(poll(pin!(answering.arrived())), Poll::Ready(()));
    assert_eq!(taken!(answering).0, 3);
}

/// A wait for a question that is let go takes none, so that a task may wait for
/// one of several.
#[test]
fn a_wait_let_go_leaves_the_question_for_the_next() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    {
        let mut wait = pin!(answering.next());
        assert!(poll(wait.as_mut()).is_pending());
        let _asked = asking.ask(5);
    }
    assert_eq!(taken!(answering).0, 5);
}

#[test]
fn each_end_is_woken_by_the_other_through_its_own_notify() {
    use crate::PriorityWaker;
    let mut exchange =
        Exchange::<u8, u8, _, _>::with_notifies(PriorityWaker::new(), AtomicWaker::new());
    let (asking, mut answering) = exchange.split();
    let (below, above) = (
        Arc::new(Woken(AtomicUsize::new(0))),
        Arc::new(Woken(AtomicUsize::new(0))),
    );
    let (asker, answerer) = (below.clone().into(), above.clone().into());
    let mut next = pin!(answering.next());
    assert!(
        next.as_mut()
            .poll(&mut Context::from_waker(&answerer))
            .is_pending()
    );
    let asked = asking.ask(7);
    assert_eq!(above.0.load(Ordering::SeqCst), 1, "asked");
    let Err(asked) = asked.poll(&mut Context::from_waker(&asker)) else {
        panic!("nothing before the answer");
    };
    let Poll::Ready((question, reply)) = poll(next.as_mut()) else {
        panic!("a question was asked");
    };
    assert_eq!(below.0.load(Ordering::SeqCst), 0);
    reply.answer(question + 1);
    assert_eq!(below.0.load(Ordering::SeqCst), 1, "answered");
    assert_eq!(given!(asked).0, 8);
}

/// A pair of ends begins with nothing in work, whatever the last one left.
#[test]
fn a_second_pair_of_ends_begins_with_nothing_in_work() {
    let mut exchange = Exchange::<u8, u8>::new();
    {
        let (asking, mut answering) = exchange.split();
        let asked = asking.ask(1);
        taken!(answering).1.answer(2);
        let (_, asking) = given!(asked);
        let _asked = asking.ask(3);
    }
    let (asking, mut answering) = exchange.split();
    assert!(poll(pin!(answering.next())).is_pending());
    let asked = asking.ask(4);
    let (question, reply) = taken!(answering);
    assert_eq!(question, 4);
    reply.answer(5);
    assert_eq!(given!(asked).0, 5);
}
