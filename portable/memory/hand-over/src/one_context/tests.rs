extern crate std;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Wake, Waker};
use std::vec::Vec;

use core::future::Future;
use core::pin::pin;

use super::{Bell, Queue, TaskWaker};
use crate::waking::{NotifyCell, QueueNotify};

/// Counts how often its task was woken.
#[derive(Default)]
struct Woken(AtomicUsize);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

impl Woken {
    fn times(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// Each end that waits is told by the other's step, once, and not before.
#[test]
fn a_waiting_end_is_told_once() {
    let mut queue = Queue::<u8, 1>::empty();
    let (mut sender, mut receiver) = queue.split();
    let (reads, writes) = (Arc::new(Woken::default()), Arc::new(Woken::default()));
    let (reader, writer) = (Waker::from(reads.clone()), Waker::from(writes.clone()));
    let (mut reader, mut writer) = (Context::from_waker(&reader), Context::from_waker(&writer));
    {
        let mut ready = pin!(receiver.ready());
        assert!(ready.as_mut().poll(&mut reader).is_pending());
        sender.try_send(1).unwrap();
        assert_eq!(reads.times(), 1);
        assert!(ready.as_mut().poll(&mut reader).is_ready());
    }
    let mut room = pin!(sender.ready());
    assert!(room.as_mut().poll(&mut writer).is_pending());
    assert_eq!(writes.times(), 0);
    assert_eq!(receiver.try_receive(), Some(1));
    assert_eq!(writes.times(), 1);
    let std::task::Poll::Ready(permit) = room.as_mut().poll(&mut writer) else {
        panic!("a cell is free");
    };
    permit.send(2);
    assert_eq!(receiver.try_receive(), Some(2));
    assert_eq!(receiver.try_receive(), None);
}

/// Values go in order round after round, and what nobody took is dropped with
/// the queue. A payload need not be `Send`: it never leaves the executor.
#[test]
fn values_go_in_order_and_none_is_lost() {
    let one = Rc::new(());
    {
        let mut queue = Queue::<(usize, Rc<()>), 3>::empty();
        let (sender, receiver) = queue.split();
        let mut next = 0;
        for round in 0..10 {
            for at in 0..3 {
                sender.try_send((round * 3 + at, one.clone())).unwrap();
            }
            assert!(sender.try_send((99, one.clone())).is_err());
            let taken: Vec<_> = core::iter::from_fn(|| receiver.try_receive())
                .map(|value| value.0)
                .collect();
            assert_eq!(taken, [next, next + 1, next + 2]);
            next += 3;
        }
        sender.try_send((0, one.clone())).unwrap();
        assert_eq!(Rc::strong_count(&one), 2);
    }
    assert_eq!(Rc::strong_count(&one), 1);
}

/// The task that registered last is the one that is told.
#[test]
fn the_last_task_to_wait_is_told() {
    let cell = TaskWaker::EMPTY;
    cell.notify();
    let (first, last) = (Arc::new(Woken::default()), Arc::new(Woken::default()));
    for woken in [&first, &first, &last] {
        cell.register(&mut Context::from_waker(&Waker::from(woken.clone())));
    }
    cell.notify();
    cell.notify();
    assert_eq!((first.times(), last.times()), (0, 1));
}

/// A bell is heard by who asked last, once a ring, and its count is all rings
/// since the last taking.
#[test]
fn a_bell_counts_and_tells() {
    let bell = Bell::new();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(bell.poll(&mut cx).is_pending());
    bell.ring();
    bell.ring();
    assert_eq!((woken.times(), bell.count()), (1, 2));
    assert!(bell.poll(&mut cx).is_ready());
    assert_eq!((bell.take(), bell.take()), (2, 0));
    assert!(bell.poll(&mut cx).is_pending());
    bell.ring();
    assert_eq!(woken.times(), 2);
}

/// Hushed, it counts and wakes nobody, and who asks again hears of all that rang.
#[test]
fn a_hushed_bell_counts_and_wakes_nobody() {
    let bell = Bell::new();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(bell.poll(&mut cx).is_pending());
    bell.hush();
    bell.ring();
    assert_eq!((woken.times(), bell.count()), (0, 1));
    assert!(bell.poll(&mut cx).is_ready());
}
