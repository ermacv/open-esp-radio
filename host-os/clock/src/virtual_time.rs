//! Virtual time for tests: it moves only when the test says that a wait goes
//! unanswered, or that a span of it passes.

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
    task::Waker,
};

use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Instant;

use crate::WaitClock;

/// Virtual time for one test's waits: it stands still until the test
/// declares a wait unanswered ([`VirtualTime::unanswered`]), which moves it
/// to that wait's deadline. Answered waits never see their deadline: a
/// test's timeouts are what the code passes, in virtual time. It reads no
/// host time: a wait that is neither woken nor declared unanswered blocks,
/// and a missed wake hangs its test.
pub struct VirtualTime {
    inner: Mutex<Inner>,
}

struct Inner {
    clock: VirtualClock<1>,
    pending: Pending,
}

/// What the time waits for: blocked waits, or declarations made while none
/// blocked. Never both: a wait that blocks takes a declaration, and a
/// declaration made while waits block moves the time for them. So time
/// moved for a declaration passes no blocked wait's deadline.
enum Pending {
    /// The waits that block now, one a waker, each until a deadline later
    /// than now: a wait blocks only before its deadline, and time moves
    /// for the waits that block by waking every one it reaches.
    Blocked(Vec<Blocked>),
    /// Unanswered waits declared while none blocked: each ends the next
    /// wait that blocks at its deadline.
    Unanswered(NonZeroUsize),
}

struct Blocked {
    waker: Waker,
    deadline: Instant,
}

impl VirtualTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                clock: VirtualClock::new(),
                pending: Pending::Blocked(Vec::new()),
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is waited for now is answered with nothing: time moves to the
    /// earliest deadline of the waits that block, and every wait at or
    /// before it is woken; when none blocks yet, to the deadline of the
    /// next one that does.
    pub fn unanswered(&self) {
        let woken = {
            let mut inner = self.lock();
            match &mut inner.pending {
                Pending::Unanswered(count) => {
                    *count = count.saturating_add(1);
                    return;
                }
                Pending::Blocked(waits) => {
                    // Every blocked deadline is later than now: none, and
                    // only then, when no wait blocks.
                    let Some(deadline) = waits.iter().map(|wait| wait.deadline).min() else {
                        inner.pending = Pending::Unanswered(NonZeroUsize::MIN);
                        return;
                    };
                    inner.reach(deadline)
                }
            }
        };
        wake(woken);
    }

    /// `time` passes: every wait whose deadline comes in it is woken.
    pub fn advance(&self, time: std::time::Duration) {
        let woken = {
            let mut inner = self.lock();
            let now = inner.clock.now().saturating_add(crate::span(time));
            inner.reach(now)
        };
        wake(woken);
    }
}

impl Inner {
    /// Move the time to `now`: the waits whose deadline it reaches.
    fn reach(&mut self, now: Instant) -> Vec<Blocked> {
        self.clock.advance_to(now);
        let Pending::Blocked(waits) = &mut self.pending else {
            return Vec::new();
        };
        let (woken, waiting) = std::mem::take(waits)
            .into_iter()
            .partition(|wait| wait.deadline <= now);
        *waits = waiting;
        woken
    }
}

/// Wake `waits`, outside the clock's lock: a waker takes its waiter's state,
/// whose holder may be asking this clock.
fn wake(waits: Vec<Blocked>) {
    for wait in waits {
        wait.waker.wake();
    }
}

impl oer_portable_time_contracts_clock::Clock for VirtualTime {
    fn now(&self) -> Instant {
        self.lock().clock.now()
    }
}

impl WaitClock for VirtualTime {
    /// Wakes no one: its own caller holds its waiter's state, which a
    /// waker takes. Time moves here only for a declaration, which no
    /// blocked wait stands beside ([`Pending`]), so no other wait's deadline
    /// passes with it; the wait it moves time for returns at once and looks
    /// again. A wait that blocks blocks until it is woken: the answer
    /// `Duration::MAX` reads no host time.
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration {
        let mut inner = self.lock();
        if inner.clock.now() >= deadline {
            return std::time::Duration::ZERO;
        }
        match &mut inner.pending {
            Pending::Unanswered(count) => {
                inner.pending = match NonZeroUsize::new(count.get().saturating_sub(1)) {
                    Some(left) => Pending::Unanswered(left),
                    None => Pending::Blocked(Vec::new()),
                };
                inner.clock.advance_to(deadline);
                std::time::Duration::ZERO
            }
            Pending::Blocked(waits) => {
                waits.retain(|wait| !wait.waker.will_wake(waker));
                waits.push(Blocked {
                    waker: waker.clone(),
                    deadline,
                });
                std::time::Duration::MAX
            }
        }
    }

    fn ended(&self, waker: &Waker) {
        if let Pending::Blocked(waits) = &mut self.lock().pending {
            waits.retain(|wait| !wait.waker.will_wake(waker));
        }
    }
}
