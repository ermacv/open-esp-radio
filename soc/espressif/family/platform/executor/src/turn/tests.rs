extern crate std;

use super::{Slot, Turned, turn};
use core::cell::{RefCell, UnsafeCell};
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::{boxed::Box, rc::Rc, vec::Vec};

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
    let future: &'static UnsafeCell<MaybeUninit<Second>> =
        Box::leak(Box::new(UnsafeCell::new(MaybeUninit::uninit())));
    let enter = |slot| {
        let mut cx = Context::from_waker(Waker::noop());
        #[expect(unsafe_code, reason = "the test is its place's one entry")]
        // SAFETY: the place is this test's alone, and holds the future that the first
        // turn left at the second.
        unsafe {
            turn(
                future,
                slot,
                |log: Log| {
                    log.borrow_mut().push(Seen::Made);
                    Second { polled: false, log }
                },
                |second| second.poll(&mut cx),
                |output| log.borrow_mut().push(Seen::Ended(output)),
            )
        }
    };
    assert_eq!(enter(Slot::Started(Rc::clone(&log))), Turned::Live);
    assert_eq!(*log.borrow(), [Seen::Made]);
    assert_eq!(enter(Slot::Live), Turned::Finished);
    assert_eq!(*log.borrow(), [Seen::Made, Seen::Dropped, Seen::Ended(7)]);
}
