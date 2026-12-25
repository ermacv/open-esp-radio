extern crate std;

use super::*;
use core::cell::Cell;
use core::task::Poll;
use std::boxed::Box;

std::thread_local! {
    /// This test thread's executors: each test runs on its own thread, so
    /// tests share no ready mask.
    static READY: &'static [Ready; EXECUTORS] =
        Box::leak(Box::new([const { Ready::new() }; EXECUTORS]));
    static PENDS: Cell<[u32; EXECUTORS]> = const { Cell::new([0; EXECUTORS]) };
}

pub(crate) fn ready(executor: SoftwareInterrupt) -> &'static Ready {
    READY.with(|ready| &ready[executor.index()])
}

fn pend(executor: SoftwareInterrupt) {
    PENDS.with(|pends| {
        let mut counts = pends.get();
        counts[executor.index()] += 1;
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
    fn level_hart() -> Result<oer_portable_machine_riscv::OnHart<0>, OtherHart> {
        crate::level::tests::level_hart()
    }
    fn refuse_crossed_level_wake(current: OtherHart) {
        crate::level::tests::refuse_crossed(current);
    }
    fn pend_task(executor: SoftwareInterrupt) {
        pend(executor);
    }
}

fn pends(executor: SoftwareInterrupt) -> u32 {
    PENDS.with(|pends| pends.get()[executor.index()])
}

/// The executor the tests' roots run on.
const EXECUTOR: SoftwareInterrupt = SoftwareInterrupt::One;

fn round<R: Roots>(current: &Current, roots: &mut R) -> bool {
    poll_round::<TestBinding, R>(EXECUTOR, marks(), current, roots)
}

/// The marks of the tests' executor.
fn marks() -> &'static Ready {
    ready(EXECUTOR)
}

/// What a probe task saw: its polls, and the task the executor named as the current one
/// during the last of them.
#[derive(Default)]
struct Seen {
    polls: Cell<u32>,
    /// Wake itself during each poll.
    wake_self: Cell<bool>,
    current: Cell<Option<TaskId>>,
}

/// A task's future: it records its polls in `Seen`.
struct Probe<'s> {
    seen: &'s Seen,
    current: &'static Current,
}

impl Future for Probe<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let seen = self.seen;
        seen.polls.set(seen.polls.get() + 1);
        seen.current
            .set(self.current.matching::<TestBinding>(EXECUTOR, cx.waker()));
        if seen.wake_self.get() {
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    }
}

/// `$roots`: three roots, one a probe of `$seen`.
macro_rules! three_probes {
    ($roots:ident, $seen:ident, $current:ident) => {
        let [mut first, mut second, mut third] = $seen.each_ref().map(|seen| Probe {
            seen,
            current: $current,
        });
        let mut $roots = (
            Root::new(Pin::new(&mut first)),
            (
                Root::new(Pin::new(&mut second)),
                Root::new(Pin::new(&mut third)),
            ),
        );
    };
}

fn current() -> &'static Current {
    Box::leak(Box::new(Current::new()))
}

#[test]
fn a_round_polls_each_ready_task_once_and_a_wake_during_it_waits_for_the_next() {
    let current = current();
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen, current);
    let polls = || seen.each_ref().map(|seen| seen.polls.get());
    seen[0].wake_self.set(true);
    marks().mark(TaskIndex::constant::<0>());
    marks().mark(TaskIndex::constant::<2>());
    // Task 0 wakes itself during the round: it is ready again, not polled twice.
    assert!(round(current, &mut roots));
    assert_eq!(polls(), [1, 0, 1]);
    assert_eq!(pends(EXECUTOR), 1, "the self-wake pends the executor");

    assert!(round(current, &mut roots));
    assert_eq!(polls(), [2, 0, 1]);

    seen[0].wake_self.set(false);
    assert!(
        !round(current, &mut roots),
        "no task is ready after the round"
    );
    assert_eq!(polls(), [3, 0, 1]);
    assert!(!round(current, &mut roots));
    assert_eq!(polls(), [3, 0, 1]);
}

/// Task `index` of `executor`.
pub(crate) fn task_of(executor: SoftwareInterrupt, index: usize) -> TaskId {
    TaskId {
        executor,
        index: TaskIndex::new(index).expect("a task"),
    }
}

/// Task `index` of the tests' executor.
fn task(index: usize) -> TaskId {
    task_of(EXECUTOR, index)
}

#[test]
fn the_polled_task_is_current_and_its_waker_names_it() {
    let current = current();
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen, current);
    marks().mark(TaskIndex::constant::<1>());
    round(current, &mut roots);
    assert_eq!(seen[1].current.get(), Some(task(1)));
    // Between polls no task is current, and a foreign waker names none.
    let waker = task(1).waker::<TestBinding>();
    assert_eq!(current.matching::<TestBinding>(EXECUTOR, &waker), None);
    assert_eq!(TaskId::of::<TestBinding>(Waker::noop()), None);
    let named = TaskId::of::<TestBinding>(&waker).expect("the executor's waker");
    assert_eq!(
        (named.executor(), named.index()),
        (EXECUTOR, TaskIndex::constant::<1>())
    );
    assert_eq!(TaskId::of::<TestBinding>(&waker.clone()), Some(task(1)));
}

#[test]
fn a_waker_marks_its_task_ready_and_pends_its_executor() {
    let current = current();
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen, current);
    let waker = task(2).waker::<TestBinding>();
    // A clone wakes as the waker does; dropping either does nothing.
    let clone = waker.clone();
    clone.wake();
    assert_eq!(pends(EXECUTOR), 1);
    assert!(marks().any(Length::constant::<3>()));
    assert!(!round(current, &mut roots));
    assert_eq!(seen[2].polls.get(), 1);
}

/// A thread-mode executor's signal side on the test thread, made of the same
/// parts as the chip's `Executor<B, SWI>`: the core's running context
/// ([`crate::context::Running`]) at the level the test thread runs at, the
/// task the round polls now naming the polling task, and a wake marking it
/// ready for the next round.
mod thread_signals {
    use super::*;
    use crate::context::Running;
    use oer_portable_machine_riscv::clic::HartLevel;
    use oer_portable_values_bounded::Set;
    use oer_soc_espressif_family_interrupt_table::signal::SignalList;
    use oer_soc_espressif_family_interrupt_table::signal::host::Fact;
    use oer_soc_espressif_family_interrupt_table::signal::{
        ContextToken, ForeignTask, IrqSignal, SignalExecutor,
    };

    pub(super) struct TestThread;

    /// The level of the executor's run loop: thread mode.
    const THREAD: HartLevel = HartLevel::THREAD;

    std::thread_local! {
        static RUNNING: &'static Running = Box::leak(Box::new(Running::new()));
        /// The interrupt level the test thread runs at now.
        static LEVEL: Cell<HartLevel> = const { Cell::new(THREAD) };
        static LIST: &'static SignalList<TaskId, TestThread> = Box::leak(Box::new(SignalList::new()));
        pub(super) static CURRENT: &'static Current = Box::leak(Box::new(Current::new()));
    }

    /// Run `handler` as a hardware interrupt at `level` that preempts the
    /// code running now, on the same core.
    pub(super) fn interrupt<R>(level: HartLevel, handler: impl FnOnce() -> R) -> R {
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
            RUNNING.with(|running| running.at(LEVEL.with(Cell::get))) == Some(EXECUTOR)
        }
    }
    impl SignalExecutor for TestThread {
        type Context = Self;
        type Task = TaskId;
        const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
            oer_soc_espressif_family_interrupt_table::SourceNumber::new(5);
        fn pend<M: oer_portable_values_bounded::Member>(_: &'static IrqSignal<Self, M>) {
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
        pub(super) static SIGNAL: &'static IrqSignal<TestThread, Fact> = Box::leak(Box::new(IrqSignal::for_host_test()));
        /// Preempted's signal: each test owns its thread-local signal.
        pub(super) static PREEMPTED_SIGNAL: &'static IrqSignal<TestThread, Fact> = Box::leak(Box::new(IrqSignal::for_host_test()));
    }

    /// One run of the executor's loop: its signals, then a poll round.
    pub(super) fn run_round(roots: &mut impl Roots) -> bool {
        let running = RUNNING.with(|running| *running);
        let mut more = false;
        running.enter(EXECUTOR, LEVEL.with(Cell::get), || {
            oer_soc_espressif_family_interrupt_table::signal::service::<TestThread>();
            more = CURRENT.with(|current| round(current, roots));
        });
        more
    }

    /// A task that takes the signal's facts into `taken`.
    pub(super) struct Waits<'t>(pub(super) &'t Cell<Set<Fact>>);
    impl Future for Waits<'_> {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if let Poll::Ready(Ok(facts)) = SIGNAL.with(|signal| signal.poll_take(cx)) {
                self.0.set(self.0.get() | facts);
            }
            Poll::Pending
        }
    }

    /// What [`Preempted`]'s last poll got from the signal: its own take,
    /// and the context-only calls of the hardware interrupt that preempted
    /// it.
    #[derive(Default)]
    pub(super) struct Seized {
        pub(super) own: Option<Poll<Result<Set<Fact>, ForeignContext>>>,
        pub(super) take: Option<Result<Set<Fact>, ForeignContext>>,
        pub(super) poll_take: Option<Poll<Result<Set<Fact>, ForeignContext>>>,
    }

    /// A task whose poll a hardware interrupt at `level` preempts, which
    /// tries the signal's calls only its executor's context may make, with
    /// the task's own waker as well.
    pub(super) struct Preempted<'s> {
        pub(super) level: HartLevel,
        pub(super) seized: &'s core::cell::RefCell<Seized>,
    }
    impl Future for Preempted<'_> {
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
    use oer_portable_values_bounded::Set;
    use oer_soc_espressif_family_interrupt_table::signal::host::Fact;
    use thread_signals::{SIGNAL, Waits, run_round};
    let taken = Cell::new(Set::EMPTY);
    let mut waits = Waits(&taken);
    let mut roots = Root::new(Pin::new(&mut waits));
    marks().mark(TaskIndex::constant::<0>());
    // The first poll registers the task with the signal.
    assert!(!run_round(&mut roots));
    assert_eq!(taken.get(), Set::EMPTY);
    // An interrupt raises a fact: the executor is pended, not the task run.
    let before = pends(EXECUTOR);
    assert!(SIGNAL.with(|signal| signal.raise(Fact::Two.set())));
    assert_eq!(pends(EXECUTOR), before + 1);
    assert_eq!(taken.get(), Set::EMPTY);
    // The executor's next run services the signal, which wakes the task.
    assert!(!run_round(&mut roots));
    assert_eq!(taken.get(), Fact::Two.set());
    // Without a new fact the task stays asleep.
    assert!(!run_round(&mut roots));
    assert!(!marks().any(Length::constant::<1>()));
}

#[test]
fn a_hardware_interrupt_that_preempts_a_thread_executor_task_is_refused_its_signals() {
    use oer_soc_espressif_family_interrupt_table::signal::ForeignContext;
    use oer_soc_espressif_family_interrupt_table::signal::host::Fact;
    use thread_signals::{PREEMPTED_SIGNAL, Preempted, Seized, run_round};
    let seized = core::cell::RefCell::<Seized>::default();
    let mut preempted = Preempted {
        level: oer_portable_machine_riscv::clic::Control::level::<3, 3>().hart_level(),
        seized: &seized,
    };
    let mut roots = Root::new(Pin::new(&mut preempted));
    marks().mark(TaskIndex::constant::<0>());
    // The task registers with the signal; the interrupt that preempts its
    // poll runs while the executor's context stays entered beneath it, and
    // gets no context: the task's half of the signal is never aliased.
    assert!(!run_round(&mut roots));
    {
        let seized = seized.borrow();
        assert_eq!(seized.own, Some(Poll::Pending));
        assert_eq!(seized.take, Some(Err(ForeignContext)));
        assert_eq!(seized.poll_take, Some(Poll::Ready(Err(ForeignContext))));
    }
    // A fact raised now reaches the task in its own context, untouched by
    // the interrupt that preempts it again.
    assert!(PREEMPTED_SIGNAL.with(|signal| signal.raise(Fact::One.set())));
    assert!(!run_round(&mut roots));
    let seized = seized.borrow();
    assert_eq!(seized.own, Some(Poll::Ready(Ok(Fact::One.set()))));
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
fn a_root_is_the_task_of_its_index_and_is_not_polled_again_once_it_finished() {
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
    let ready = marks();
    assert_eq!(
        count::<(Root<'_, Counted<'_>>, Root<'_, Counted<'_>>)>().get(),
        2
    );
    ready.mark(TaskIndex::constant::<0>());
    ready.mark(TaskIndex::constant::<1>());
    assert!(!round(current, &mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 1));
    assert_eq!(first_named.get(), Some(task(0)));
    assert_eq!(second_named.get(), Some(task(1)));
    // The finished root stays finished; the other is polled when woken.
    ready.mark(TaskIndex::constant::<0>());
    ready.mark(TaskIndex::constant::<1>());
    assert!(!round(current, &mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 2));
    // An unwoken root is not polled.
    assert!(!round(current, &mut roots));
    assert_eq!(second_polls.get(), 2);
}

/// A run ends with its last root, whichever that is; a mark left after it is not the next
/// run's.
#[test]
fn roots_have_ended_once_each_has_finished_and_cleared_marks_poll_nobody() {
    let current = current();
    let (first_polls, second_polls) = (Cell::new(0), Cell::new(0));
    let (first_named, second_named) = (Cell::new(None), Cell::new(None));
    let mut first = core::pin::pin!(Counted {
        polls: &first_polls,
        named: &first_named,
        finish_at: 2,
    });
    let mut second = core::pin::pin!(Counted {
        polls: &second_polls,
        named: &second_named,
        finish_at: 1,
    });
    let mut roots = (Root::new(first.as_mut()), Root::new(second.as_mut()));
    let ready = marks();
    let mut turn = |ready: &Ready| {
        ready.mark(TaskIndex::constant::<0>());
        ready.mark(TaskIndex::constant::<1>());
        round(current, &mut roots);
        roots.standing()
    };
    assert_eq!(turn(ready), Standing::Running);
    assert_eq!(turn(ready), Standing::Ended);
    assert_eq!((first_polls.get(), second_polls.get()), (2, 1));
    ready.mark(TaskIndex::constant::<0>());
    ready.clear();
    assert!(!ready.any(Length::constant::<MAX_TASKS>()));
}

/// A waker of an earlier run's second task wakes into a run of one root: nobody takes its mark,
/// and the executor does not stay awake for it.
#[test]
fn a_mark_past_the_last_root_keeps_nobody_awake() {
    let current = current();
    let (polls, named) = (Cell::new(0), Cell::new(None));
    let mut one = core::pin::pin!(Counted {
        polls: &polls,
        named: &named,
        finish_at: u32::MAX,
    });
    let mut roots = Root::new(one.as_mut());
    let ready = marks();
    ready.mark(TaskIndex::constant::<0>());
    ready.mark(TaskIndex::constant::<1>());
    assert!(!round(current, &mut roots));
    assert_eq!(polls.get(), 1);
    // Its own task's mark is asked for as before.
    ready.mark(TaskIndex::constant::<0>());
    assert!(ready.any(Length::constant::<1>()));
    ready.clear();
}

#[test]
fn a_task_s_word_is_odd_and_an_even_word_is_no_task_s() {
    for executor in [SoftwareInterrupt::Zero, SoftwareInterrupt::One] {
        for index in TaskIndex::every() {
            let task = TaskId { executor, index };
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

/// A word that names a place past the last task's is none of ours: it would name a neighbour.
#[test]
fn a_word_past_the_last_task_names_none() {
    let word = task(MAX_TASKS - 1).data() as usize;
    assert_eq!(TaskId::from_data((word + (1 << 1)) as *const ()), None);
}
