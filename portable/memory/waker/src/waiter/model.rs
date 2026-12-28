//! Model checks of the waiter over every schedule of at most [`PREEMPTIONS`].

use core::future::poll_fn;
use core::sync::atomic::Ordering::Relaxed;
use core::task::Poll;

use loom::future::block_on;
use loom::sync::Arc;
use loom::sync::atomic::AtomicUsize;
use loom::thread;

use super::Waiter;

/// A schedule's preemptions at most.
const PREEMPTIONS: usize = 4;

struct Home {
    came: AtomicUsize,
    waiter: Waiter,
}

/// Each of `givers` gives one back and tells; one task waits for all, and looks once each time it is woken. A
/// word that is lost leaves it asleep, which the checker reports. The waiter does not yield: it stands for one
/// above who tells, and to wake itself without end would not end the model.
fn every_one_that_is_waited_for_is_seen(givers: usize) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(move || {
        let home = Arc::new(Home {
            came: AtomicUsize::new(0),
            waiter: Waiter::new(),
        });
        // The cell's words are the first thread's (`cell.rs`).
        home.waiter.wait(core::task::Waker::noop());
        home.waiter.tell();
        for _ in 0..givers {
            let home = Arc::clone(&home);
            thread::spawn(move || {
                home.came.fetch_add(1, Relaxed);
                home.waiter.tell();
            });
        }
        block_on(poll_fn(|cx| {
            if home.came.load(Relaxed) == givers {
                return Poll::Ready(());
            }
            home.waiter.wait(cx.waker());
            match home.came.load(Relaxed) == givers {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        }));
    });
}

#[test]
fn one_gives() {
    every_one_that_is_waited_for_is_seen(1);
}

#[test]
fn two_give() {
    every_one_that_is_waited_for_is_seen(2);
}
