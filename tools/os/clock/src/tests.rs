use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    task::Waker,
};

use oer_portable_clock::Clock as _;
use oer_portable_time::{Duration, Instant};

use crate::{Received, Unread, VirtualTime, WaitClock, mailbox, span};

/// Virtual time that tells the test each wait about to block and counts the
/// waits that ended. A wait it lets block is woken by its mailbox or by the
/// time's declaration, never by `PATIENCE`: a missed wake hangs the test
/// instead of passing after it.
struct Watched {
    time: Arc<VirtualTime>,
    blocking: Mutex<mpsc::Sender<Instant>>,
    ended: AtomicUsize,
}

impl Watched {
    fn new() -> (Arc<Self>, mpsc::Receiver<Instant>) {
        let (blocking, blocks) = mpsc::channel();
        (
            Arc::new(Self {
                time: VirtualTime::new(),
                blocking: Mutex::new(blocking),
                ended: AtomicUsize::new(0),
            }),
            blocks,
        )
    }
}

impl oer_portable_clock::Clock for Watched {
    fn now(&self) -> Instant {
        self.time.now()
    }
}

impl WaitClock for Watched {
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration {
        let timeout = self.time.wake_at(deadline, waker);
        if timeout.is_zero() {
            return timeout;
        }
        self.blocking.lock().unwrap().send(deadline).unwrap();
        std::time::Duration::from_secs(24 * 60 * 60)
    }

    fn ended(&self, waker: &Waker) {
        self.ended.fetch_add(1, Ordering::SeqCst);
        self.time.ended(waker);
    }
}

fn after(clock: &dyn WaitClock, seconds: u32) -> Instant {
    clock.now().saturating_add(Duration::from_secs(seconds))
}

#[test]
fn a_sent_message_is_received_whatever_the_time() {
    let time = VirtualTime::new();
    assert_eq!(time.now(), oer_portable_time_virtual::START);
    let (sender, mailbox) = mailbox();
    sender.send(1).unwrap();
    sender.send(2).unwrap();
    // A deadline already come, and one declared unanswered, still give
    // what was sent, oldest first.
    time.unanswered();
    assert_eq!(mailbox.receive(&*time, time.now()), Received::Message(1));
    assert_eq!(
        mailbox.receive(&*time, after(&*time, 10)),
        Received::Message(2)
    );
    // The mark was left for the wait that blocks.
    let start = time.now();
    let deadline = after(&*time, 10);
    assert_eq!(mailbox.receive(&*time, deadline), Received::Deadline);
    assert_eq!(time.now(), deadline);
    assert_ne!(start, deadline);
}

#[test]
fn a_blocked_wait_ends_at_its_deadline_once_declared_unanswered() {
    let (clock, blocks) = Watched::new();
    let (_sender, mailbox) = mailbox::<u32>();
    let deadline = after(&*clock, 10);
    let waiting = Arc::clone(&clock);
    let waited = std::thread::spawn(move || mailbox.receive(&*waiting, deadline));
    assert_eq!(blocks.recv(), Ok(deadline));
    clock.time.unanswered();
    assert_eq!(waited.join().unwrap(), Received::Deadline);
    assert_eq!(clock.now(), deadline);
    assert_eq!(clock.ended.load(Ordering::SeqCst), 1);
}

#[test]
fn a_message_wakes_a_blocked_wait_and_ends_it_on_the_clock() {
    let (clock, blocks) = Watched::new();
    let (sender, mailbox) = mailbox();
    let start = clock.now();
    let deadline = after(&*clock, 10);
    let waiting = Arc::clone(&clock);
    let waited = std::thread::spawn(move || mailbox.receive(&*waiting, deadline));
    assert_eq!(blocks.recv(), Ok(deadline));
    sender.send("line").unwrap();
    assert_eq!(waited.join().unwrap(), Received::Message("line"));
    assert_eq!(clock.ended.load(Ordering::SeqCst), 1);
    // The ended wait is no longer one the time moves for: the declaration
    // waits for the next wait that blocks.
    clock.time.unanswered();
    assert_eq!(clock.now(), start);
}

#[test]
fn a_gone_sender_closes_the_mailbox_after_what_it_sent() {
    let time = VirtualTime::new();
    let (sender, mailbox) = mailbox();
    sender.send(7).unwrap();
    drop(sender);
    assert_eq!(
        mailbox.receive(&*time, after(&*time, 10)),
        Received::Message(7)
    );
    assert_eq!(mailbox.receive(&*time, after(&*time, 10)), Received::Closed);
}

#[test]
fn a_blocked_wait_sees_its_sender_go() {
    let (clock, blocks) = Watched::new();
    let (sender, mailbox) = mailbox::<u32>();
    let deadline = after(&*clock, 10);
    let waiting = Arc::clone(&clock);
    let waited = std::thread::spawn(move || mailbox.receive(&*waiting, deadline));
    assert_eq!(blocks.recv(), Ok(deadline));
    let start = clock.now();
    drop(sender);
    assert_eq!(waited.join().unwrap(), Received::Closed);
    assert_eq!(clock.now(), start, "no time passed");
}

#[test]
fn a_message_to_a_gone_mailbox_comes_back() {
    let (sender, mailbox) = mailbox();
    drop(mailbox);
    assert_eq!(sender.send(3), Err(Unread(3)));
}

#[test]
fn a_span_past_the_contract_never_comes() {
    assert_eq!(
        span(std::time::Duration::MAX),
        Duration::from_micros(u64::MAX)
    );
    assert_eq!(
        span(std::time::Duration::from_millis(1500)),
        Duration::from_micros(1_500_000)
    );
}
