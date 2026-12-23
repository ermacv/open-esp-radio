extern crate std;

use super::{Given, Slot, Turned, turn};
use core::cell::{Cell, RefCell, UnsafeCell};
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::{boxed::Box, rc::Rc, vec::Vec};

/// A start that counts its drops.
struct Counted<'c>(&'c Cell<u32>);

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// A place that holds a start.
fn held(drops: &Cell<u32>) -> UnsafeCell<MaybeUninit<Counted<'_>>> {
    UnsafeCell::new(MaybeUninit::new(Counted(drops)))
}

#[expect(unsafe_code, reason = "the test makes the one handle of its own place")]
fn given<'a, S>(place: &'a mut UnsafeCell<MaybeUninit<S>>) -> Given<'a, S> {
    // SAFETY: the place holds a start, lent whole for the handle's life, and
    // each test makes one handle a place.
    unsafe { Given::of(place) }
}

#[test]
fn a_start_taken_is_its_taker_s_and_drops_once() {
    let drops = Cell::new(0);
    let mut place = held(&drops);
    let start = given(&mut place).take();
    assert_eq!(drops.get(), 0, "the handle's end drops nothing");
    drop(start);
    assert_eq!(drops.get(), 1);
}

#[test]
fn a_start_nobody_took_drops_with_its_handle() {
    let drops = Cell::new(0);
    let mut place = held(&drops);
    drop(given(&mut place));
    assert_eq!(drops.get(), 1);
}

#[test]
fn a_future_let_go_before_its_first_poll_drops_the_start_it_did_not_take() {
    async fn body(start: Given<'_, Counted<'_>>) {
        let _start = start.take();
        core::future::pending::<()>().await;
    }
    let drops = Cell::new(0);
    let mut place = held(&drops);
    drop(body(given(&mut place)));
    assert_eq!(drops.get(), 1);
}

/// What happened to a future, in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Seen {
    Made,
    Dropped,
    Ended(u8),
}

type Log = Rc<RefCell<Vec<Seen>>>;

/// A future that finishes at its second poll and records its own drop.
struct Second {
    polled: bool,
    log: Log,
}

impl Future for Second {
    type Output = u8;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u8> {
        if core::mem::replace(&mut self.polled, true) {
            Poll::Ready(7)
        } else {
            Poll::Pending
        }
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        self.log.borrow_mut().push(Seen::Dropped);
    }
}

#[test]
fn a_finished_future_is_dropped_before_its_end_is_told() {
    let log = Log::default();
    let start: &'static UnsafeCell<MaybeUninit<Log>> =
        Box::leak(Box::new(UnsafeCell::new(MaybeUninit::new(Rc::clone(&log)))));
    let future: &'static UnsafeCell<MaybeUninit<Second>> =
        Box::leak(Box::new(UnsafeCell::new(MaybeUninit::uninit())));
    let enter = |slot| {
        let mut cx = Context::from_waker(Waker::noop());
        #[expect(unsafe_code, reason = "the test is its slot's one entry")]
        // SAFETY: the slot is this test's alone, holds the start at the first
        // turn and the future it left at the second.
        unsafe {
            turn(
                start,
                future,
                slot,
                |start| {
                    let log: Log = start.take();
                    log.borrow_mut().push(Seen::Made);
                    Second { polled: false, log }
                },
                |second| second.poll(&mut cx),
                |output| log.borrow_mut().push(Seen::Ended(output)),
            )
        }
    };
    assert_eq!(enter(Slot::Started), Turned::Live);
    assert_eq!(*log.borrow(), [Seen::Made]);
    assert_eq!(enter(Slot::Live), Turned::Finished);
    assert_eq!(*log.borrow(), [Seen::Made, Seen::Dropped, Seen::Ended(7)]);
}
