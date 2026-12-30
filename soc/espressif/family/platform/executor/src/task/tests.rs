extern crate std;

use super::*;
use crate::HandlerNotify;
use core::cell::Cell;
use core::task::Poll;
use oer_portable_memory_hand_over::QueueNotify as _;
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
    fn waking_hart() -> crate::task::WakingHart {
        crate::level::tests::waking_hart()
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

fn round<R: Roots>(roots: &mut R) -> bool {
    poll_round::<TestBinding, R>(EXECUTOR, marks(), roots)
}

/// The marks of the tests' executor.
fn marks() -> &'static Ready {
    ready(EXECUTOR)
}

/// What a probe task saw: its polls, and the task that the waker of the last of them named.
#[derive(Default)]
struct Seen {
    polls: Cell<u32>,
    /// Wake itself during each poll.
    wake_self: Cell<bool>,
    named: Cell<Option<TaskId>>,
}

/// A task's future: it records its polls in `Seen`.
struct Probe<'s> {
    seen: &'s Seen,
}

impl Future for Probe<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let seen = self.seen;
        seen.polls.set(seen.polls.get() + 1);
        seen.named.set(TaskId::of::<TestBinding>(cx.waker()));
        if seen.wake_self.get() {
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    }
}

/// `$roots`: three roots, one a probe of `$seen`.
macro_rules! three_probes {
    ($roots:ident, $seen:ident) => {
        let [mut first, mut second, mut third] = $seen.each_ref().map(|seen| Probe { seen });
        let mut $roots = (
            Root::new(Pin::new(&mut first)),
            (
                Root::new(Pin::new(&mut second)),
                Root::new(Pin::new(&mut third)),
            ),
        );
    };
}

#[test]
fn a_round_polls_each_ready_task_once_and_a_wake_during_it_waits_for_the_next() {
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen);
    let polls = || seen.each_ref().map(|seen| seen.polls.get());
    seen[0].wake_self.set(true);
    marks().mark(TaskIndex::constant::<0>());
    marks().mark(TaskIndex::constant::<2>());
    // Task 0 wakes itself during the round: it is ready again, not polled twice.
    assert!(round(&mut roots));
    assert_eq!(polls(), [1, 0, 1]);
    assert_eq!(pends(EXECUTOR), 1, "the self-wake pends the executor");

    assert!(round(&mut roots));
    assert_eq!(polls(), [2, 0, 1]);

    seen[0].wake_self.set(false);
    assert!(!round(&mut roots), "no task is ready after the round");
    assert_eq!(polls(), [3, 0, 1]);
    assert!(!round(&mut roots));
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
fn the_polled_task_s_waker_names_it_and_no_other_does() {
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen);
    marks().mark(TaskIndex::constant::<1>());
    round(&mut roots);
    assert_eq!(seen[1].named.get(), Some(task(1)));
    // A foreign waker names none.
    let waker = task(1).waker::<TestBinding>();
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
    let seen: [Seen; 3] = Default::default();
    three_probes!(roots, seen);
    let waker = task(2).waker::<TestBinding>();
    // A clone wakes as the waker does; dropping either does nothing.
    let clone = waker.clone();
    clone.wake();
    assert_eq!(pends(EXECUTOR), 1);
    assert!(marks().any(Length::constant::<3>()));
    assert!(!round(&mut roots));
    assert_eq!(seen[2].polls.get(), 1);
}

/// A handler tells the task that waits: its mark and a pend of its executor, once a new fact.
#[test]
fn a_handler_s_notify_marks_the_task_that_waits_and_pends_its_executor() {
    let notify = HandlerNotify::<TestBinding>::new();
    notify.notify();
    assert_eq!(pends(EXECUTOR), 0, "nobody waits");
    let waker = task(3).waker::<TestBinding>();
    notify.register(&mut Context::from_waker(&waker));
    assert_eq!(pends(EXECUTOR), 0, "a registration wakes nobody");
    notify.notify();
    assert_eq!(pends(EXECUTOR), 1);
    assert!(marks().take(TaskIndex::constant::<3>()));
}

/// A combinator's waker is of another vtable, and a handler calls none: its wait is woken at once, and nobody is kept.
#[test]
fn a_waker_of_another_kind_is_woken_at_once_and_not_kept() {
    struct Counted(core::sync::atomic::AtomicUsize);
    impl std::task::Wake for Counted {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let counted = std::sync::Arc::new(Counted(core::sync::atomic::AtomicUsize::new(0)));
    let notify = HandlerNotify::<TestBinding>::new();
    // One of ours before it is forgotten.
    notify.register(&mut Context::from_waker(&task(1).waker::<TestBinding>()));
    let foreign = Waker::from(std::sync::Arc::clone(&counted));
    for asked in 1..=2 {
        notify.register(&mut Context::from_waker(&foreign));
        assert_eq!(counted.0.load(Ordering::Relaxed), asked);
    }
    notify.notify();
    assert_eq!(counted.0.load(Ordering::Relaxed), 2, "a handler calls none");
    assert_eq!(pends(EXECUTOR), 0);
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
    assert!(!round(&mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 1));
    assert_eq!(first_named.get(), Some(task(0)));
    assert_eq!(second_named.get(), Some(task(1)));
    // The finished root stays finished; the other is polled when woken.
    ready.mark(TaskIndex::constant::<0>());
    ready.mark(TaskIndex::constant::<1>());
    assert!(!round(&mut roots));
    assert_eq!((first_polls.get(), second_polls.get()), (1, 2));
    // An unwoken root is not polled.
    assert!(!round(&mut roots));
    assert_eq!(second_polls.get(), 2);
}

/// A run ends with its last root, whichever that is; a mark left after it is not the next
/// run's.
#[test]
fn roots_have_ended_once_each_has_finished_and_cleared_marks_poll_nobody() {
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
        round(&mut roots);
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
    assert!(!round(&mut roots));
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
