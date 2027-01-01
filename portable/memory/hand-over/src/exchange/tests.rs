extern crate std;

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::boxed::Box;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

use super::*;

fn poll<F: core::future::Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// The reply to the question of an end that was asked.
macro_rules! taken {
    ($end:expr) => {
        match poll(pin!($end.next())) {
            Poll::Ready(taken) => taken,
            Poll::Pending => panic!("a question was asked"),
        }
    };
}

/// What came of a question, and the asking end.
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
        let reply = taken!(end);
        assert_eq!(reply.question(), question);
        end = reply.give(u16::from(question) * 10);
        let answer;
        (answer, asking) = given!(asked);
        assert_eq!(answer, Ok(u16::from(question) * 10));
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
    let end = taken!(answering).give(1);
    let (_, asking) = given!(asked);
    let asked = asking.ask(2);
    let reply = taken!(end);
    assert_eq!(reply.question(), 2);
    reply.give(4);
    assert_eq!(given!(asked).0, Ok(4));
}

/// One value goes into the place that answers later, and the next question is
/// taken of what the answer gave back; the second one's reply leaves it as what
/// it ended with, and is answered in the next.
#[test]
fn an_answer_given_in_a_later_body_gives_the_end_for_the_next_question() {
    type End<'e, 'q> = Reply<'e, 'q, u8, u16>;
    async fn body<'e, 'q>(reply: End<'e, 'q>, answer: u16) -> End<'e, 'q> {
        reply.give(answer).next().await
    }
    let mut exchange = Exchange::<u8, u16>::new();
    let (asking, mut answering) = exchange.split();
    let mut asked = asking.ask(1);
    let mut reply = taken!(answering);
    assert_eq!(reply.question(), 1);
    for question in [2, 3] {
        let answer = u16::from(question) * 10;
        let mut life = pin!(body(reply, answer));
        assert!(poll(life.as_mut()).is_pending(), "no question yet");
        let (given, asking) = given!(asked);
        assert_eq!(given, Ok(answer));
        asked = asking.ask(question);
        let Poll::Ready(owed) = poll(life.as_mut()) else {
            panic!("the next question was asked");
        };
        assert_eq!(owed.question(), question);
        reply = owed;
    }
    reply.give(40);
    assert_eq!(given!(asked).0, Ok(40));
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
    taken!(answering).give(10);
    assert_eq!(poll(pin!(asked.arrived())), Poll::Ready(()));
    assert_eq!(poll(pin!(asked.arrived())), Poll::Ready(()));
    let Ok((answer, _asking)) = asked.try_answered() else {
        panic!("the question was answered");
    };
    assert_eq!(answer, Ok(10));
}

/// A context without an executor looks for its question by itself.
#[test]
fn a_question_is_taken_at_once_or_not_at_all() {
    let mut exchange = Exchange::<u8, u16>::new();
    let (asking, mut answering) = exchange.split();
    assert!(answering.try_next().is_none());
    let asked = asking.ask(1);
    let Some(reply) = answering.try_next() else {
        panic!("a question was asked");
    };
    assert_eq!(reply.question(), 1);
    let answering = reply.give(10);
    assert!(answering.try_next().is_none(), "a question once");
    assert_eq!(given!(asked).0, Ok(10));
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
    assert_eq!(taken!(answering).question(), 3);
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
    assert_eq!(taken!(answering).question(), 5);
}

#[test]
fn each_end_is_woken_by_the_other_through_its_own_notify() {
    let mut exchange = Exchange::<u8, u8>::new();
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
    let Poll::Ready(reply) = poll(next.as_mut()) else {
        panic!("a question was asked");
    };
    assert_eq!(below.0.load(Ordering::SeqCst), 0);
    reply.answer(|question| (question + 1, ()));
    assert_eq!(below.0.load(Ordering::SeqCst), 1, "answered");
    assert_eq!(given!(asked).0, Ok(8));
}

/// Whoever asks and then sleeps is woken by the first answer of all, and by the question that comes back.
#[test]
fn a_question_that_is_asked_with_a_waker_needs_no_look_to_wake_it() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let woken = Arc::new(Woken(AtomicUsize::new(0)));
    let waker = woken.clone().into();
    let cx = &mut Context::from_waker(&waker);
    let asked = asking.ask_woken(7, cx);
    assert_eq!(woken.0.load(Ordering::SeqCst), 0);
    answering.try_next().unwrap().give(8);
    assert_eq!(woken.0.load(Ordering::SeqCst), 1);
    let (came, asking) = given!(asked);
    assert_eq!(came, Ok(8));
    let asked = asking.ask_woken(9, cx);
    drop(answering);
    assert_eq!(woken.0.load(Ordering::SeqCst), 2);
    assert_eq!(given!(asked).0, Err(LetGo(9)));
}

/// A pair of ends begins with nothing in work, whatever the last one left.
#[test]
fn a_second_pair_of_ends_begins_with_nothing_in_work() {
    let mut exchange = Exchange::<u8, u8>::new();
    {
        let (asking, mut answering) = exchange.split();
        let asked = asking.ask(1);
        taken!(answering).give(2);
        let (_, asking) = given!(asked);
        let _asked = asking.ask(3);
    }
    let (asking, mut answering) = exchange.split();
    assert!(poll(pin!(answering.next())).is_pending());
    let asked = asking.ask(4);
    let reply = taken!(answering);
    assert_eq!(reply.question(), 4);
    reply.give(5);
    assert_eq!(given!(asked).0, Ok(5));
}

/// An owner that goes with a question: neither `Copy` nor `Clone`.
#[derive(Debug, Eq, PartialEq)]
struct Owner(u8);

/// The answering side keeps of a question what it wants, as it answers.
#[test]
fn what_is_kept_of_a_question_is_taken_with_its_answer() {
    let mut exchange = Exchange::<Owner, u8>::new();
    let (asking, mut answering) = exchange.split();
    let asked = asking.ask(Owner(3));
    let reply = taken!(answering);
    assert_eq!(reply.look(|Owner(octet)| *octet), 3);
    let (end, kept) = reply.answer(|owner| (owner.0 + 1, owner));
    assert_eq!(kept, Owner(3));
    assert!(end.try_next().is_none());
    assert_eq!(given!(asked).0, Ok(4));
}

/// A look leaves the question where it is, for the asker and for the next look, and the answer comes when it
/// comes. Between two questions there is nothing to look at.
#[test]
fn a_look_owes_nothing_and_takes_nothing() {
    let mut exchange = Exchange::<Owner, u8>::new();
    let (asking, mut answering) = exchange.split();
    assert_eq!(answering.look(|Owner(octet)| *octet), None);
    let mut asked = asking.ask(Owner(1));
    for _ in 0..2 {
        assert_eq!(answering.look(|Owner(octet)| *octet), Some(1));
        asked = asked.try_answered().err().expect("it is in work");
    }
    taken!(answering).answer(|owner| (owner.0, ()));
    assert_eq!(answering.look(|Owner(octet)| *octet), None);
    assert_eq!(given!(asked).0, Ok(1));
}

/// The task that answers is let go with a question in work, and is run anew over the same end: the
/// asker is woken and has its question, with the owner in it. The new run sees no question before the
/// asker took it back, and has the next one.
#[test]
fn a_reply_let_go_gives_the_question_back() {
    async fn run(end: &mut Answering<'_, Owner, u8>) {
        let reply = end.next().await;
        core::future::pending::<()>().await;
        reply.give(0);
    }
    let mut exchange = Exchange::<Owner, u8>::new();
    let (asking, mut answering) = exchange.split();
    let below = Arc::new(Woken(AtomicUsize::new(0)));
    let waker = below.clone().into();
    let mut first = Box::pin(run(&mut answering));
    let asked = asking.ask(Owner(1));
    assert!(poll(first.as_mut()).is_pending());
    let Err(mut asked) = asked.poll(&mut Context::from_waker(&waker)) else {
        panic!("the run has it");
    };
    drop(first);
    assert_eq!(below.0.load(Ordering::SeqCst), 1, "told");
    assert_eq!(poll(pin!(asked.arrived())), Poll::Ready(()));
    assert!(answering.try_next().is_none(), "it is the asker's");
    assert!(poll(pin!(answering.next())).is_pending());
    let (came, asking) = given!(asked);
    assert_eq!(came, Err(LetGo(Owner(1))));
    assert!(answering.try_next().is_none());
    let asked = asking.ask(Owner(2));
    taken!(answering).answer(|owner| (owner.0, ()));
    assert_eq!(given!(asked).0, Ok(2));
}

/// The answering end is gone: the question that lies there comes back, taken by a reply before or not,
/// and so does each one after it, at once.
#[test]
fn an_end_that_is_gone_gives_every_question_back() {
    for taken in [false, true] {
        let mut exchange = Exchange::<Owner, u8>::new();
        let (mut asking, mut answering) = exchange.split();
        let mut asked = asking.ask(Owner(1));
        if taken {
            drop(taken!(answering));
        }
        drop(answering);
        for question in 1..=3 {
            let came;
            (came, asking) = given!(asked);
            assert_eq!(came, Err(LetGo(Owner(question))));
            asked = asking.ask(Owner(question + 1));
        }
        drop(asked);
        // The next pair of ends is as the first.
        let (asking, mut answering) = exchange.split();
        assert!(answering.try_next().is_none());
        let asked = asking.ask(Owner(9));
        taken!(answering).answer(|owner| (owner.0, ()));
        assert_eq!(given!(asked).0, Ok(9));
    }
}

/// An answer that was given before the end was gone is the answer.
#[test]
fn an_answer_outlives_its_end() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let asked = asking.ask(1);
    taken!(answering).give(2);
    drop(answering);
    let (came, asking) = given!(asked);
    assert_eq!(came, Ok(2));
    assert_eq!(given!(asking.ask(3)).0, Err(LetGo(3)));
}

/// None of a question's octets waits in its place for the next one, nor any of an answer's, whoever took it out:
/// the reply, the asker that has its question back, or the split behind a pair of ends that went.
#[test]
fn a_place_is_erased_as_it_is_emptied() {
    const SECRET: [u8; 32] = [0xa5; 32];
    const ERASED: [u8; 32] = [0; 32];
    // Any octets are a value here, so an emptied place may be looked at.
    let left = |end: &AffineSpscReceiver<'_, [u8; 32], 1>| end.look_in_turn(|octets| *octets);
    let mut exchange = Exchange::<[u8; 32], [u8; 32]>::new();
    {
        let (asking, mut answering) = exchange.split();
        let asked = asking.ask(SECRET);
        assert_eq!(left(&answering.questions), SECRET);
        let end = taken!(&mut answering).give(SECRET);
        assert_eq!(left(&end.questions), ERASED);
        assert_eq!(left(&asked.end.answers), SECRET);
        let (came, asking) = given!(asked);
        assert_eq!((came, left(&asking.answers)), (Ok(SECRET), ERASED));
        // It is let go, and the asker takes it back.
        let asked = asking.ask(SECRET);
        drop(taken!(end));
        let (came, asking) = given!(asked);
        assert_eq!(came, Err(LetGo(SECRET)));
        assert_eq!(left(&end.questions), ERASED);
        // One is left behind with its ends.
        drop(asking.ask(SECRET));
    }
    let (_asking, answering) = exchange.split();
    assert_eq!(left(&answering.questions), ERASED);
}
