use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};

use oer_portable_memory_hand_over::exchange::LetGo;

use super::{Blank, Lent, Line, next};

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// The question and what is owed for it, of an end that was asked.
macro_rules! taken {
    ($end:expr) => {
        match poll(pin!(next($end))) {
            Poll::Ready(taken) => taken,
            Poll::Pending => panic!("a question was asked"),
        }
    };
}

/// Each answer lies in the one place, whatever lay there at first.
#[test]
fn a_line_asks_again_and_again_and_its_answers_lie_in_one_place() {
    let mut place = 99;
    let lies = core::ptr::from_ref(&place);
    let mut exchange = Lent::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking, Blank::new(&mut place));
    for question in [3, 4] {
        let mut call = pin!(line.call(question));
        assert!(poll(call.as_mut()).is_pending());
        let (taken, owes) = taken!(&mut answering);
        owes.answer(taken * 2);
        let Poll::Ready(Ok(answer)) = poll(call.as_mut()) else {
            panic!("it was answered");
        };
        assert_eq!((*answer, core::ptr::from_ref(answer)), (question * 2, lies));
    }
}

/// The answer of a call that was let go is not the next call's, whether it was
/// given before the next call or not. Its place comes back with it.
#[test]
fn a_call_let_go_leaves_its_answer_to_nobody() {
    for answered_before in [false, true] {
        let mut place = 99;
        let mut exchange = Lent::<u8, u8>::new();
        let (asking, mut answering) = exchange.split();
        let mut line = Line::new(asking, Blank::new(&mut place));
        assert!(poll(pin!(line.call(1))).is_pending());
        let mut end = &mut answering;
        if answered_before {
            end = taken!(end).1.answer(10);
        }
        let mut call = pin!(line.call(2));
        assert!(poll(call.as_mut()).is_pending());
        if !answered_before {
            let (question, owes) = taken!(end);
            assert_eq!(question, 1);
            end = owes.answer(10);
            assert!(poll(call.as_mut()).is_pending(), "another's answer");
        }
        let (question, owes) = taken!(end);
        assert_eq!(question, 2);
        owes.answer(20);
        assert_eq!(poll(call.as_mut()), Poll::Ready(Ok(&20)));
    }
}

/// A question that the worker let go ends its call. The answer's place comes back with it, blank, and
/// the next answer lies there.
#[test]
fn a_question_let_go_brings_the_place_back() {
    let mut place = 99;
    let lies = core::ptr::from_ref(&place);
    let mut exchange = Lent::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking, Blank::new(&mut place));
    {
        let mut call = pin!(line.call(1));
        assert!(poll(call.as_mut()).is_pending());
        drop(taken!(&mut answering));
        assert_eq!(poll(call.as_mut()), Poll::Ready(Err(LetGo(()))));
    }
    let mut call = pin!(line.call(2));
    assert!(poll(call.as_mut()).is_pending());
    taken!(&mut answering).1.answer(20);
    let Poll::Ready(Ok(answer)) = poll(call.as_mut()) else {
        panic!("it was answered");
    };
    assert_eq!((*answer, core::ptr::from_ref(answer)), (20, lies));
}
