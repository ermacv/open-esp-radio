use std::{cell::Cell, pin::pin, rc::Rc, sync::Arc, task::Wake};

use super::*;
use crate::{
    Root, SoftwareInterrupt,
    task::{
        Current, TaskIndex, poll_round,
        tests::{TestBinding, ready, task_of},
    },
};
use core::task::Waker;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_soc_espressif_family_drivers_system_timer::Rate;

/// The executor the tests' roots run on.
const EXECUTOR: u8 = 1;
const ON: SoftwareInterrupt = SoftwareInterrupt::constant::<EXECUTOR>();
/// The counter's steps in a microsecond.
const RATE: u64 = 16;

std::thread_local! {
    /// This test thread's counter, in microseconds.
    static COUNTED: Cell<u64> = const { Cell::new(0) };
}

fn mark(index: TaskIndex) {
    ready(ON).mark(index);
}

/// The latch of this test thread's counter.
pub struct Counter;
static COUNTER: Counter = Counter;
impl CounterLatch for Counter {
    const RATE: Rate = Rate::constant::<16>();
    fn update(&self) {}
    fn valid(&self) -> bool {
        true
    }
    fn high(&self) -> u32 {
        u32::try_from((COUNTED.get() * RATE) >> 32).unwrap()
    }
    fn low(&self) -> u32 {
        u32::try_from((COUNTED.get() * RATE) & u64::from(u32::MAX)).unwrap()
    }
}

impl Counts for TestBinding {
    type Counter = Counter;
}

/// Run `rounds` rounds of `roots`, the counter `step` further before each.
fn run(waits: &Waits, roots: &mut impl crate::Roots, rounds: u32, step: Duration) {
    let current = Current::new();
    for _ in 0..rounds {
        COUNTED.set(COUNTED.get() + step.as_micros());
        waits.take_due(count(&COUNTER), mark);
        poll_round::<TestBinding, _>(ON, ready(ON), &current, &mut *roots);
    }
}

fn timer(waits: &Waits) -> Timer<'_, TestBinding, EXECUTOR> {
    Timer::of(SystemClock::of(&COUNTER), waits)
}

fn after(micros: u64) -> Instant {
    image_instant(Duration::from_micros(micros))
}

#[test]
fn a_root_waits_by_its_timer_and_is_polled_only_when_it_is_due() {
    let waits = Waits::new();
    let (polls, ended) = (Cell::new(0), Cell::new(None));
    let mut task = pin!(async {
        let timer = timer(&waits);
        let mut wait = pin!(timer.wait_until(after(30)));
        core::future::poll_fn(|cx| {
            polls.set(polls.get() + 1);
            wait.as_mut().poll(cx)
        })
        .await;
        ended.set(Some(COUNTED.get()));
    });
    let mut roots = Root::new(task.as_mut());
    mark(TaskIndex::constant::<0>());
    run(&waits, &mut roots, 6, Duration::from_micros(10));
    assert_eq!(ended.get(), Some(30));
    assert_eq!(polls.get(), 2, "once to register, once when it is due");
}

/// A waker that is no executor's, as a join makes for each child: it wakes its parent.
struct Child(std::sync::atomic::AtomicBool);
impl Wake for Child {
    fn wake(self: Arc<Self>) {
        self.0.store(true, core::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn a_wait_behind_a_waker_of_its_own_ends_when_due_and_the_other_roots_run_meanwhile() {
    let waits = Waits::new();
    let ended = Cell::new(None);
    let beside = Rc::new(Cell::new(0));
    let mut parent = pin!(async {
        let child = Arc::new(Child(false.into()));
        let timer = timer(&waits);
        let mut wait = pin!(timer.wait_until(after(30)));
        core::future::poll_fn(|cx| {
            let waker = Waker::from(Arc::clone(&child));
            let polled = wait.as_mut().poll(&mut Context::from_waker(&waker));
            // The child asked to be polled again: its parent passes that on.
            if child.0.swap(false, core::sync::atomic::Ordering::SeqCst) {
                cx.waker().wake_by_ref();
            }
            polled
        })
        .await;
        ended.set(Some(COUNTED.get()));
    });
    let mut other = pin!(core::future::poll_fn(|cx| {
        beside.set(beside.get() + 1);
        cx.waker().wake_by_ref();
        Poll::Pending
    }));
    let mut roots = (Root::new(parent.as_mut()), Root::new(other.as_mut()));
    mark(TaskIndex::constant::<0>());
    mark(TaskIndex::constant::<1>());
    run(&waits, &mut roots, 4, Duration::from_micros(10));
    assert_eq!(ended.get(), Some(30));
    assert_eq!(beside.get(), 4, "the other root is polled in each round");
}

#[test]
fn a_deadline_that_passed_ends_at_once_and_one_past_the_axis_never() {
    let waits = Waits::new();
    let polled = |deadline| {
        let timer = timer(&waits);
        let mut wait = pin!(timer.wait_until(deadline));
        let polled = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        polled.is_ready()
    };
    COUNTED.set(50);
    assert!(polled(Instant::EPOCH), "before the counter's zero");
    assert!(polled(after(50)), "now");
    assert!(!polled(after(51)));
    assert!(!polled(Instant::from_micros(u64::MAX)));
}

#[test]
fn a_clock_goes_anywhere_and_reads_what_the_timer_reads() {
    fn copies<T: Copy + Send + 'static>(value: T) -> (T, T) {
        (value, value)
    }
    let (clock, again) = copies(SystemClock::<TestBinding>::of(&COUNTER));
    COUNTED.set(7);
    assert_eq!(clock.now(), after(7));
    assert_eq!(clock.count(), Count::new(7 * RATE));
    assert_eq!(again.now(), timer(&Waits::new()).now());
}

/// Another executor's task has its deadline in another place, so it is woken at once: its
/// index would name a task of this one.
#[test]
fn a_wait_polled_by_another_executor_s_task_is_woken_at_once_and_stands_nowhere() {
    let waits = Waits::new();
    let timer = timer(&waits);
    let mut wait = pin!(timer.wait_until(after(30)));
    let other = task_of(SoftwareInterrupt::Zero, 3);
    let polled = wait
        .as_mut()
        .poll(&mut Context::from_waker(&other.waker::<TestBinding>()));
    assert!(polled.is_pending());
    assert!(
        ready(SoftwareInterrupt::Zero).any(Length::constant::<4>()),
        "it asks again"
    );
    assert_eq!(waits.earliest(), None);
    let own = task_of(ON, 3);
    let polled = wait
        .as_mut()
        .poll(&mut Context::from_waker(&own.waker::<TestBinding>()));
    assert!(polled.is_pending());
    assert_eq!(waits.earliest(), Some(Count::new(30 * RATE)));
}
