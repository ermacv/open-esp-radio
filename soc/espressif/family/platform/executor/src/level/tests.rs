//! A level task over the interrupt table's fake controller: its line's
//! stores are logged, and a small model of the line (its enable and pending
//! bits, an edge-triggered entry) replays them, so that each entry of the
//! task's vector is the entry the hardware would make.

use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use core::task::{Context, Poll, Waker};
use std::boxed::Box;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::vec::Vec;

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_interrupt_table::TaskPart;

use static_assertions::assert_not_impl_any;

use super::{LevelAlarm, LevelLine, LevelTimer, Running, bind, drive};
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

/// The futures of the task that were made and not dropped.
static LIVE: AtomicUsize = AtomicUsize::new(0);

impl Drop for Steps {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

fn make(start: u8, _own: super::OwnLevel) -> Steps {
    LIVE.fetch_add(1, Ordering::Relaxed);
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

type TestLine = LevelLine<TestLevel, FakeTaskControl>;
type Runs<'l> = Running<'l, TestLevel, FakeTaskControl>;

/// A test, on its way to the one thread that has the line.
type Job = Box<dyn FnOnce(&mut TestLine, Line) + Send>;
/// How it went there: whole, or what it panicked with.
type Went = std::thread::Result<()>;

/// The one thread that has the line: the table's tokens are taken once a process, and the line leaves no context.
static ONE: Mutex<Option<(Sender<Job>, Receiver<Went>)>> = Mutex::new(None);

/// Run `test` with the task's line at rest and the model of it, one test at a time.
fn on_the_line(test: impl FnOnce(&mut TestLine, Line) + Send + 'static) {
    let mut one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (jobs, went) = one.get_or_insert_with(|| {
        let (jobs, asked) = channel::<Job>();
        let (says, went) = channel();
        std::thread::spawn(move || {
            let controller = FakeController::<0>::new();
            let log = std::sync::Arc::clone(&controller.task_log);
            let router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(
                controller,
                InterruptTable,
            );
            let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
            let (mut line, _bound) = bind::<TestLevel, _, 0, _>(&router, tokens.task);
            while let Ok(test) = asked.recv() {
                let model = Line {
                    read: log.lock().unwrap().len(),
                    log: std::sync::Arc::clone(&log),
                    bits: Bits::default(),
                    entries: 0,
                };
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    test(&mut line, model);
                }));
                if says.send(ran).is_err() {
                    return;
                }
            }
        });
        (jobs, went)
    });
    jobs.send(Box::new(test)).expect("the line's thread lives");
    let ran = went.recv().expect("it says how the test went");
    drop(one);
    if let Err(panicked) = ran {
        std::panic::resume_unwind(panicked);
    }
}

/// The output, if the task's future returned.
fn end_of(runs: &mut Runs<'_>) -> Option<u32> {
    match poll(core::pin::pin!(runs.ended())) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}

/// What was stored to the line since `from`.
fn stores(model: &Line, from: usize) -> Vec<TaskWrite> {
    model.log.lock().unwrap()[from..]
        .iter()
        .map(|(_, write)| *write)
        .collect()
}

/// What every start stores: the line shut and cleared, whatever was left, then opened and pended.
const START: [TaskWrite; 4] = [
    TaskWrite::Disable,
    TaskWrite::Clear,
    TaskWrite::Enable,
    TaskWrite::Pend,
];
const STOP: [TaskWrite; 2] = [TaskWrite::Disable, TaskWrite::Clear];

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
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        POLLS.store(0, Ordering::Relaxed);
        let mut runs = line.start(3, &hart);
        assert_eq!(model.entries, 0, "no entry before the line's own");
        model.run();
        assert_eq!(model.entries, 4, "the start's entry and one a self-wake");
        assert_eq!(POLLS.load(Ordering::Relaxed), 4);
        let output = end_of(&mut runs).expect("the task returned");
        drop(runs);
        assert_eq!(output, 4, "the output came with the end");
    });
}

#[test]
fn the_end_is_not_given_before_the_future_returns() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        let mut runs = line.start(2, &hart);
        assert_eq!(end_of(&mut runs), None, "not polled yet");
        // One entry only: take the start's, not the self-wake's.
        model.bits.enabled = Bit::Set;
        model.read = model.log.lock().unwrap().len();
        entered();
        assert_eq!(end_of(&mut runs), None, "the future is still pending");
        model.run();
        assert_eq!(end_of(&mut runs), Some(3));
        assert_eq!(end_of(&mut runs), None, "it is there once");
    });
}

#[test]
fn a_guard_s_end_shuts_the_line_then_clears_it_and_a_second_start_runs_as_the_first() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        let mut runs = line.start(1, &hart);
        model.run();
        let first = end_of(&mut runs).expect("ended");
        let before = model.read;
        drop(runs);
        assert_eq!(stores(&model, before), STOP);
        model.run();
        let entries = model.entries;
        let mut runs = line.start(1, &hart);
        model.run();
        assert_eq!(
            model.entries - entries,
            2,
            "the second run's entries are the first's"
        );
        assert_eq!((first, end_of(&mut runs)), (2, Some(2)));
    });
}

/// The guard let go while the task waits: its future is dropped there, no entry comes behind it, and the next run is a
/// first one. So it goes at each point of a run, before the first entry too, and with an output that nobody took.
#[test]
fn a_task_let_go_wherever_it_stands_leaves_its_place_empty() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        for entries in 0..=3 {
            let runs = line.start(2, &hart);
            // The line's entries one by one: the start's, then each self-wake's.
            for _ in 0..entries {
                entered();
            }
            let live = LIVE.load(Ordering::Relaxed);
            assert_eq!(live, usize::from((1..3).contains(&entries)), "{entries}");
            drop(runs);
            assert_eq!(LIVE.load(Ordering::Relaxed), 0, "{entries}");
            model.read = model.log.lock().unwrap().len();
            // A late entry finds nothing.
            POLLS.store(0, Ordering::Relaxed);
            entered();
            assert_eq!(POLLS.load(Ordering::Relaxed), 0, "{entries}");
            let mut runs = line.start(1, &hart);
            assert_eq!(end_of(&mut runs), None, "no output of the run before");
            model.run();
            assert_eq!(end_of(&mut runs), Some(2), "{entries}");
        }
    });
}

/// A guard that was forgotten leaves its task to run; the next start shuts the line and empties the place first.
#[test]
fn a_start_behind_a_forgotten_guard_begins_with_an_empty_place() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        let forgotten = core::mem::ManuallyDrop::new(line.start(200, &hart));
        entered();
        assert_eq!(LIVE.load(Ordering::Relaxed), 1);
        let _ = &forgotten;
        model.read = model.log.lock().unwrap().len();
        let before = model.read;
        let mut runs = line.start(0, &hart);
        assert_eq!(LIVE.load(Ordering::Relaxed), 0, "the old one is gone");
        assert_eq!(stores(&model, before), START);
        model.run();
        assert_eq!(end_of(&mut runs), Some(1));
    });
}

#[test]
fn an_entry_after_the_end_finds_the_place_ended_and_does_nothing() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        POLLS.store(0, Ordering::Relaxed);
        let mut runs = line.start(0, &hart);
        model.run();
        assert_eq!(POLLS.load(Ordering::Relaxed), 1);
        // Late alarms: the handler pends the line, and one entry leaves the place as it found it.
        for entries in [2, 3] {
            model.log.lock().unwrap().push((34, TaskWrite::Pend));
            model.run();
            assert_eq!(model.entries, entries, "the line entered");
            assert_eq!(POLLS.load(Ordering::Relaxed), 1, "and polled nothing");
        }
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
    });
}

#[test]
fn a_waker_kept_past_the_end_enters_nothing_and_the_next_start_forgets_it() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        KEEP_AT.store(0, Ordering::Relaxed);
        let mut runs = line.start(0, &hart);
        model.run();
        KEEP_AT.store(u8::MAX, Ordering::Relaxed);
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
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
        let mut runs = line.start(0, &hart);
        model.run();
        assert_eq!(
            model.entries - entries,
            1,
            "the start clears the stale pend, and its own is the one entry"
        );
        assert_eq!(POLLS.load(Ordering::Relaxed), 1);
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
    });
}

/// A level's task that waits for what a handler tells is told by its line, as its waker would, and not woken as it
/// registers: that would have it enter again and again, above the application.
#[test]
fn a_handler_s_notify_pends_the_line_of_a_level_s_task() {
    use oer_portable_memory_hand_over::QueueNotify as _;
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        KEEP_AT.store(0, Ordering::Relaxed);
        let mut runs = line.start(0, &hart);
        model.run();
        KEEP_AT.store(u8::MAX, Ordering::Relaxed);
        let kept = KEPT
            .lock()
            .unwrap()
            .take()
            .expect("the task kept its waker");
        let notify = crate::HandlerNotify::<crate::task::tests::TestBinding>::new();
        let before = model.log.lock().unwrap().len();
        notify.register(&mut Context::from_waker(&kept));
        assert!(
            stores(&model, before).is_empty(),
            "a registration pends nothing"
        );
        notify.notify();
        assert_eq!(stores(&model, before), [TaskWrite::Pend]);
        assert!(end_of(&mut runs).is_some());
    });
}

/// A wake from hart 1 stores the line's pending byte by hart 1's way, once, and the line is entered
/// as by a wake of its own hart.
#[test]
fn a_level_is_woken_from_hart_1() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        KEEP_AT.store(0, Ordering::Relaxed);
        let mut runs = line.start(0, &hart);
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
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
    });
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
fn a_pend_while_the_line_is_disabled_enters_nothing_then_or_at_the_start() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        let mut runs = line.start(0, &hart);
        model.run();
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
        model.run();
        let entries = model.entries;
        // The owner's pend while the line is disabled: no entry, the byte kept.
        model.log.lock().unwrap().push((34, TaskWrite::Pend));
        model.run();
        assert_eq!(model.entries, entries, "a disabled line is not entered");
        POLLS.store(0, Ordering::Relaxed);
        let mut runs = line.start(0, &hart);
        model.run();
        assert_eq!(
            model.entries - entries,
            1,
            "the start clears the kept pend, and its own is the one entry"
        );
        assert_eq!(
            POLLS.load(Ordering::Relaxed),
            1,
            "the future ends at its first poll"
        );
        let _output = end_of(&mut runs).expect("ended");
        drop(runs);
    });
}

/// A wait for the end that is let go took nothing, before the end and after it: the next one is told of
/// the end, which comes whole.
#[test]
fn a_wait_for_the_end_let_go_loses_nothing() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        let mut runs = line.start(0, &hart);
        for _ in 0..2 {
            assert_eq!(end_of(&mut runs), None);
        }
        // Let go before it was asked.
        drop(runs.ended());
        model.run();
        drop(runs.ended());
        let output = end_of(&mut runs).expect("ended");
        assert_eq!(output, 1);
        drop(runs);
    });
}

/// A pend of the owner behind the end enters the line and polls nothing.
#[test]
fn a_run_writes_its_line_s_words_in_their_order() {
    on_the_line(|line, mut model| {
        let hart = OnHart::host();
        POLLS.store(0, Ordering::Relaxed);
        let before = model.log.lock().unwrap().len();
        let mut runs = line.start(0, &hart);
        model.run();
        runs.pend();
        model.run();
        let output = end_of(&mut runs).expect("ended");
        drop(runs);
        assert_eq!(
            stores(&model, before),
            [&START[..], &[TaskWrite::Pend], &STOP].concat(),
            "the start's, the owner's pend, the guard's end"
        );
        assert_eq!(model.entries, 2, "the start's entry and the pend's");
        assert_eq!(
            POLLS.load(Ordering::Relaxed),
            1,
            "the pend's entry polled nothing"
        );
        assert_eq!(output, 1, "the output came with the end");
    });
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

// The drop of a waiting future runs below its task on its hart: neither leaves its context, and nobody has two.
assert_not_impl_any!(LevelLine<TestLevel, FakeTaskControl>: Send, Sync, Clone, Copy);
assert_not_impl_any!(Runs<'static>: Send, Sync, Clone, Copy);
