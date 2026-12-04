//! Virtual time for tests: it moves only when the test says a wait goes
//! unanswered.

use std::{
    sync::{Arc, Mutex, PoisonError},
    task::Waker,
};

use oer_portable_clock::Clock as _;
use oer_portable_time::Instant;
use oer_portable_time_virtual::VirtualClock;

use crate::WaitClock;

/// How long a wait blocks without its test saying it will not be answered,
/// in the host's time, before the virtual time gives it up and moves to its
/// deadline: the bound that only ends a hung test.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// Virtual time for one test's waits: it stands still until the test
/// declares a wait unanswered ([`VirtualTime::unanswered`]), which moves it
/// to that wait's deadline. Answered waits never see their deadline: a
/// test's timeouts are what the code passes, in virtual time.
pub struct VirtualTime {
    inner: Mutex<Inner>,
}

struct Inner {
    clock: VirtualClock<1>,
    /// The waits that block now, one a waker.
    waits: Vec<Blocked>,
    /// Unanswered waits declared before they blocked: each ends the next
    /// wait that blocks at its deadline.
    unanswered: usize,
}

struct Blocked {
    waker: Waker,
    deadline: Instant,
    /// When, in the host's time, the wait first blocked for this deadline.
    since: std::time::Instant,
}

impl VirtualTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                clock: VirtualClock::new(),
                waits: Vec::new(),
                unanswered: 0,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is waited for now is answered with nothing:
    /// time moves to the deadline of the wait that blocks, or, when none
    /// blocks yet, to the deadline of the next one that does.
    pub fn unanswered(&self) {
        let woken = {
            let mut inner = self.lock();
            let now = inner.clock.now();
            let Some(deadline) = inner
                .waits
                .iter()
                .map(|wait| wait.deadline)
                .filter(|deadline| *deadline > now)
                .min()
            else {
                inner.unanswered = inner.unanswered.saturating_add(1);
                return;
            };
            inner.clock.advance_to(deadline);
            let (woken, waiting) = std::mem::take(&mut inner.waits)
                .into_iter()
                .partition::<Vec<_>, _>(|wait| wait.deadline <= deadline);
            inner.waits = waiting;
            woken
        };
        // Outside the lock: a waker takes its waiter's state, whose holder
        // may be asking this clock.
        for wait in woken {
            wait.waker.wake();
        }
    }
}

impl oer_portable_clock::Clock for VirtualTime {
    fn now(&self) -> Instant {
        self.lock().clock.now()
    }
}

impl WaitClock for VirtualTime {
    /// Wakes no one: its own caller holds its waiter's state, which a
    /// waker takes. A wait it moves time for returns at once and looks again.
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration {
        let mut inner = self.lock();
        if inner.clock.now() >= deadline {
            return std::time::Duration::ZERO;
        }
        if inner.unanswered > 0 {
            inner.unanswered = inner.unanswered.saturating_sub(1);
            inner.clock.advance_to(deadline);
            return std::time::Duration::ZERO;
        }
        let since = match inner
            .waits
            .iter()
            .position(|wait| wait.waker.will_wake(waker))
        {
            Some(index) => {
                let wait = inner.waits.swap_remove(index);
                if wait.deadline == deadline {
                    wait.since
                } else {
                    std::time::Instant::now()
                }
            }
            None => std::time::Instant::now(),
        };
        let blocked = since.elapsed();
        if blocked >= PATIENCE {
            inner.clock.advance_to(deadline);
            return std::time::Duration::ZERO;
        }
        inner.waits.push(Blocked {
            waker: waker.clone(),
            deadline,
            since,
        });
        PATIENCE.saturating_sub(blocked)
    }

    fn ended(&self, waker: &Waker) {
        self.lock()
            .waits
            .retain(|wait| !wait.waker.will_wake(waker));
    }
}
