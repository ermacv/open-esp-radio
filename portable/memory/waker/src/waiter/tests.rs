extern crate std;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Wake, Waker};

use super::Waiter;

struct Task(AtomicU32);

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn who_waits_is_told_once_and_nobody_else_is() {
    let task = Arc::new(Task(AtomicU32::new(0)));
    let waker = Waker::from(Arc::clone(&task));
    let woken = || task.0.load(Ordering::Relaxed);
    let waiter = Waiter::new();
    waiter.tell();
    assert_eq!(woken(), 0, "nobody waits");
    waiter.wait(&waker);
    waiter.wait(&waker);
    assert_eq!(woken(), 0, "to wait wakes nobody");
    waiter.tell();
    waiter.tell();
    assert_eq!(woken(), 1, "it waited once");
    waiter.wait(&waker);
    waiter.tell();
    assert_eq!(woken(), 2, "it waits again");
}
