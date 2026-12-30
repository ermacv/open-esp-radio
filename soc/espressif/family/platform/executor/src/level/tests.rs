//! A level task over the interrupt table's fake controller: its line's
//! stores are logged, and a small model of the line (its enable and pending
//! bits, an edge-triggered entry) replays them, so that each entry of the
//! task's vector is the entry the hardware would make.

use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use core::task::{Context, Poll, Waker};
use std::sync::Mutex;
use std::vec::Vec;

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_interrupt_table::TaskPart;

use static_assertions::assert_not_impl_any;

use super::place::Ended;
use super::{LevelAlarm, LevelLine, LevelTimer, Resting, Running, bind, drive};
use crate::task::{WakingHart, tests::TestBinding};

oer_soc_espressif_family_interrupt_table::__fake_parts!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: FAKE_LINES,
    handler_attributes: [];
    byte: [FakeByte];
    contexts { app: 1; task: 2; }
    task: TaskToken = TaskPart => TestLevel, line 34, context task, hart 0, Task;
}

/// The pend a level waker of the tests' binding stores.
pub(crate) type TestPend = FakeTaskPend;

/// The task's line entered: the tests stand in for the hardware.
#[expect(unsafe_code, reason = "a test stands in for the line")]
fn entered() {
    use oer_soc_espressif_family_interrupt_table::Entry as _;
    // SAFETY: the tests hold the line's lock and enter it once at a time.
    unsafe { TaskToken::PROOF.vector().enter() }
}

/// The hart the tests' level wakes run on: 0 unless a test says another.
static HART: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn waking_hart() -> WakingHart {
    match HART.load(Ordering::Relaxed) {
        0 => WakingHart::Hart0(OnHart::host()),
        _ => WakingHart::Hart1(OnHart::host()),
    }
}

/// The task: `SELF_WAKES` self-wakes, then its output, the number of its
/// polls. The start names how many.
pub struct Steps {
    left: u8,
    polls: u32,
}

/// The polls of every run of the task.
static POLLS: AtomicUsize = AtomicUsize::new(0);
/// A waker the task kept, for a test that wakes it later.
static KEPT: Mutex<Option<Waker>> = Mutex::new(None);
/// How many polls before the task keeps its waker; `u8::MAX` never.
static KEEP_AT: AtomicU8 = AtomicU8::new(u8::MAX);

impl core::future::Future for Steps {
    type Output = u32;
    fn poll(mut self: core::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u32> {
        POLLS.fetch_add(1, Ordering::Relaxed);
        self.polls += 1;
        if KEEP_AT.load(Ordering::Relaxed) == self.left
            && let Ok(mut kept) = KEPT.lock()
        {
            *kept = Some(cx.waker().clone());
        }
        if self.left == 0 {
            return Poll::Ready(self.polls);
        }
        self.left -= 1;
        // The interpreter's self-yield, as the PHY makes it.
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

crate::level_task! {
    pub TestLevel: TaskToken, TestBinding {
        start: u8, future: Steps, output: u32,
    } = make;
}

fn make(start: u8, _own: super::OwnLevel) -> Steps {
    Steps {
        left: start,
        polls: 0,
    }
}

/// The line's model: its enable and pending bits, from the holder's stores
/// in their order. An entry is taken while it is enabled and pended, after
/// the store that made it so, which clears the pending bit; a pend in the
/// entry is taken after it.
struct Line {
    log: TaskLog,
    read: usize,
    bits: Bits,
    entries: u32,
}

/// The line's two bits.
#[derive(Clone, Copy, Default)]
struct Bits {
    enabled: Bit,
    pended: Bit,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Bit {
    #[default]
    Clear,
    Set,
}

impl Line {
    /// Replay the stores since the last call, then take every entry they
    /// leave due.
    fn run(&mut self) {
        loop {
            let write = self.log.lock().unwrap().get(self.read).copied();
            if let Some((line, write)) = write {
                self.read += 1;
                assert_eq!(line, 34, "the task's own line");
                match write {
                    TaskWrite::Enable => self.bits.enabled = Bit::Set,
                    TaskWrite::Disable => self.bits.enabled = Bit::Clear,
                    TaskWrite::Clear => self.bits.pended = Bit::Clear,
                    TaskWrite::Pend | TaskWrite::PendFromHart1 => self.bits.pended = Bit::Set,
                }
            }
            // An entry is taken after each store that leaves it due, before
            // the next store: the owner runs below the entry.
            if self.bits.enabled == Bit::Set && self.bits.pended == Bit::Set {
                self.bits.pended = Bit::Clear;
                self.entries += 1;
                entered();
            } else if write.is_none() {
                return;
            } else {
                // A store that leaves no entry due: the next one.
            }
        }
    }
}

/// The task's line, bound once for every test (the table's tokens are taken
/// once a process), with the proof of its rest and its store log: each test
/// takes them and gives them back retired, one at a time.
type TestLine = LevelLine<TestLevel, FakeTaskControl>;
type Shared = Option<(TestLine, Resting<TestLevel>, TaskLog)>;
static SHARED: Mutex<Shared> = Mutex::new(None);

/// The task's line and the model of it, for one test: the guard keeps the
/// other tests out until [`give_back`].
fn bound() -> (
    TestLine,
    Resting<TestLevel>,
    Line,
    std::sync::MutexGuard<'static, Shared>,
) {
    let mut shared = SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (line, resting, log) = shared.take().unwrap_or_else(|| {
        let controller = FakeController::<0>::new();
        let log = std::sync::Arc::clone(&controller.task_log);
        let router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(
            controller,
            InterruptTable,
        );
        let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
        let (line, resting, _bound) = bind::<TestLevel, _, 0, _>(&router, tokens.task);
        (line, resting, log)
    });
    let read = log.lock().unwrap().len();
    let model = Line {
        log: std::sync::Arc::clone(&log),
        read,
        bits: Bits::default(),
        entries: 0,
    };
    (line, resting, model, shared)
}

/// Give the retired line back for the next test.
fn give_back(
    line: TestLine,
    resting: Resting<TestLevel>,
    model: &Line,
    mut shared: std::sync::MutexGuard<'static, Shared>,
) {
    *shared = Some((line, resting, std::sync::Arc::clone(&model.log)));
}

fn end_of(
    line: &mut TestLine,
    running: Running<TestLevel>,
) -> Result<(super::Ended<TestLevel>, u32), Running<TestLevel>> {
    line.poll_ended(running, &mut Context::from_waker(Waker::noop()))
}

#[test]
fn a_level_waker_s_word_is_even() {
    use super::LevelHost as _;
    assert_eq!(
        TestLevel::place().wake_data() as usize & 1,
        0,
        "the pend slot's address, which no task's word is"
    );
}

#[test]
fn a_start_enters_once_and_each_wake_in_the_poll_exactly_once_more() {
    let (mut line, resting, mut model, shared) = bound();
    POLLS.store(0, Ordering::Relaxed);
    let running = line.start(resting, 3, &OnHart::host());
    assert_eq!(model.entries, 0, "no entry before the line's own");
    model.run();
    assert_eq!(model.entries, 4, "the start's entry and one a self-wake");
    assert_eq!(POLLS.load(Ordering::Relaxed), 4);
    let (ended, output) = end_of(&mut line, running).ok().expect("the task returned");
    let resting = line.retire(ended, &OnHart::host());
    assert_eq!(output, 4, "the output came with the end");
    give_back(line, resting, &model, shared);
}

#[test]
fn the_end_is_not_given_before_the_future_returns() {
    let (mut line, resting, mut model, shared) = bound();
    let running = line.start(resting, 2, &OnHart::host());
    let Err(running) = end_of(&mut line, running) else {
        panic!("not polled yet");
    };
    // One entry only: take the start's, not the self-wake's.
    model.bits.enabled = Bit::Set;
    let writes: Vec<_> = model.log.lock().unwrap()[model.read..].to_vec();
    model.read += writes.len();
    entered();
    let Err(running) = end_of(&mut line, running) else {
        panic!("the future is still pending");
    };
    model.run();
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

#[test]
fn a_retirement_disables_then_clears_and_a_second_start_runs_as_the_first() {
    let (mut line, resting, mut model, shared) = bound();
    let running = line.start(resting, 1, &OnHart::host());
    model.run();
    let (ended, first) = end_of(&mut line, running).ok().expect("ended");
    let before = model.log.lock().unwrap().len();
    let resting = line.retire(ended, &OnHart::host());
    let stores: Vec<_> = model.log.lock().unwrap()[before..]
        .iter()
        .map(|(_, write)| *write)
        .collect();
    assert_eq!(stores, [TaskWrite::Disable, TaskWrite::Clear]);
    model.run();
    let entries = model.entries;
    let running = line.start(resting, 1, &OnHart::host());
    model.run();
    assert_eq!(
        model.entries - entries,
        2,
        "the second run's entries are the first's"
    );
    let (ended, second) = end_of(&mut line, running).ok().expect("ended again");
    let resting = line.retire(ended, &OnHart::host());
    assert_eq!((first, second), (2, 2));
    give_back(line, resting, &model, shared);
}

#[test]
fn an_entry_after_the_end_finds_the_place_ended_and_does_nothing() {
    let (mut line, resting, mut model, shared) = bound();
    POLLS.store(0, Ordering::Relaxed);
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    assert_eq!(POLLS.load(Ordering::Relaxed), 1);
    // Late alarms: the handler pends the line, and one entry leaves the place as it found it.
    for entries in [2, 3] {
        model.log.lock().unwrap().push((34, TaskWrite::Pend));
        model.run();
        assert_eq!(model.entries, entries, "the line entered");
        assert_eq!(POLLS.load(Ordering::Relaxed), 1, "and polled nothing");
    }
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

#[test]
fn a_waker_kept_past_the_retirement_polls_nothing_more_than_the_start_s_own() {
    let (mut line, resting, mut model, shared) = bound();
    KEEP_AT.store(0, Ordering::Relaxed);
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    KEEP_AT.store(u8::MAX, Ordering::Relaxed);
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    let kept = KEPT
        .lock()
        .unwrap()
        .take()
        .expect("the task kept its waker");
    // The stale wake pends the disabled line: no entry.
    kept.wake();
    let entries = model.entries;
    model.run();
    assert_eq!(model.entries, entries, "a disabled line is not entered");
    POLLS.store(0, Ordering::Relaxed);
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    assert_eq!(
        model.entries - entries,
        2,
        "the stale pend's entry at the enable, then the start's own"
    );
    assert_eq!(
        POLLS.load(Ordering::Relaxed),
        1,
        "the stale pend's entry runs the start; the start's own finds it ended"
    );
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

/// A wake from hart 1 stores the line's pending byte by hart 1's way, once, and the line is entered
/// as by a wake of its own hart.
#[test]
fn a_level_is_woken_from_hart_1() {
    let (mut line, resting, mut model, shared) = bound();
    KEEP_AT.store(0, Ordering::Relaxed);
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    KEEP_AT.store(u8::MAX, Ordering::Relaxed);
    let kept = KEPT
        .lock()
        .unwrap()
        .take()
        .expect("the task kept its waker");
    let (entries, stores) = (model.entries, model.log.lock().unwrap().len());
    HART.store(1, Ordering::Relaxed);
    kept.wake_by_ref();
    HART.store(0, Ordering::Relaxed);
    assert_eq!(
        model.log.lock().unwrap().get(stores..),
        Some(&[(34, TaskWrite::PendFromHart1)][..])
    );
    model.run();
    assert_eq!(model.entries - entries, 1);
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

/// A virtual clock in microseconds.
#[derive(Default)]
struct Clock(core::cell::Cell<u64>);

impl oer_portable_time_contracts_clock::Clock for Clock {
    fn now(&self) -> Instant {
        Instant::from_micros(self.0.get())
    }
}

/// An alarm that logs what its driver asks.
#[derive(Default)]
struct Alarm(Vec<Option<u64>>);

impl LevelAlarm for Alarm {
    fn arm_after(&mut self, delay: Duration) {
        self.0.push(Some(delay.as_micros()));
    }
    fn disarm(&mut self) {
        self.0.push(None);
    }
}

fn poll<F: core::future::Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn two_waits_pending_at_once_each_end_at_its_time_and_the_driver_disarms_at_the_end() {
    use oer_portable_time_contracts_clock::Timer as _;
    let timer = LevelTimer::new(Clock::default());
    let mut alarm = Alarm::default();
    let body = async {
        let first = timer.wait_until(Instant::from_micros(300));
        let second = timer.wait_until(Instant::from_micros(100));
        let (mut first, mut second) = (core::pin::pin!(first), core::pin::pin!(second));
        core::future::poll_fn(|cx| {
            let a = first.as_mut().poll(cx);
            let b = second.as_mut().poll(cx);
            if a.is_ready() && b.is_ready() {
                Poll::Ready(oer_portable_time_contracts_clock::Clock::now(&timer))
            } else {
                Poll::Pending
            }
        })
        .await
    };
    {
        let body = core::pin::pin!(body);
        let mut driven = core::pin::pin!(drive(&timer, &mut alarm, body));
        assert!(poll(driven.as_mut()).is_pending());
        timer.clock.0.set(100);
        assert!(poll(driven.as_mut()).is_pending());
        timer.clock.0.set(300);
        assert_eq!(
            poll(driven.as_mut()),
            Poll::Ready(Instant::from_micros(300))
        );
    }
    assert_eq!(
        alarm.0,
        [Some(100), Some(200), None],
        "the earliest first, then the other, then the take-down"
    );
}

#[test]
fn a_wait_withdrawn_leaves_no_alarm_at_its_deadline() {
    use oer_portable_time_contracts_clock::Timer as _;
    let timer = LevelTimer::new(Clock::default());
    let mut alarm = Alarm::default();
    let step = core::cell::Cell::new(0);
    let body = core::future::poll_fn(|cx| {
        step.set(step.get() + 1);
        if step.get() == 1 {
            // Asked once, then not again: withdrawn.
            let _ = core::pin::pin!(timer.wait_until(Instant::from_micros(500))).poll(cx);
        }
        Poll::<()>::Pending
    });
    {
        let body = core::pin::pin!(body);
        let mut driven = core::pin::pin!(drive(&timer, &mut alarm, body));
        assert!(poll(driven.as_mut()).is_pending());
        assert!(poll(driven.as_mut()).is_pending());
    }
    assert_eq!(alarm.0, [Some(500), None], "armed once, then disarmed");
}

#[test]
fn a_pend_while_the_line_is_disabled_enters_nothing_and_gives_one_more_entry_at_the_start() {
    let (mut line, resting, mut model, shared) = bound();
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    model.run();
    let entries = model.entries;
    // The owner's pend while the line is disabled: no entry, the byte kept.
    model.log.lock().unwrap().push((34, TaskWrite::Pend));
    model.run();
    assert_eq!(model.entries, entries, "a disabled line is not entered");
    POLLS.store(0, Ordering::Relaxed);
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    assert_eq!(
        model.entries - entries,
        2,
        "the kept pend's entry at the enable, then the start's own"
    );
    assert_eq!(
        POLLS.load(Ordering::Relaxed),
        1,
        "the future ends at its first poll"
    );
    let (ended, _output) = end_of(&mut line, running).ok().expect("ended");
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

/// A wait for the end that is let go took nothing, before the end and after it: the next one is told of
/// the end, which comes whole.
#[test]
fn a_wait_for_the_end_let_go_loses_nothing() {
    let (mut line, resting, mut model, shared) = bound();
    let running = line.start(resting, 0, &OnHart::host());
    assert!(poll(core::pin::pin!(line.arrived(&running))).is_pending());
    model.run();
    for _ in 0..2 {
        assert!(poll(core::pin::pin!(line.arrived(&running))).is_ready());
    }
    let (ended, output) = line.try_ended(running).ok().expect("ended");
    assert_eq!(output, 1);
    let resting = line.retire(ended, &OnHart::host());
    give_back(line, resting, &model, shared);
}

/// A driver's run of the line through the platform's contract alone.
fn run_through_the_contract<L>(
    line: &mut L,
    resting: L::Resting,
    model: &mut Line,
) -> (L::Resting, u32)
where
    L: oer_soc_espressif_family_contracts_platform::LevelTaskLine<
            Hart = OnHart<0>,
            Start = u8,
            Output = u32,
        >,
{
    let running = line.start(resting, 0, &OnHart::host());
    model.run();
    // The owner's pend after the end: the line enters and polls nothing.
    line.pend(&OnHart::host());
    model.run();
    let ended = line.poll_ended(running, &mut Context::from_waker(Waker::noop()));
    let Ok((ended, output)) = ended else {
        panic!("the task returned at its first poll");
    };
    (line.retire(ended, &OnHart::host()), output)
}

#[test]
fn a_driver_starts_pends_ends_and_retires_the_line_through_the_contract() {
    let (mut line, resting, mut model, shared) = bound();
    POLLS.store(0, Ordering::Relaxed);
    let before = model.log.lock().unwrap().len();
    let (resting, output) = run_through_the_contract(&mut line, resting, &mut model);
    let stores: Vec<_> = model.log.lock().unwrap()[before..]
        .iter()
        .map(|(_, write)| *write)
        .collect();
    assert_eq!(
        stores,
        [
            TaskWrite::Enable,
            TaskWrite::Pend,
            TaskWrite::Pend,
            TaskWrite::Disable,
            TaskWrite::Clear
        ],
        "the start's enable and pend, the owner's pend, the retirement's"
    );
    assert_eq!(model.entries, 2, "the start's entry and the pend's");
    assert_eq!(
        POLLS.load(Ordering::Relaxed),
        1,
        "the pend's entry polled nothing"
    );
    assert_eq!(output, 1, "the output came with the end");
    give_back(line, resting, &model, shared);
}

/// The size of the future a pin names.
fn pinned_size<F>(_: &core::pin::Pin<&mut F>) -> usize {
    core::mem::size_of::<F>()
}

#[test]
fn the_driver_of_a_pinned_body_is_smaller_than_the_body() {
    use oer_portable_time_contracts_clock::Timer as _;
    let timer = LevelTimer::new(Clock::default());
    let mut alarm = Alarm::default();
    // A body that holds a large local across its wait.
    let body = core::pin::pin!(async {
        let large = [1u8; 4096];
        timer.wait_until(Instant::from_micros(100)).await;
        core::hint::black_box(&large);
    });
    let body_bytes = pinned_size(&body);
    let mut driven = core::pin::pin!(drive(&timer, &mut alarm, body));
    assert!(
        pinned_size(&driven) < body_bytes,
        "the driver holds the body by its pin, not a copy: {} against {body_bytes}",
        pinned_size(&driven)
    );
    assert!(poll(driven.as_mut()).is_pending());
    timer.clock.0.set(100);
    assert_eq!(poll(driven.as_mut()), Poll::Ready(()));
}

// The owner writes the start of a place at rest without a look at its stage: a
// second proof would write it under a running task.
assert_not_impl_any!(Resting<()>: Clone, Copy, Default);

// The place of an ended task is emptied under this proof: a second one would
// empty it under the next.
assert_not_impl_any!(Ended<()>: Clone, Copy, Default);

// The end of a task is taken once a start: a second proof would wait for one that never comes.
assert_not_impl_any!(Running<()>: Clone, Copy, Default);
