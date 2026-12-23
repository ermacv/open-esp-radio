//! The messages of one sender to one reader, whose wait for the next one is
//! bounded by a [`WaitClock`].

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::{Wake, Waker},
};

use oer_portable_time_values::Instant;

use crate::WaitClock;

/// A sender and the mailbox it writes to.
pub fn mailbox<T: Send + 'static>() -> (Sender<T>, Mailbox<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            messages: VecDeque::new(),
            sender_held: true,
            mailbox_held: true,
        }),
        changed: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&shared));
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Mailbox { shared, waker },
    )
}

struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

struct State<T> {
    /// Sent and not yet received, oldest first.
    messages: VecDeque<T>,
    /// The sender may still send.
    sender_held: bool,
    /// The mailbox may still receive.
    mailbox_held: bool,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A clock wakes a waiting reader as a message does: through the state's
/// lock, so the notification cannot fall between the reader's look at the
/// state and its block.
impl<T: Send + 'static> Wake for Shared<T> {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let _state = self.lock();
        self.changed.notify_all();
    }
}

/// The sending end: its drop tells the mailbox that nothing more comes.
pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

/// A message the mailbox's reader let go of before it was sent.
#[derive(Debug, Eq, PartialEq)]
pub struct Unread<T>(pub T);

impl<T> Sender<T> {
    /// Put `message` in the mailbox; it is returned when the mailbox is
    /// gone.
    pub fn send(&self, message: T) -> Result<(), Unread<T>> {
        let mut state = self.shared.lock();
        if !state.mailbox_held {
            return Err(Unread(message));
        }
        state.messages.push_back(message);
        self.shared.changed.notify_all();
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.sender_held = false;
        self.shared.changed.notify_all();
    }
}

/// What a wait for the next message found.
#[derive(Debug, Eq, PartialEq)]
pub enum Received<T> {
    Message(T),
    /// The deadline came first.
    Deadline,
    /// The sender is gone and every message it sent was received.
    Closed,
}

/// The receiving end.
pub struct Mailbox<T> {
    shared: Arc<Shared<T>>,
    /// Wakes this mailbox's wait on the clock.
    waker: Waker,
}

impl<T> Mailbox<T> {
    /// The next message, or why there is none before `deadline` of `clock`.
    /// A message already sent is received whatever the time.
    pub fn receive(&self, clock: &dyn WaitClock, deadline: Instant) -> Received<T> {
        let mut state = self.shared.lock();
        let received = loop {
            if let Some(message) = state.messages.pop_front() {
                break Received::Message(message);
            }
            if !state.sender_held {
                break Received::Closed;
            }
            if clock.now() >= deadline {
                break Received::Deadline;
            }
            // Asked under the state's lock: the clock's waking takes it,
            // so it comes after this wait blocks.
            let timeout = clock.wake_at(deadline, &self.waker);
            if timeout.is_zero() {
                continue;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, timeout)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        drop(state);
        clock.ended(&self.waker);
        received
    }
}

impl<T> Drop for Mailbox<T> {
    /// What was sent and not received is let go now, and the sender's next
    /// message is refused.
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.mailbox_held = false;
        state.messages.clear();
    }
}
