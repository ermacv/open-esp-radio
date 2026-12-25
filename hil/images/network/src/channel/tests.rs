use std::boxed::Box;

use super::*;
use core::future::Future;
use core::pin::pin;
use core::task::Waker;

fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    pin!(future).poll(&mut Context::from_waker(Waker::noop()))
}

type Ends<A, B, const N: usize> = (End<A, B, N, Notify, Notify>, End<B, A, N, Notify, Notify>);

fn ends<A, B, const N: usize>() -> Ends<A, B, N> {
    let (first, second) = Box::leak(Box::new(Channel::empty())).split();
    (first.here(), second.here())
}

#[test]
fn each_end_receives_what_the_other_sent_in_order() {
    let (mut first, mut second) = ends::<u8, u16, 2>();

    assert_eq!(poll_once(second.receive()), Poll::Pending);
    assert_eq!(poll_once(first.send(1)), Poll::Ready(()));
    assert_eq!(first.try_send(2), Ok(()));
    assert_eq!(first.try_send(3), Err(3), "two deep");
    assert_eq!(poll_once(first.send(3)), Poll::Pending);
    assert_eq!(poll_once(second.receive()), Poll::Ready(1));
    assert_eq!(second.try_receive(), Some(2));
    assert_eq!(second.try_receive(), None);

    assert_eq!(poll_once(second.send(300)), Poll::Ready(()));
    assert_eq!(poll_once(first.receive()), Poll::Ready(300));
}

/// A task that waits for more than one end polls it: ready says what the calls
/// without a wait would find.
#[test]
fn a_polled_end_says_what_it_would_find() {
    let (first, mut second) = ends::<u8, u16, 1>();
    let mut cx = Context::from_waker(Waker::noop());

    assert!(second.poll_receive_ready(&mut cx).is_pending());
    assert_eq!(first.try_send(1), Ok(()));
    assert!(second.poll_receive_ready(&mut cx).is_ready());
    assert_eq!(second.try_receive(), Some(1));
}
