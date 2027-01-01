//! The session's indication: raised for the port's task, seen once, and never a
//! later run's.

use std::boxed::Box;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Link;
use core::task::Context;
use oer_portable_memory_hand_over::QueueNotify;

/// Counts what it was notified of.
struct Pends(Arc<AtomicUsize>);
impl QueueNotify for Pends {
    fn register(&self, _cx: &mut Context<'_>) {}
    fn notify(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn a_stop_is_raised_for_the_port_s_task_and_seen_once() {
    let pends = Arc::new(AtomicUsize::new(0));
    let link: &'static mut Link<Pends, &str> =
        Box::leak(Box::new(Link::new(|| Pends(pends.clone()))));
    let (mut port, mut session) = link.split();
    assert_eq!(port.stop.take(), None);
    session.run.stop.raise("a pass");
    session.run.stop.raise("another, which nobody read");
    assert_eq!(pends.load(Ordering::SeqCst), 2);
    assert_eq!(port.stop.take(), Some("a pass"));
    assert_eq!(port.stop.take(), None);
}

#[test]
fn a_stop_raised_for_an_ended_run_is_not_the_next_one_s() {
    let pends = Arc::new(AtomicUsize::new(0));
    let link: &'static mut Link<Pends, &str> =
        Box::leak(Box::new(Link::new(|| Pends(pends.clone()))));
    let (mut port, mut session) = link.split();
    session.run.stop.raise("an ended run's");
    port.stop.begin();
    assert_eq!(port.stop.take(), None);
    session.run.stop.raise("this one's");
    assert_eq!(port.stop.take(), Some("this one's"));
}
