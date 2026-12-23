extern crate std;

use super::*;
use core::cell::Cell;
use core::task::Poll;
use static_assertions::assert_not_impl_any;
use std::{boxed::Box, rc::Rc};

std::thread_local! {
    /// This test thread's executors: each test runs on its own thread, so
    /// tests share no ready mask.
    static READY: &'static [Ready; EXECUTORS as usize] =
        Box::leak(Box::new([const { Ready::new() }; EXECUTORS as usize]));
    static PENDS: Cell<[u32; EXECUTORS as usize]> = const { Cell::new([0; EXECUTORS as usize]) };
}

pub(crate) fn ready(executor: u8) -> Option<&'static Ready> {
    READY.with(|ready| ready.get(usize::from(executor)))
}

fn pend(executor: u8) {
    PENDS.with(|pends| {
        let mut counts = pends.get();
        counts[usize::from(executor)] += 1;
        pends.set(counts);
    });
}

/// The tests' binding: its one waker vtable and a pend each test thread
/// counts.
pub struct TestBinding;

/// The tests' one waker vtable.
static TEST_VTABLE: WakerVtable<TestBinding> = WakerVtable::new();

impl Wakes for TestBinding {
    type LevelPend = crate::level::tests::TestPend;
    fn vtable() -> &'static WakerVtable<Self> {
        &TEST_VTABLE
    }
    fn level_hart() -> Result<oer_portable_machine_riscv::OnHart<0>, usize> {
        crate::level::tests::level_hart()
    }
    fn refuse_crossed_level_wake(current: usize) {
        crate::level::tests::refuse_crossed(current);
    }
    // A host test runs one hart: every wake is on its executor's.
    fn admit_wake(_: SoftwareInterrupt) {}
    fn pend_task(executor: SoftwareInterrupt) {
        pend(executor as u8);
    }
}

fn pends(executor: u8) -> u32 {
    PENDS.with(|pends| pends.get()[usize::from(executor)])
}

/// The executor the tests' sets run on.
const EXECUTOR: u8 = 2;

fn round<T: Tasks>(current: &Current) -> bool {
    round_with::<T, ()>(current, &mut ())
}

fn round_with<T: Tasks, R: Roots>(current: &Current, roots: &mut R) -> bool {
    poll_round::<T, R>(ready(T::EXECUTOR).expect("a test executor"), current, roots)
}

/// What a probe task saw: its polls, the argument it started with, and
/// whether its future was dropped.
#[derive(Default)]
struct Seen {
    polls: Cell<u32>,
    argument: Cell<Option<u32>>,
    dropped: Cell<bool>,
    /// Finish at this poll.
    finish_at: Cell<Option<u32>>,
    /// Wake itself during each poll.
    wake_self: Cell<bool>,
    /// The task the executor named as the current one during the last poll.
    current: Cell<Option<TaskId>>,
}

/// A task's future: it records its polls in `Seen`.
struct Probe {
    seen: Rc<Seen>,
    argument: u32,
    current: &'static Current,
}

impl Future for Probe {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let seen = &self.seen;
        seen.polls.set(seen.polls.get() + 1);
        seen.argument.set(Some(self.argument));
        seen.current
            .set(self.current.matching::<TestBinding>(EXECUTOR, cx.waker()));
        if seen.wake_self.get() {
            cx.waker().wake_by_ref();
        }
        if seen.finish_at.get() == Some(seen.polls.get()) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.seen.dropped.set(true);
    }
}

/// A task started with a boxed closure `B` that makes its future `F`.
struct Boxed<F, B>(core::marker::PhantomData<fn() -> (F, B)>);

impl<F: Future<Output = ()> + 'static, B: FnOnce() -> F + 'static> TaskHost for Boxed<F, B> {
    type Start = B;
    type Future<'a> = F;
    fn make<'a>(start: Given<'a, B>) -> F {
        start.take()()
    }
}

/// A set of three probe tasks, its slots leaked for the test that declares
/// it: `$set::slot(index)`. Each start is a boxed closure, `Send` when the
/// set names `Send`.
macro_rules! probe_set {
    ($set:ident, $mode:ty) => {
        probe_set!($set, $mode, Probe);
    };
    ($set:ident, $mode:ty, $future:ty $(, $send:ident)?) => {
        struct $set;
        std::thread_local! {
            static SLOTS: [&'static Task<Boxed<$future, Box<dyn FnOnce() -> $future $(+ $send)?>>, $set>; 3] = [
                Box::leak(Box::new(Task::new::<0>())),
                Box::leak(Box::new(Task::new::<1>())),
                Box::leak(Box::new(Task::new::<2>())),
            ];
        }
        impl $set {
            fn slot(index: u8) -> &'static Task<Boxed<$future, Box<dyn FnOnce() -> $future $(+ $send)?>>, $set> {
                SLOTS.with(|slots| slots[usize::from(index)])
            }
        }
        impl Tasks for $set {
            type Binding = TestBinding;
            type Mode = $mode;
            const EXECUTOR: u8 = EXECUTOR;
            const COUNT: u8 = 3;
            fn poll(index: u8, token: &PollToken<Self>, cx: &mut Context<'_>) {
                Self::slot(index).poll(token, cx);
            }
        }
    };
}

fn probe(seen: &Rc<Seen>, argument: u32, current: &'static Current) -> Probe {
    Probe {
        seen: seen.clone(),
        argument,
        current,
    }
}

/// A probe task's start: its future is made at its first poll.
fn start_probe(
    seen: &Rc<Seen>,
    argument: u32,
    current: &'static Current,
) -> Box<dyn FnOnce() -> Probe> {
    let seen = seen.clone();
    Box::new(move || probe(&seen, argument, current))
}

fn current() -> &'static Current {
    Box::leak(Box::new(Current::new()))
}

#[test]
fn a_round_polls_each_ready_task_once_and_a_wake_during_it_waits_for_the_next() {
    probe_set!(Set, Thread);
    let current = current();
    let spawner = Spawner::<Set>::new();
    let seen: [Rc<Seen>; 3] = Default::default();
    seen[0].wake_self.set(true);
    spawner
        .start(Set::slot(0), start_probe(&seen[0], 10, current))
        .expect("first start");
    spawner
        .start(Set::slot(2), start_probe(&seen[2], 12, current))
        .expect("first start");
    assert_eq!(pends(EXECUTOR), 2, "each start pends the executor");

    // Task 0 wakes itself during the round: it is ready again, not polled twice.
    assert!(round::<Set>(current));
    assert_eq!(seen.each_ref().map(|seen| seen.polls.get()), [1, 0, 1]);
    assert_eq!(pends(EXECUTOR), 3, "the self-wake pends the executor");

    assert!(round::<Set>(current));
    assert_eq!(seen.each_ref().map(|seen| seen.polls.get()), [2, 0, 1]);

    seen[0].wake_self.set(false);
    assert!(!round::<Set>(current), "no task is ready after the round");
    assert_eq!(seen.each_ref().map(|seen| seen.polls.get()), [3, 0, 1]);
    assert!(!round::<Set>(current));
    assert_eq!(seen.each_ref().map(|seen| seen.polls.get()), [3, 0, 1]);
}

#[test]
fn the_polled_task_is_current_and_its_waker_names_it() {
    probe_set!(Set, Thread);
    let current = current();
    let seen: [Rc<Seen>; 3] = Default::default();
    Spawner::<Set>::new()
        .start(Set::slot(1), start_probe(&seen[1], 0, current))
        .expect("first start");
    round::<Set>(current);
    assert_eq!(
        seen[1].current.get(),
        Some(TaskId {
            executor: SoftwareInterrupt::constant::<EXECUTOR>(),
            index: 1
        })
    );
    // Between polls no task is current, and a foreign waker names none.
    let waker = TaskId {
        executor: SoftwareInterrupt::constant::<EXECUTOR>(),
        index: 1,
    }
    .waker::<TestBinding>();
    assert_eq!(current.matching::<TestBinding>(EXECUTOR, &waker), None);
    assert_eq!(TaskId::of::<TestBinding>(Waker::noop()), None);
    let named = TaskId::of::<TestBinding>(&waker).expect("the executor's waker");
    assert_eq!(
        (named.executor(), named.index()),
        (SoftwareInterrupt::constant::<EXECUTOR>(), 1)
    );
    assert_eq!(
        TaskId::of::<TestBinding>(&waker.clone()),
        Some(TaskId {
            executor: SoftwareInterrupt::constant::<EXECUTOR>(),
            index: 1
        })
    );
}

#[test]
fn a_waker_marks_its_task_ready_and_pends_its_executor() {
    probe_set!(Set, Thread);
    let current = current();
    let seen: [Rc<Seen>; 3] = Default::default();
    Spawner::<Set>::new()
        .start(Set::slot(2), start_probe(&seen[2], 0, current))
        .expect("first start");
    round::<Set>(current);
    let waker = TaskId {
        executor: SoftwareInterrupt::constant::<EXECUTOR>(),
        index: 2,
    }
    .waker::<TestBinding>();
    let before = pends(EXECUTOR);
    // A clone wakes as the waker does; dropping either does nothing.
    let clone = waker.clone();
    clone.wake();
    assert_eq!(pends(EXECUTOR), before + 1);
    assert!(ready(EXECUTOR).expect("a test executor").any());
    assert!(!round::<Set>(current));
    assert_eq!(seen[2].polls.get(), 2);
}

#[test]
fn a_second_start_is_refused_and_keeps_the_first_arguments() {
    probe_set!(Set, Thread);
    let current = current();
    let spawner = Spawner::<Set>::new();
    let first = Rc::new(Seen::default());
    let second = Rc::new(Seen::default());
    first.finish_at.set(Some(2));
    spawner
        .start(Set::slot(0), start_probe(&first, 1, current))
        .expect("first start");
    let made = Rc::new(Cell::new(false));
    let refused = {
        let (made, second) = (made.clone(), second.clone());
        Box::new(move || {
            made.set(true);
            probe(&second, 2, current)
        })
    };
    assert_eq!(spawner.start(Set::slot(0), refused), Err(AlreadyStarted));
    assert!(!made.get(), "a refused start makes no future");
    round::<Set>(current);
    assert_eq!(first.argument.get(), Some(1));

    // A finished task is dropped in place and stays started.
    ready(EXECUTOR).expect("a test executor").mark(0);
    round::<Set>(current);
    assert_eq!(first.polls.get(), 2);
    assert!(first.dropped.get());
    assert_eq!(
        spawner.start(Set::slot(0), start_probe(&second, 3, current)),
        Err(AlreadyStarted)
    );
    ready(EXECUTOR).expect("a test executor").mark(0);
    round::<Set>(current);
    assert_eq!(
        first.polls.get(),
        2,
        "a finished task is never polled again"
    );
    assert_eq!(second.polls.get(), 0);
}

/// A `Send` task's future for an interrupt-mode executor: it records its
/// argument and its polls in atomics the test leaks.
struct Recorder {
    argument: u32,
    seen: &'static (AtomicU32, AtomicU32),
}

impl Future for Recorder {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        self.seen.0.store(self.argument, Ordering::Relaxed);
        self.seen.1.fetch_add(1, Ordering::Relaxed);
        Poll::Pending
    }
}

#[test]
fn a_start_preempted_by_its_executor_is_polled_only_once_published() {
    // The radio executor (P2) preempts a start from the application (P1)
    // between its claim and its publication.
    probe_set!(Set, Interrupt, Recorder, Send);
    fn send<S: Send>(_: &S) {}
    let spawner = Spawner::<Set>::new();
    send(&spawner);
    let current = current();
    let seen: &'static (AtomicU32, AtomicU32) =
        Box::leak(Box::new((AtomicU32::new(0), AtomicU32::new(0))));
    let claim = Set::slot(1).claim().expect("the empty slot");

    // P2 runs: even a ready mark finds no task to poll, and a second start
    // is refused.
    ready(EXECUTOR).expect("a test executor").mark(1);
    assert!(!round::<Set>(current));
    assert_eq!(
        spawner.start(
            Set::slot(1),
            Box::new(move || Recorder { argument: 8, seen })
        ),
        Err(AlreadyStarted)
    );

    // P1 resumes: it publishes the future with its arguments, then marks it.
    claim.publish(Box::new(move || Recorder { argument: 7, seen }));
    assert_eq!(seen.1.load(Ordering::Relaxed), 0);
    wake::<TestBinding>(TaskId {
        executor: SoftwareInterrupt::constant::<EXECUTOR>(),
        index: 1,
    });
    assert!(!round::<Set>(current));
    assert_eq!(seen.1.load(Ordering::Relaxed), 1);
    assert_eq!(seen.0.load(Ordering::Relaxed), 7);
}

#[test]
fn a_task_is_not_polled_again_from_inside_its_own_poll() {
    probe_set!(Set, Thread);
    let current = current();
    let seen = Rc::new(Seen::default());
    Spawner::<Set>::new()
        .start(Set::slot(0), start_probe(&seen, 0, current))
        .expect("first start");
    // The slot is taken for the poll, before its future is made and after:
    // a nested poll of it does nothing.
    let slot = Set::slot(0);
    let poll = || slot.poll(&PollToken::new(), &mut Context::from_waker(Waker::noop()));
    for (state, polls) in [(STARTED, 0), (LIVE, 1)] {
        assert!(
            slot.state
                .compare_exchange(state, POLLING, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        );
        poll();
        assert_eq!(seen.polls.get(), polls);
        slot.state.store(state, Ordering::Release);
        poll();
        assert_eq!(seen.polls.get(), polls + 1);
    }
}

#[test]
fn a_task_makes_its_future_at_its_first_poll() {
    probe_set!(Set, Thread);
    let current = current();
    let seen = Rc::new(Seen::default());
    let made = Rc::new(Cell::new(false));
    let start = {
        let (seen, made) = (seen.clone(), made.clone());
        Box::new(move || {
            made.set(true);
            probe(&seen, 4, current)
        })
    };
    Spawner::<Set>::new()
        .start(Set::slot(1), start)
        .expect("first start");
    assert!(!made.get(), "the start makes no future");
    assert!(!round::<Set>(current));
    assert!(made.get());
    assert_eq!((seen.polls.get(), seen.argument.get()), (1, Some(4)));
}

/// What [`Local`] saw when its executor polled it: whether it was made in
/// the polling thread, and the thread-local value it cloned.
static LOCAL_SEEN: std::sync::Mutex<Option<(bool, u32)>> = std::sync::Mutex::new(None);

std::thread_local! {
    /// A value of the thread that holds it: the starter's is 1, the
    /// executor's 2.
    static LOCAL: Rc<Cell<u32>> = Rc::new(Cell::new(0));
}

/// The reproduction of the review: a future that clones a thread-local
/// `Rc` when it is made, so it must be made, and stay, in the context that
/// polls it.
struct Local {
    local: Rc<Cell<u32>>,
    made_in: std::thread::ThreadId,
}

impl Future for Local {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        *LOCAL_SEEN.lock().expect("one poller") = Some((
            self.made_in == std::thread::current().id(),
            self.local.get(),
        ));
        Poll::Ready(())
    }
}

struct LocalSet;
type LocalHost = Boxed<Local, fn() -> Local>;
static LOCAL_TASK: Task<LocalHost, LocalSet> = Task::new::<0>();
impl Tasks for LocalSet {
    type Binding = TestBinding;
    type Mode = Interrupt;
    const EXECUTOR: u8 = EXECUTOR;
    const COUNT: u8 = 1;
    fn poll(_: u8, token: &PollToken<Self>, cx: &mut Context<'_>) {
        LOCAL_TASK.poll(token, cx);
    }
}

#[test]
fn an_interrupt_mode_start_makes_its_future_in_its_executors_context() {
    // The start captures nothing, so it is `Send`; the future it makes is
    // not. It is made by the executor, on its own thread, never moved.
    fn make() -> Local {
        Local {
            local: LOCAL.with(Rc::clone),
            made_in: std::thread::current().id(),
        }
    }
    LOCAL.with(|local| local.set(1));
    Spawner::<LocalSet>::new()
        .start(&LOCAL_TASK, make as fn() -> Local)
        .expect("first start");
    std::thread::spawn(|| {
        LOCAL.with(|local| local.set(2));
        <LocalSet as Tasks>::poll(
            0,
            &PollToken::new(),
            &mut Context::from_waker(Waker::noop()),
        );
    })
    .join()
    .expect("the executor's thread polls the task");
    assert_eq!(*LOCAL_SEEN.lock().expect("one poller"), Some((true, 2)));
    assert_eq!(LOCAL_TASK.state.load(Ordering::Acquire), DONE);
}

mod declared {
    use crate::Given;
    use core::sync::atomic::{AtomicU32, Ordering};

    pub(super) async fn first(start: Given<'_, (&'static AtomicU32, u32)>) {
        let (seen, value) = start.take();
        seen.store(value, Ordering::Relaxed);
        core::future::pending::<()>().await;
    }

    pub(super) async fn second(start: Given<'_, &'static AtomicU32>) {
        let seen = start.take();
        seen.fetch_add(1, Ordering::Relaxed);
    }

    crate::tasks! {
        /// A set with a task its build leaves out.
        pub(super) Declared: InterruptExecutor<super::TestBinding, 2> {
            #[cfg(any())]
            absent: u32 = no_such_body;
            /// The first declared task.
            first: (&'static AtomicU32, u32) = first;
            second: &'static AtomicU32 = second;
        }
    }

    pub(super) fn indices() -> (u8, u8) {
        (first::TASK_INDEX, second::TASK_INDEX)
    }
}

#[test]
fn declared_tasks_start_once_with_their_arguments_and_poll_by_index() {
    use declared::Declared;
    assert_eq!(<Declared as Tasks>::COUNT, 3);
    assert_eq!(<Declared as Tasks>::EXECUTOR, 2);
    // A left-out task keeps its index: the others follow declaration order.
    assert_eq!(declared::indices(), (1, 2));
    let seen: &'static (AtomicU32, AtomicU32) =
        Box::leak(Box::new((AtomicU32::new(0), AtomicU32::new(0))));
    let spawner = Spawner::<Declared>::new();
    Declared::first(&spawner, (&seen.0, 7)).expect("first start");
    assert_eq!(Declared::first(&spawner, (&seen.0, 8)), Err(AlreadyStarted));
    let current = current();
    assert!(!round::<Declared>(current));
    assert_eq!(seen.0.load(Ordering::Relaxed), 7);
    Declared::second(&spawner, &seen.1).expect("first start");
    assert!(!round::<Declared>(current));
    assert_eq!(seen.1.load(Ordering::Relaxed), 1);
    // The finished task is not polled again; the pending one stays put.
    ready(EXECUTOR).expect("a test executor").mark(2);
    assert!(!round::<Declared>(current));
    assert_eq!(seen.1.load(Ordering::Relaxed), 1);
    assert_eq!(Declared::second(&spawner, &seen.1), Err(AlreadyStarted));
}

/// A library's set and the image's set extending it, on one executor.
mod extended {
    use super::*;

    pub(super) async fn library(start: Given<'_, &'static AtomicU32>) {
        let seen = start.take();
        seen.fetch_add(1, Ordering::Relaxed);
        core::future::pending::<()>().await;
    }

    pub(super) async fn application(start: Given<'_, &'static AtomicU32>) {
        let seen = start.take();
        seen.fetch_add(10, Ordering::Relaxed);
    }

    crate::tasks! {
        /// The library's tasks.
        pub(super) Library: InterruptExecutor<super::TestBinding, 2> {
            service: &'static AtomicU32 = library;
            other: &'static AtomicU32 = library;
        }
    }

    crate::tasks! {
        /// The image's tasks, after the library's.
        pub(super) Application: InterruptExecutor<super::TestBinding, 2> extends Library {
            main: &'static AtomicU32 = application;
        }
    }

    pub(super) fn main_index() -> u8 {
        main::TASK_INDEX
    }
}

#[test]
fn an_extending_set_numbers_its_tasks_after_its_base_and_polls_both() {
    use extended::{Application, Library};
    assert_eq!(<Library as Tasks>::COUNT, 2);
    assert_eq!(<Application as Tasks>::COUNT, 3);
    assert_eq!(extended::main_index(), 2);
    let seen: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
    let spawner = Spawner::<Application>::new();
    // The base's tasks start through the extending set's spawner.
    Library::service(&spawner.base(), seen).expect("library start");
    Application::main(&spawner, seen).expect("application start");
    let current = current();
    // The executor runs the extending set: one round polls both sets' tasks.
    assert!(!round::<Application>(current));
    assert_eq!(seen.load(Ordering::Relaxed), 11);
    // Each slot still starts once, through either spawner.
    assert_eq!(Library::service(&spawner.base(), seen), Err(AlreadyStarted));
    // A base task's wake marks its own index on the shared executor.
    ready(EXECUTOR).expect("a test executor").mark(0);
    assert!(!round::<Application>(current));
    assert_eq!(seen.load(Ordering::Relaxed), 11);
    // The base's second task, not started yet, starts through the base.
    Library::other(&spawner.base(), seen).expect("the second library task");
    assert!(!round::<Application>(current));
    assert_eq!(seen.load(Ordering::Relaxed), 12);
}

/// A thread-mode executor's signal side on the test thread, made of the same
/// parts as the chip's `Executor<B, SWI>`: the core's running context
/// ([`crate::context::Running`]) at the level the test thread runs at, the
/// task the round polls now naming the polling task, and a wake marking it
/// ready for the next round.
mod thread_signals {
    use super::*;
    use crate::context::Running;
    use oer_soc_espressif_family_interrupt_table::signal::SignalList;
    use oer_soc_espressif_family_interrupt_table::signal::{
        ContextToken, ForeignTask, IrqSignal, SignalExecutor,
    };

    pub(super) struct TestThread;

    /// The level of the executor's run loop: thread mode.
    const THREAD: u8 = 0;

    std::thread_local! {
        static RUNNING: &'static Running = Box::leak(Box::new(Running::new()));
        /// The interrupt level the test thread runs at now.
        static LEVEL: Cell<u8> = const { Cell::new(THREAD) };
        static LIST: &'static SignalList<TaskId, TestThread> = Box::leak(Box::new(SignalList::new()));
        pub(super) static CURRENT: &'static Current = Box::leak(Box::new(Current::new()));
    }

    /// Run `handler` as a hardware interrupt at `level` that preempts the
    /// code running now, on the same core.
    pub(super) fn interrupt<R>(level: u8, handler: impl FnOnce() -> R) -> R {
        let preempted = LEVEL.with(|now| now.replace(level));
        let result = handler();
        LEVEL.with(|now| now.set(preempted));
        result
    }

    #[expect(unsafe_code, reason = "a test executor's signal context contract")]
    // SAFETY: the test thread is the executor's one context; `running` is
    // true only inside `run_round`, at the level it entered at, which
    // services the list before polling; a preempting `interrupt` runs at
    // another level.
    unsafe impl oer_soc_espressif_family_interrupt_table::ExecutionContext for TestThread {
        type Sharing = *mut ();
        fn running() -> bool {
            RUNNING.with(|running| running.at(LEVEL.with(Cell::get))) == EXECUTOR
        }
    }
    impl SignalExecutor for TestThread {
        type Context = Self;
        type Task = TaskId;
        const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
            oer_soc_espressif_family_interrupt_table::SourceNumber::new(5);
        const INTERRUPT_MODE: bool = true;
        fn pend(_: &'static IrqSignal<Self>) {
            pend(EXECUTOR);
        }
        fn list() -> &'static SignalList<TaskId, TestThread> {
            LIST.with(|list| *list)
        }
        fn current(
            cx: &Context<'_>,
            _: &ContextToken<Self::Context>,
        ) -> Result<TaskId, ForeignTask> {
            CURRENT.with(|current| signal_current::<TestBinding>(current, EXECUTOR, cx))
        }
        fn wake(task: TaskId, _: &ContextToken<Self::Context>) {
            signal_wake(task);
        }
    }

    std::thread_local! {
        pub(super) static SIGNAL: &'static IrqSignal<TestThread> = Box::leak(Box::new(IrqSignal::for_host_test()));
        /// Preempted's signal: each test owns its thread-local signal.
        pub(super) static PREEMPTED_SIGNAL: &'static IrqSignal<TestThread> = Box::leak(Box::new(IrqSignal::for_host_test()));
    }

    /// One run of the executor's loop: its signals, then a poll round.
    pub(super) fn run_round<T: Tasks>() -> bool {
        let running = RUNNING.with(|running| *running);
        let mut more = false;
        running.enter(EXECUTOR, LEVEL.with(Cell::get), || {
            oer_soc_espressif_family_interrupt_table::signal::service::<TestThread>();
            more = CURRENT.with(|current| round::<T>(current));
        });
        more
    }

    /// A task that takes the signal's facts into `taken`.
    pub(super) struct Waits(pub(super) &'static AtomicU32);
    impl Future for Waits {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if let Poll::Ready(Ok(facts)) = SIGNAL.with(|signal| signal.poll_take(cx)) {
                self.0.fetch_or(facts, Ordering::Relaxed);
            }
            Poll::Pending
        }
    }

    /// What [`Preempted`]'s last poll got from the signal: its own take,
    /// and the context-only calls of the hardware interrupt that preempted
    /// it.
    #[derive(Default)]
    pub(super) struct Seized {
        pub(super) own: Option<Poll<Result<u32, ForeignContext>>>,
        pub(super) take: Option<Result<u32, ForeignContext>>,
        pub(super) poll_take: Option<Poll<Result<u32, ForeignContext>>>,
    }

    /// A task whose poll a hardware interrupt at `level` preempts, which
    /// tries the signal's calls only its executor's context may make, with
    /// the task's own waker as well.
    pub(super) struct Preempted {
        pub(super) level: u8,
        pub(super) seized: &'static core::cell::RefCell<Seized>,
    }
    impl Future for Preempted {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let own = PREEMPTED_SIGNAL.with(|signal| signal.poll_take(cx));
            let (take, poll_take) = interrupt(self.level, || {
                (
                    PREEMPTED_SIGNAL.with(|signal| signal.take()),
                    PREEMPTED_SIGNAL.with(|signal| signal.poll_take(cx)),
                )
            });
            *self.seized.borrow_mut() = Seized {
                own: Some(own),
                take: Some(take),
                poll_take: Some(poll_take),
            };
            Poll::Pending
        }
    }
    use oer_soc_espressif_family_interrupt_table::signal::ForeignContext;
}

#[test]
fn a_signal_raised_for_a_thread_executor_task_wakes_it() {
    use thread_signals::{SIGNAL, Waits, run_round};
    probe_set!(Set, Thread, Waits);
    let taken: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
    Spawner::<Set>::new()
        .start(Set::slot(0), Box::new(move || Waits(taken)))
        .expect("first start");
    // The first poll registers the task with the signal.
    assert!(!run_round::<Set>());
    assert_eq!(taken.load(Ordering::Relaxed), 0);
    // An interrupt raises a fact: the executor is pended, not the task run.
    let before = pends(EXECUTOR);
    assert!(SIGNAL.with(|signal| signal.raise(0b10)));
    assert_eq!(pends(EXECUTOR), before + 1);
    assert_eq!(taken.load(Ordering::Relaxed), 0);
    // The executor's next run services the signal, which wakes the task.
    assert!(!run_round::<Set>());
    assert_eq!(taken.load(Ordering::Relaxed), 0b10);
    // Without a new fact the task stays asleep.
    assert!(!run_round::<Set>());
    assert!(!ready(EXECUTOR).expect("a test executor").any());
}

#[test]
fn a_hardware_interrupt_that_preempts_a_thread_executor_task_is_refused_its_signals() {
    use oer_soc_espressif_family_interrupt_table::signal::ForeignContext;
    use thread_signals::{PREEMPTED_SIGNAL, Preempted, Seized, run_round};
    probe_set!(Set, Thread, Preempted);
    let seized: &'static core::cell::RefCell<Seized> = Box::leak(Box::default());
    Spawner::<Set>::new()
        .start(
            Set::slot(0),
            Box::new(move || Preempted { level: 3, seized }),
        )
        .expect("first start");
    // The task registers with the signal; the interrupt that preempts its
    // poll runs while the executor's context stays entered beneath it, and
    // gets no context: the task's half of the signal is never aliased.
    assert!(!run_round::<Set>());
    {
        let seized = seized.borrow();
        assert_eq!(seized.own, Some(Poll::Pending));
        assert_eq!(seized.take, Some(Err(ForeignContext)));
        assert_eq!(seized.poll_take, Some(Poll::Ready(Err(ForeignContext))));
    }
    // A fact raised now reaches the task in its own context, untouched by
    // the interrupt that preempts it again.
    assert!(PREEMPTED_SIGNAL.with(|signal| signal.raise(0b1)));
    assert!(!run_round::<Set>());
    let seized = seized.borrow();
    assert_eq!(seized.own, Some(Poll::Ready(Ok(0b1))));
    assert_eq!(seized.take, Some(Err(ForeignContext)));
}

/// A root that counts its polls, records the task its waker names and
/// finishes at its `finish_at`-th poll.
struct Counted<'a> {
    polls: &'a Cell<u32>,
    named: &'a Cell<Option<TaskId>>,
    finish_at: u32,
}

impl Future for Counted<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.polls.set(self.polls.get() + 1);
        self.named.set(TaskId::of::<TestBinding>(cx.waker()));
        if self.polls.get() >= self.finish_at {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[test]
fn roots_are_tasks_after_the_set_and_a_finished_root_is_not_polled_again() {
    probe_set!(Set, Thread);
    let current = current();
    let (first_polls, second_polls) = (Cell::new(0), Cell::new(0));
    let (first_named, second_named) = (Cell::new(None), Cell::new(None));
    let mut first = core::pin::pin!(Counted {
        polls: &first_polls,
        named: &first_named,
        finish_at: 1,
    });
    let mut second = core::pin::pin!(Counted {
        polls: &second_polls,
        named: &second_named,
        finish_at: u32::MAX,
    });
    let mut roots = (Root::new(first.as_mut()), Root::new(second.as_mut()));
    let ready = ready(EXECUTOR).expect("a test executor");
    // The set's three tasks hold indices 0 to 2: the roots are 3 and 4.
    assert_eq!(
        root_end::<Set, (Root<'_, Counted<'_>>, Root<'_, Counted<'_>>)>(),
        5
    );
    ready.mark(3);
    ready.mark(4);
    assert!(!round_with::<Set, _>(current, &mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 1));
    let task = |index| TaskId {
        executor: SoftwareInterrupt::from_index(EXECUTOR).expect("an executor"),
        index,
    };
    assert_eq!(first_named.get(), Some(task(3)));
    assert_eq!(second_named.get(), Some(task(4)));
    // The finished root stays finished; the other is polled when woken.
    ready.mark(3);
    ready.mark(4);
    assert!(!round_with::<Set, _>(current, &mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 2));
    // An unwoken root is not polled.
    assert!(!round_with::<Set, _>(current, &mut roots));
    assert_eq!(second_polls.get(), 2);
}

#[test]
fn a_root_polls_beside_the_sets_started_tasks_in_index_order() {
    probe_set!(Set, Thread);
    let current = current();
    let seen: [Rc<Seen>; 3] = Default::default();
    Spawner::<Set>::new()
        .start(Set::slot(1), start_probe(&seen[1], 0, current))
        .expect("first start");
    let polls = Cell::new(0);
    let named = Cell::new(None);
    let mut root = core::pin::pin!(Counted {
        polls: &polls,
        named: &named,
        finish_at: u32::MAX,
    });
    let mut roots = Root::new(root.as_mut());
    ready(EXECUTOR).expect("a test executor").mark(3);
    round_with::<Set, _>(current, &mut roots);
    assert_eq!(seen[1].polls.get(), 1);
    assert_eq!(polls.get(), 1);
    // The root's waker is its own task: it does not wake the set's task.
    assert_eq!(named.get().map(|task| task.index), Some(3));
}

#[test]
fn a_task_s_word_is_odd_and_an_even_word_is_no_task_s() {
    for executor in 0..4 {
        for index in [0, 1, u8::MAX] {
            let task = TaskId {
                executor: SoftwareInterrupt::from_index(executor).expect("one of four"),
                index,
            };
            let word = task.data();
            assert_eq!(word as usize & 1, 1, "a task's word has its tag");
            assert_eq!(TaskId::from_data(word), Some(task), "and names its task");
            assert_eq!(
                TaskId::from_data((word as usize & !1) as *const ()),
                None,
                "a word without the tag is a level waker's"
            );
        }
    }
}

// A spawner of this mode starts a task whose start is not `Send`: it stays
// with its executor.
assert_not_impl_any!(Thread: Send, Sync);

// The start of an interrupt's task is written by one context and read by
// another.
assert_not_impl_any!(Interrupt: Admits<*mut ()>);

// A task's future is polled under this right alone: a second one, or one that
// left its executor, would poll it twice at once.
assert_not_impl_any!(PollToken<()>: Clone, Copy, Default, Send, Sync);
