use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};

use super::super::{Exchange, LetGo};
use super::Line;

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// The reply to the question of an end that was asked.
macro_rules! taken {
    ($end:expr) => {
        match poll(pin!($end.next())) {
            Poll::Ready(reply) => reply,
            Poll::Pending => panic!("a question was asked"),
        }
    };
}

#[test]
fn a_line_asks_again_and_again() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking);
    for question in [3, 4] {
        let mut call = pin!(line.call(question));
        assert!(poll(call.as_mut()).is_pending());
        taken!(answering).answer(|taken| (taken * 2, ()));
        assert_eq!(poll(call.as_mut()), Poll::Ready(Ok(question * 2)));
    }
}

/// The answer of a call that was let go is not the next call's, whether it was
/// given before the next call or not.
#[test]
fn a_call_let_go_leaves_its_answer_to_nobody() {
    for answered_before in [false, true] {
        let mut exchange = Exchange::<u8, u8>::new();
        let (asking, mut answering) = exchange.split();
        let mut line = Line::new(asking);
        assert!(poll(pin!(line.call(1))).is_pending());
        let mut end = &mut answering;
        if answered_before {
            end = taken!(end).give(10);
        }
        let mut call = pin!(line.call(2));
        assert!(poll(call.as_mut()).is_pending());
        if !answered_before {
            let reply = taken!(end);
            assert_eq!(reply.question(), 1);
            end = reply.give(10);
            assert!(poll(call.as_mut()).is_pending(), "another's answer");
        }
        let reply = taken!(end);
        assert_eq!(reply.question(), 2);
        reply.give(20);
        assert_eq!(poll(call.as_mut()), Poll::Ready(Ok(20)));
    }
}

/// A question that the worker let go ends its call, and the line asks the next one.
#[test]
fn a_question_let_go_ends_its_call() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking);
    {
        let mut call = pin!(line.call(1));
        assert!(poll(call.as_mut()).is_pending());
        drop(taken!(answering));
        assert_eq!(poll(call.as_mut()), Poll::Ready(Err(LetGo(1))));
    }
    let mut call = pin!(line.call(2));
    assert!(poll(call.as_mut()).is_pending());
    taken!(answering).give(20);
    assert_eq!(poll(call.as_mut()), Poll::Ready(Ok(20)));
}

/// A question that finds another in work comes back, and that one's answer is there to be taken, each once.
#[test]
fn a_question_beside_another_comes_back() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking);
    assert!(line.is_free() && line.try_came().is_none());
    assert_eq!((line.ask(1), line.ask(2)), (Ok(()), Err(2)));
    assert!(poll(pin!(line.rests())).is_pending());
    taken!(answering).give(10);
    assert!(!line.is_free(), "its answer is not taken");
    assert_eq!(line.try_came(), Some(Ok(10)));
    assert!(line.is_free());
    assert_eq!(poll(pin!(line.rests())), Poll::Ready(()));
}
