use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    task::Waker,
};

use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::{Duration, Instant};

use crate::{Received, Unread, VirtualTime, WaitClock, mailbox, span};

/// Virtual time that tells the test each wait about to block and counts the
/// waits that ended. A wait that blocks is woken by its mailbox or by the
/// time's declaration: a missed wake hangs the test.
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

impl oer_portable_time_contracts_clock::Clock for Watched {
    fn now(&self) -> Instant {
        self.time.now()
    }
}

impl WaitClock for Watched {
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration {
        let timeout = self.time.wake_at(deadline, waker);
        if !timeout.is_zero() {
            self.blocking.lock().unwrap().send(deadline).unwrap();
        }
        timeout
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
    assert_eq!(time.now(), oer_portable_time_model::START);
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
fn a_declaration_wakes_every_wait_up_to_the_earliest_deadline_and_no_later_one() {
    let (clock, blocks) = Watched::new();
    let (_early_sender, early) = mailbox::<u32>();
    let (_same_sender, same) = mailbox::<u32>();
    let (_late_sender, late) = mailbox::<u32>();
    let first = after(&*clock, 10);
    let second = after(&*clock, 20);
    let wait = |mailbox: crate::Mailbox<u32>, deadline| {
        let waiting = Arc::clone(&clock);
        std::thread::spawn(move || (mailbox.receive(&*waiting, deadline), waiting.now()))
    };
    let late = wait(late, second);
    assert_eq!(blocks.recv(), Ok(second));
    let early = wait(early, first);
    assert_eq!(blocks.recv(), Ok(first));
    let same = wait(same, first);
    assert_eq!(blocks.recv(), Ok(first));
    clock.time.unanswered();
    assert_eq!(early.join().unwrap(), (Received::Deadline, first));
    assert_eq!(same.join().unwrap(), (Received::Deadline, first));
    assert_eq!(clock.ended.load(Ordering::SeqCst), 2);
    assert_eq!(clock.now(), first, "the later wait still blocks");
    clock.time.unanswered();
    assert_eq!(late.join().unwrap(), (Received::Deadline, second));
}

#[test]
fn a_span_that_passes_ends_the_waits_it_reaches_and_no_later_one() {
    let (clock, blocks) = Watched::new();
    let (_near_sender, near) = mailbox::<u32>();
    let (far_sender, far) = mailbox::<u32>();
    let wait = |mailbox: crate::Mailbox<u32>, deadline| {
        let waiting = Arc::clone(&clock);
        std::thread::spawn(move || mailbox.receive(&*waiting, deadline))
    };
    let first = after(&*clock, 10);
    let near = wait(near, first);
    assert_eq!(blocks.recv(), Ok(first));
    let second = after(&*clock, 20);
    let far = wait(far, second);
    assert_eq!(blocks.recv(), Ok(second));
    clock.time.advance(std::time::Duration::from_secs(12));
    assert_eq!(near.join().unwrap(), Received::Deadline);
    assert_eq!(clock.now(), first.saturating_add(Duration::from_secs(2)));
    far_sender.send(7).unwrap();
    assert_eq!(far.join().unwrap(), Received::Message(7));
}

#[test]
fn declarations_made_before_any_wait_end_the_next_waits_in_turn() {
    let time = VirtualTime::new();
    let (_sender, mailbox) = mailbox::<u32>();
    time.unanswered();
    time.unanswered();
    let first = after(&*time, 10);
    assert_eq!(mailbox.receive(&*time, first), Received::Deadline);
    assert_eq!(time.now(), first);
    let second = after(&*time, 5);
    assert_eq!(mailbox.receive(&*time, second), Received::Deadline);
    assert_eq!(time.now(), second);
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
