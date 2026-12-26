extern crate std;

use core::num::NonZeroU32;
use core::pin::pin;
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::{Context, Poll, Waker};
use std::{sync::Arc, task::Wake};

use super::{Came, LossyQueue, Sent, Wish};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct From(u32);

impl Wish for From {
    fn word(self) -> u32 {
        self.0
    }
    fn of_word(word: u32) -> Self {
        Self(word)
    }
}

type Queue = LossyQueue<u8, From, 2>;

fn value(lost: u32, value: u8) -> Option<Came<u8>> {
    Some(Came::Value { lost, value })
}

#[test]
fn a_loss_is_told_where_the_values_are_missing() {
    let mut queue = Queue::new(From(0));
    let (mut sender, mut receiver) = queue.split();
    let sent: [Sent; 4] = core::array::from_fn(|at| sender.send(|| [1, 2, 3, 4][at]));
    assert_eq!(sent, [Sent::Queued, Sent::Queued, Sent::Lost, Sent::Lost]);
    assert_eq!(receiver.take(), value(0, 1));
    assert_eq!(sender.send(|| 5), Sent::Queued);
    assert_eq!(receiver.take(), value(0, 2));
    assert_eq!(receiver.take(), value(2, 5));
    assert_eq!(receiver.take(), None);
}

#[test]
fn a_loss_behind_the_last_value_is_told_once() {
    let mut queue = Queue::new(From(0));
    let (mut sender, mut receiver) = queue.split();
    for value in 0..5 {
        let _ = sender.send(|| value);
    }
    assert_eq!(receiver.take(), value(0, 0));
    assert_eq!(receiver.take(), value(0, 1));
    assert_eq!(receiver.take(), NonZeroU32::new(3).map(Came::Lost));
    assert_eq!(receiver.take(), None);
}

#[test]
fn a_wish_is_the_senders_at_once() {
    let mut queue = Queue::new(From(3));
    let (sender, mut receiver) = queue.split();
    assert_eq!(sender.wish(), From(3));
    receiver.set_wish(From(1));
    assert_eq!((sender.wish(), receiver.wish()), (From(1), From(1)));
}

#[derive(Default)]
struct Woken(AtomicU32);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn a_receiver_is_woken_once_for_what_it_waits_for() {
    let mut queue = Queue::new(From(0));
    let (mut sender, mut receiver) = queue.split();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    assert_eq!(pin!(receiver.ready()).poll(&mut cx), Poll::Pending);
    assert_eq!(sender.send(|| 1), Sent::Queued);
    assert_eq!(sender.send(|| 2), Sent::Queued);
    assert_eq!(woken.0.load(Ordering::SeqCst), 1);
    assert_eq!(pin!(receiver.ready()).poll(&mut cx), Poll::Ready(()));
    // It is ready while something is there, a loss too.
    assert_eq!(sender.send(|| 3), Sent::Lost);
    assert_eq!(receiver.take(), value(0, 1));
    assert_eq!(receiver.take(), value(0, 2));
    assert_eq!(pin!(receiver.ready()).poll(&mut cx), Poll::Ready(()));
    assert_eq!(receiver.take(), NonZeroU32::new(1).map(Came::Lost));
    assert_eq!(pin!(receiver.ready()).poll(&mut cx), Poll::Pending);
}
