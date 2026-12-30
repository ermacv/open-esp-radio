use core::{
    cell::Cell,
    pin::pin,
    task::{Context, Poll, Waker},
};

use super::*;

/// A set of three facts, as a driver's would be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Facts(u32);

impl LatchSet for Facts {
    fn word(self) -> u32 {
        self.0
    }
    fn of_word(word: u32) -> Self {
        Self(word & 0b111)
    }
}

/// A notify that counts who came to it.
#[derive(Default)]
struct Counts {
    registered: Cell<u32>,
    told: Cell<u32>,
}

impl QueueNotify for Counts {
    fn register(&self, _: &mut Context<'_>) {
        self.registered.set(self.registered.get() + 1);
    }
    fn notify(&self) {
        self.told.set(self.told.get() + 1);
    }
}

fn latch() -> WakingLatch<Facts, Counts> {
    WakingLatch::of(Counts::default())
}

fn context() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

#[test]
fn a_wait_registers_where_nothing_stands_and_takes_all_that_was_raised() {
    let mut latch = latch();
    let (raise, mut take) = latch.split();
    assert_eq!(take.poll_taken(&mut context()), Poll::Pending);
    assert_eq!(take.notify.registered.get(), 1);
    raise.raise(Facts(0b001));
    raise.raise(Facts(0b100));
    assert_eq!(take.poll_taken(&mut context()), Poll::Ready(Facts(0b101)));
    assert_eq!(
        take.notify.registered.get(),
        1,
        "what stands needs no registration"
    );
    assert_eq!(take.take(), Facts(0));
}

/// Each new fact is told once: one that stands there already was, and its waiter has not looked since.
#[test]
fn only_what_is_new_is_told() {
    let mut latch = latch();
    let (raise, mut take) = latch.split();
    for (raised, told) in [(0b001, 1), (0b001, 1), (0b011, 2), (0b010, 2)] {
        raise.raise(Facts(raised));
        assert_eq!(take.notify.told.get(), told, "{raised:#b}");
    }
    assert_eq!(take.take(), Facts(0b011));
    raise.raise(Facts(0b001));
    assert_eq!(take.notify.told.get(), 3, "taken, so new again");
}

#[test]
fn a_wait_let_go_has_taken_nothing() {
    let mut latch = latch();
    let (raise, mut take) = latch.split();
    drop(take.taken());
    assert!(pin!(take.taken()).poll(&mut context()).is_pending());
    raise.raise(Facts(0b010));
    drop(take.taken());
    assert_eq!(
        pin!(take.taken()).poll(&mut context()),
        Poll::Ready(Facts(0b010))
    );
}

#[test]
fn a_second_pair_of_ends_begins_with_nothing_raised() {
    let mut latch = latch();
    latch.split().0.raise(Facts(0b111));
    assert_eq!(latch.split().1.take(), Facts(0));
}
