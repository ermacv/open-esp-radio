extern crate std;

use core::task::Context;

#[test]
fn the_next_entry_is_pending_once_then_ready_and_wakes_nothing() {
    use core::future::Future;
    let woken = std::sync::Arc::new(Woken::default());
    let waker = core::task::Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    let mut next = core::pin::pin!(super::next_entry());
    assert!(next.as_mut().poll(&mut cx).is_pending(), "the first poll");
    assert!(
        next.as_mut().poll(&mut cx).is_ready(),
        "the next entry's poll"
    );
    assert_eq!(
        woken.0.load(core::sync::atomic::Ordering::Relaxed),
        0,
        "no wake"
    );
}

#[derive(Default)]
struct Woken(core::sync::atomic::AtomicU32);

impl std::task::Wake for Woken {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
}
