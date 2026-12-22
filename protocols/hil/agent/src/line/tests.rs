use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};

use oer_portable_memory_hand_over::exchange::Exchange;

use super::Line;

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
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

#[test]
fn a_line_asks_again_and_again() {
    let mut exchange = Exchange::<u8, u8>::new();
    let (asking, mut answering) = exchange.split();
    let mut line = Line::new(asking);
    for question in [3, 4] {
        let mut call = pin!(line.call(question));
        assert!(poll(call.as_mut()).is_pending());
        let (taken, reply) = taken!(answering);
        reply.answer(taken * 2);
        assert_eq!(poll(call.as_mut()), Poll::Ready(question * 2));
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
            end = taken!(end).1.answer(10);
        }
        let mut call = pin!(line.call(2));
        assert!(poll(call.as_mut()).is_pending());
        if !answered_before {
            let (question, reply) = taken!(end);
            assert_eq!(question, 1);
            end = reply.answer(10);
            assert!(poll(call.as_mut()).is_pending(), "another's answer");
        }
        let (question, reply) = taken!(end);
        assert_eq!(question, 2);
        reply.answer(20);
        assert_eq!(poll(call.as_mut()), Poll::Ready(20));
    }
}
