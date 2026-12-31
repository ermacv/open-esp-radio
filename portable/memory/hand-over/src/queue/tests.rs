extern crate std;

use super::*;
use core::sync::atomic::Ordering;
use static_assertions::assert_not_impl_any;
use std::sync::{Arc, atomic::AtomicUsize};

type Queue = AffineSpscQueue<u8, 3>;

#[test]
fn cursor_domain_wraps_without_changing_fifo_distance() {
    assert_eq!(Cursor::<3>(0).to(Cursor(3)).get(), 3);
    assert!(Cursor::<3>(5).next() == Cursor(0));
    assert_eq!(Cursor::<3>(5).to(Cursor(1)).get(), 2);
}

#[test]
fn cursor_distance_does_not_overflow_at_the_largest_capacity() {
    const DEPTH: usize = usize::MAX / 2;
    let last = Cursor::<DEPTH>(DEPTH * 2 - 1);
    assert_eq!(last.to(Cursor(DEPTH / 2)).get(), DEPTH / 2 + 1);
    assert!(last.next() == Cursor(0));
}

#[test]
fn returned_endpoints_allow_another_exclusive_epoch() {
    let mut queue = Queue::new();
    {
        let (_producer, _consumer) = queue.split();
    }
    let (producer, consumer) = queue.split();
    producer.try_send(1).unwrap();
    assert_eq!(consumer.try_receive(), Ok(1));
}

#[test]
fn full_and_empty_transitions_preserve_affine_values() {
    let mut queue = AffineSpscQueue::<u8, 2>::new();
    let (producer, consumer) = queue.split();
    producer.try_send(1).unwrap();
    producer.try_send(2).unwrap();
    assert_eq!(producer.try_send(3).unwrap_err().0, 3);
    assert_eq!(consumer.try_receive(), Ok(1));
    assert_eq!(consumer.try_receive(), Ok(2));
    assert_eq!(
        consumer.try_receive(),
        Err(AffineSpscTryReceiveError::Empty)
    );
}

#[test]
fn the_original_receiver_moves_across_a_lifecycle_boundary() {
    fn next_epoch<T, const N: usize>(
        receiver: AffineSpscReceiver<'_, T, N>,
    ) -> AffineSpscReceiver<'_, T, N> {
        receiver
    }
    let mut queue = Queue::new();
    let (producer, consumer) = queue.split();
    producer.try_send(1).unwrap();
    let consumer = next_epoch(consumer);
    assert_eq!(consumer.try_receive(), Ok(1));
    producer.try_send(2).unwrap();
    assert_eq!(consumer.try_receive(), Ok(2));
}

struct Owner {
    id: u8,
    drops: Arc<AtomicUsize>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn nonempty_resplit_preserves_owned_values_and_fifo_across_cursor_wrap() {
    nonempty_resplit_preserves_owned_values_and_fifo_across_cursor_wrap_with();
}

fn nonempty_resplit_preserves_owned_values_and_fifo_across_cursor_wrap_with() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut queue = AffineSpscQueue::<Owner, 3>::new();
    for epoch in 0..12 {
        {
            let (sender, _receiver) = queue.split();
            for id in 0..3 {
                sender
                    .try_send(Owner {
                        id,
                        drops: Arc::clone(&drops),
                    })
                    .ok()
                    .unwrap();
            }
        }
        assert_eq!(drops.load(Ordering::Relaxed), epoch * 3);
        let (_sender, receiver) = queue.split();
        for id in 0..3 {
            assert_eq!(receiver.try_receive().unwrap().id, id);
        }
        assert_eq!(drops.load(Ordering::Relaxed), (epoch + 1) * 3);
    }
}

#[test]
fn queue_drop_releases_each_leftover_owner_once() {
    let drops = Arc::new(AtomicUsize::new(0));
    {
        let mut queue = AffineSpscQueue::<Owner, 2>::new();
        let (sender, _receiver) = queue.split();
        for id in 0..2 {
            sender
                .try_send(Owner {
                    id,
                    drops: Arc::clone(&drops),
                })
                .ok()
                .unwrap();
        }
        assert_eq!(drops.load(Ordering::Relaxed), 0);
    }
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}

#[test]
fn endpoint_transfer_between_threads_preserves_fifo() {
    endpoint_transfer_between_threads_preserves_fifo_with();
}

/// How many times a thread looks at the queue before the test fails: a
/// broken cursor fails the test rather than holding it for ever.
const LOOKS: usize = 10_000_000;

fn endpoint_transfer_between_threads_preserves_fifo_with() {
    let mut queue = AffineSpscQueue::<u8, 3>::new();
    let (sender, receiver) = queue.split();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for expected in 0..128 {
                let mut owner = expected;
                let mut sent = false;
                for _ in 0..LOOKS {
                    match sender.try_send(owner) {
                        Ok(()) => {
                            sent = true;
                            break;
                        }
                        Err(AffineSpscTrySendError(returned)) => owner = returned,
                    }
                    std::thread::yield_now();
                }
                assert!(sent, "the queue never had room for {expected}");
            }
        });
        scope.spawn(move || {
            for expected in 0..128 {
                let mut received = None;
                for _ in 0..LOOKS {
                    if let Ok(value) = receiver.try_receive() {
                        received = Some(value);
                        break;
                    }
                    std::thread::yield_now();
                }
                assert_eq!(received, Some(expected), "the queue never gave {expected}");
            }
        });
    });
    let (_, receiver) = queue.split();
    assert!(receiver.is_empty());
}

#[test]
fn dropping_a_vacant_permit_preserves_credit_and_refusal_returns_the_sender() {
    let mut queue = AffineSpscQueue::<u8, 1>::new();
    let (mut sender, receiver) = queue.split();
    for value in 0..12 {
        drop(sender.try_reserve().ok().unwrap());
        assert_eq!(sender.free_capacity(), 1);
        assert_eq!(
            receiver.try_receive(),
            Err(AffineSpscTryReceiveError::Empty)
        );
        sender.try_reserve().ok().unwrap().send(value);
        let returned_sender = sender.try_reserve().err().expect("the queue is full");
        assert_eq!(receiver.try_receive(), Ok(value));
        returned_sender.try_reserve().ok().unwrap().send(value + 1);
        assert_eq!(receiver.try_receive(), Ok(value + 1));
    }
}

#[test]
fn received_owners_transfer_and_a_drop_releases_only_the_queued_owner() {
    struct Payload {
        id: usize,
        dropped: Arc<[AtomicUsize; 2]>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            self.dropped[self.id].fetch_add(1, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new([const { AtomicUsize::new(0) }; 2]);
    let mut queue = AffineSpscQueue::<Payload, 2>::new();
    {
        let (sender, receiver) = queue.split();
        assert!(receiver.is_empty());
        for id in 0..2 {
            assert!(
                sender
                    .try_send(Payload {
                        id,
                        dropped: dropped.clone()
                    })
                    .is_ok()
            );
        }
        let first = receiver
            .try_receive()
            .map_err(|_| ())
            .expect("first affine owner");
        assert_eq!(first.id, 0);
        drop(first);
        assert_eq!(dropped[0].load(Ordering::SeqCst), 1);
        assert_eq!(dropped[1].load(Ordering::SeqCst), 0);
    }
    drop(queue);
    assert_eq!(dropped[0].load(Ordering::SeqCst), 1);
    assert_eq!(dropped[1].load(Ordering::SeqCst), 1);
}

#[test]
fn a_queue_of_depth_one_keeps_the_first_word_until_it_is_received() {
    let mut queue = AffineSpscQueue::<u32, 1>::new();
    let (mut sender, receiver) = queue.split();
    let Ok(permit) = sender.try_reserve() else {
        panic!("an empty queue gives its permit");
    };
    permit.send(7);
    // While the first word lies, a reservation is refused and a send gives
    // its word back: the first is kept.
    assert!(sender.try_reserve().is_err());
    assert!(matches!(sender.try_send(8), Err(AffineSpscTrySendError(8))));
    assert_eq!(receiver.try_receive(), Ok(7));
    assert_eq!(
        receiver.try_receive(),
        Err(AffineSpscTryReceiveError::Empty)
    );
    // After the receive, the next word is kept.
    let Ok(permit) = sender.try_reserve() else {
        panic!("a queue emptied by its receive gives its permit");
    };
    permit.send(9);
    assert!(sender.try_reserve().is_err());
    assert_eq!(receiver.try_receive(), Ok(9));
}

/// The next value is looked at where it lies as often as it is asked, and its cell is the producer's once it is let
/// go or taken, not before: each value is dropped once.
#[test]
fn the_next_value_stays_in_its_cell_until_it_is_let_go() {
    let dropped = Cell::new(0);
    let mut queue = AffineSpscQueue::<_, 1, Cell<usize>>::of_words();
    let (sender, mut receiver) = queue.split();
    assert!(receiver.try_next().is_none());
    let sends = |id| sender.try_send(Tells(id, &dropped)).is_ok();
    assert!(sends(1));
    // Let be, it is the next one still.
    for _ in 0..2 {
        let next = receiver.try_next().expect("it lies there");
        assert_eq!(next.look(|value| value.0), 1);
    }
    assert!(!sends(2), "its cell is not free, and 2 is dropped");
    assert_eq!(dropped.replace(0), 1);
    receiver.try_next().expect("it lies there").let_go();
    assert_eq!(dropped.replace(0), 1, "once");
    assert!(sends(3));
    let taken = receiver.try_next().expect("the next").take();
    assert_eq!((taken.0, dropped.get()), (3, 0));
    assert!(sends(4), "the cell is free behind a take");
    drop(taken);
    drop(queue);
    assert_eq!(dropped.get(), 2, "3 by its taker, 4 with the queue");
}

/// A value whose destructor unwinds as it is let go is not dropped again, and the next one comes.
#[test]
fn a_value_that_unwinds_as_it_is_let_go_is_gone() {
    struct Unwinds(bool);
    impl Drop for Unwinds {
        fn drop(&mut self) {
            assert!(!self.0, "the destructor of the test's value");
        }
    }
    let mut queue = AffineSpscQueue::<Unwinds, 2>::new();
    let (sender, mut receiver) = queue.split();
    for unwinds in [true, false] {
        assert!(sender.try_send(Unwinds(unwinds)).is_ok());
    }
    let next = receiver.try_next().expect("the first");
    let let_go = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| next.let_go()));
    assert!(let_go.is_err());
    let next = receiver.try_next().expect("the second");
    assert!(!next.look(|value| value.0));
    next.let_go();
    assert!(receiver.is_empty());
}

/// Counts its drops.
struct Tells<'a>(u8, &'a Cell<usize>);

impl Drop for Tells<'_> {
    fn drop(&mut self) {
        self.1.set(self.1.get() + 1);
    }
}

// Two producers would write one cell at once; the cell's word is the one whose
// end a derived copy could copy.
assert_not_impl_any!(AffineSpscSender<'static, (), 1>: Sync);
assert_not_impl_any!(AffineSpscSender<'static, (), 1, Cell<usize>>: Clone, Copy);

// Two consumers would read one value twice.
assert_not_impl_any!(AffineSpscReceiver<'static, (), 1>: Sync);
assert_not_impl_any!(AffineSpscReceiver<'static, (), 1, Cell<usize>>: Clone, Copy);

// What is next lends its value by a shared reference, which may not cross.
assert_not_impl_any!(AffineSpscNext<'static, Cell<u8>, 1>: Sync);
assert_not_impl_any!(AffineSpscNext<'static, (), 1>: Clone, Copy);
