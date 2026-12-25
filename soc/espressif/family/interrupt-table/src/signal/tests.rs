extern crate std;

use core::{
    cell::Cell,
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::{boxed::Box, sync::Arc, task::Wake};

use super::host::{Fact, Raiser};
use super::*;
use core::sync::atomic::{AtomicU32, Ordering};

const NONE: Set<Fact> = Set::EMPTY;
const ONE: Set<Fact> = Fact::One.set();
const TWO: Set<Fact> = Fact::Two.set();
const THREE: Set<Fact> = Fact::Three.set();

#[cfg(oer_debug_control)]
#[test]
fn held_facts_survive_service_and_unrelated_wakes_until_release() {
    let signal = host::deferred_signal().0;
    let (counting, waker) = counting(None);
    let mut cx = Context::from_waker(&waker);
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    signal.debug_hold(TWO);
    signal.raise(TWO);
    signal.service();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 0);
    assert_eq!(signal.has_pending(), Ok(false));
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    signal.raise(ONE);
    signal.service();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(signal.poll_take(&mut cx), Poll::Ready(Ok(ONE)));
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    signal.debug_release(TWO);
    signal.service();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 2);
    assert_eq!(signal.poll_take(&mut cx), Poll::Ready(Ok(TWO)));
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
}

#[cfg(oer_debug_control)]
#[test]
fn a_control_from_another_context_never_consumes_task_facts() {
    let signal = host::foreign_signal::<Fact>();
    signal.debug_hold(ONE);
    signal.raise(ONE);
    signal.debug_release(ONE);
    assert_eq!(signal.take(), Err(ForeignContext));
    assert!(
        !signal.raise(ONE),
        "the refused context retained the pending fact"
    );
}

std::thread_local! {
    static LIST_READS: Cell<u32> = const { Cell::new(0) };
    static PENDS: Cell<u32> = const { Cell::new(0) };
    static RUNNING: Cell<bool> = const { Cell::new(true) };
}

enum TestExecutor {}
std::thread_local! {
    static LIST: &'static SignalList<host::HostTask, TestExecutor> = Box::leak(Box::new(SignalList::new()));
}
#[expect(unsafe_code, reason = "the test executor's contract")]
// SAFETY: the test thread alone touches its leaked signals and list;
// the pend counts, and the test plays its executor's handler.
unsafe impl crate::ExecutionContext for TestExecutor {
    type Sharing = *mut ();
    fn running() -> bool {
        RUNNING.with(Cell::get)
    }
}
impl SignalExecutor for TestExecutor {
    type Context = Self;
    type Task = host::HostTask;
    const SOURCE: SourceNumber = SourceNumber::new(5);
    fn pend<M: Member>(_: &'static IrqSignal<Self, M>) {
        PENDS.with(|pends| pends.set(pends.get() + 1));
    }
    fn list() -> &'static SignalList<host::HostTask, Self::Context> {
        LIST_READS.with(|reads| reads.set(reads.get() + 1));
        LIST.with(|list| *list)
    }
    fn current(
        cx: &Context<'_>,
        _: &ContextToken<Self::Context>,
    ) -> Result<host::HostTask, ForeignTask> {
        Ok(host::HostTask::of(cx))
    }
    fn wake(task: host::HostTask, _: &ContextToken<Self::Context>) {
        task.wake();
    }
}
fn pends() -> u32 {
    PENDS.with(Cell::get)
}
fn signal() -> &'static IrqSignal<TestExecutor, Fact> {
    Box::leak(Box::new(IrqSignal::for_host_test()))
}

/// A waker that counts its wakes and runs `on_wake` in them.
struct Counting {
    wakes: AtomicU32,
    on_wake: Option<Raiser>,
}

impl Wake for Counting {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::Relaxed);
        // A fact raised while the executor walks its signals.
        if let Some(signal) = self.on_wake {
            signal.raise(THREE);
        }
    }
}

fn counting(on_wake: Option<&'static IrqSignal<TestExecutor, Fact>>) -> (Arc<Counting>, Waker) {
    let counting = Arc::new(Counting {
        wakes: AtomicU32::new(0),
        on_wake: on_wake.map(Raiser::of),
    });
    (counting.clone(), Waker::from(counting))
}

#[test]
fn raised_facts_coalesce_into_one_pend_and_one_wake() {
    let signal = signal();
    let (counting, waker) = counting(None);
    let mut cx = Context::from_waker(&waker);
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    let before = pends();
    // Two raises before the executor runs: one new-fact edge.
    assert!(signal.raise(ONE));
    assert!(signal.raise(TWO));
    assert!(!signal.raise(ONE));
    assert_eq!(pends() - before, 2);
    assert_eq!(signal.has_pending(), Ok(true));
    service::<TestExecutor>();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(signal.poll_take(&mut cx), Poll::Ready(Ok(ONE | TWO)));
    assert_eq!(signal.has_pending(), Ok(false));
    // Without facts the executor wakes nobody.
    service::<TestExecutor>();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
}

#[test]
fn a_fact_raised_while_the_executor_walks_its_signals_is_not_lost() {
    let signal = signal();
    let (counting, waker) = counting(Some(signal));
    let mut cx = Context::from_waker(&waker);
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    signal.raise(ONE);
    let before = pends();
    // The test waker publishes another atomic fact without accessing payload.
    // It lands in the swapped word and the owning task takes it below.
    service::<TestExecutor>();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(pends() - before, 0);
    assert_eq!(signal.poll_take(&mut cx), Poll::Ready(Ok(ONE | THREE)));
}

#[test]
fn the_executor_wakes_every_signal_its_tasks_polled() {
    let first = signal();
    let second = signal();
    let (one, waker_one) = counting(None);
    let (two, waker_two) = counting(None);
    assert!(
        first
            .poll_take(&mut Context::from_waker(&waker_one))
            .is_pending()
    );
    assert!(
        second
            .poll_take(&mut Context::from_waker(&waker_two))
            .is_pending()
    );
    first.raise(ONE);
    second.raise(ONE);
    service::<TestExecutor>();
    assert_eq!(
        (
            one.wakes.load(Ordering::Relaxed),
            two.wakes.load(Ordering::Relaxed)
        ),
        (1, 1)
    );
}

#[test]
fn outside_its_executor_a_signal_only_raises() {
    let signal = signal();
    let (counting, waker) = counting(None);
    RUNNING.with(|running| running.set(false));
    assert_eq!(
        signal.poll_take(&mut Context::from_waker(&waker)),
        Poll::Ready(Err(ForeignContext))
    );
    assert!(signal.raise(ONE));
    assert_eq!(signal.take(), Err(ForeignContext));
    service::<TestExecutor>();
    RUNNING.with(|running| running.set(true));
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 0);
    // The fact waited for the executor's context.
    assert_eq!(signal.take(), Ok(ONE));
}

#[test]
fn the_host_executor_wakes_at_the_raise() {
    let signal = host::signal().0;
    let (counting, waker) = counting(None);
    let mut wait = pin!(signal.wait());
    let mut cx = Context::from_waker(&waker);
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    signal.raise(ONE);
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(ONE)));
}

#[test]
fn a_pending_poll_leaves_the_facts_for_the_take() {
    let signal = signal();
    let (counting, waker) = counting(None);
    let mut cx = Context::from_waker(&waker);
    assert_eq!(signal.poll_pending(&mut cx), Poll::Pending);
    signal.raise(TWO);
    service::<TestExecutor>();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    // Ready until the task takes the fact, however often it polls.
    assert_eq!(signal.poll_pending(&mut cx), Poll::Ready(Ok(())));
    assert_eq!(signal.poll_pending(&mut cx), Poll::Ready(Ok(())));
    assert_eq!(signal.take(), Ok(TWO));
    assert_eq!(signal.poll_pending(&mut cx), Poll::Pending);
    RUNNING.with(|running| running.set(false));
    assert_eq!(
        signal.poll_pending(&mut cx),
        Poll::Ready(Err(ForeignContext))
    );
    RUNNING.with(|running| running.set(true));
}

#[test]
fn service_outside_the_context_neither_reads_the_list_nor_consumes_facts() {
    let signal = signal();
    let (counting, waker) = counting(None);
    assert!(
        signal
            .poll_take(&mut Context::from_waker(&waker))
            .is_pending()
    );
    signal.raise(ONE | THREE);
    let before = LIST_READS.with(Cell::get);
    RUNNING.with(|running| running.set(false));
    service::<TestExecutor>();
    assert_eq!(LIST_READS.with(Cell::get), before);
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 0);
    RUNNING.with(|running| running.set(true));
    service::<TestExecutor>();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(signal.take(), Ok(ONE | THREE));
}

#[test]
fn two_signals_share_the_executor_list_and_one_service_traversal() {
    let first = signal();
    let second = signal();
    let (one, first_waker) = counting(None);
    let (two, second_waker) = counting(None);
    assert!(
        first
            .poll_take(&mut Context::from_waker(&first_waker))
            .is_pending()
    );
    assert!(
        second
            .poll_take(&mut Context::from_waker(&second_waker))
            .is_pending()
    );
    first.raise(ONE);
    second.raise(TWO);
    let before = LIST_READS.with(Cell::get);
    service::<TestExecutor>();
    assert_eq!(LIST_READS.with(Cell::get) - before, 1);
    assert_eq!(
        (
            one.wakes.load(Ordering::Relaxed),
            two.wakes.load(Ordering::Relaxed)
        ),
        (1, 1)
    );
    assert_eq!((first.take(), second.take()), (Ok(ONE), Ok(TWO)));
}

#[test]
fn each_new_fact_pends_once_and_duplicates_do_not_pend() {
    let signal = signal();
    let before = pends();
    assert!(!signal.raise(NONE));
    assert!(signal.raise(ONE));
    assert!(!signal.raise(ONE));
    assert!(signal.raise(ONE | TWO));
    assert!(!signal.raise(ONE | TWO));
    assert_eq!(pends() - before, 2);
    assert_eq!(signal.take(), Ok(ONE | TWO));
    let raised = signal.raise_deferred(ONE);
    assert_eq!(pends() - before, 2);
    assert!(signal.raise_deferred(ONE).pend.is_none());
    raised.pend.expect("one new fact").pend();
    assert_eq!(pends() - before, 3);
}

#[test]
fn a_waker_of_no_task_is_refused_without_registering() {
    enum Refusing {}
    std::thread_local! {
        static REFUSING_LIST: &'static SignalList<host::HostTask, Refusing> = Box::leak(Box::new(SignalList::new()));
        static WAKES: Cell<u32> = const { Cell::new(0) };
    }
    #[expect(
        unsafe_code,
        reason = "fixture owns its signal list on this test thread"
    )]
    // SAFETY: only this test thread accesses its fixture list and signals;
    // `current` refuses every waker, so no task is ever registered.
    unsafe impl crate::ExecutionContext for Refusing {
        type Sharing = *mut ();
        fn running() -> bool {
            true
        }
    }
    impl SignalExecutor for Refusing {
        type Context = Self;
        type Task = host::HostTask;
        const SOURCE: SourceNumber = SourceNumber::new(5);
        fn pend<M: Member>(_: &'static IrqSignal<Self, M>) {}
        fn list() -> &'static SignalList<host::HostTask, Self::Context> {
            REFUSING_LIST.with(|list| *list)
        }
        fn current(
            _: &Context<'_>,
            _: &ContextToken<Self::Context>,
        ) -> Result<host::HostTask, ForeignTask> {
            Err(ForeignTask)
        }
        fn wake(_: host::HostTask, _: &ContextToken<Self::Context>) {
            WAKES.with(|wakes| wakes.set(wakes.get() + 1));
        }
    }
    let signal = Box::leak(Box::new(IrqSignal::<Refusing, Fact>::for_host_test()));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(signal.poll_take(&mut cx), Poll::Ready(Err(ForeignContext)));
    assert_eq!(
        signal.poll_pending(&mut cx),
        Poll::Ready(Err(ForeignContext))
    );
    signal.raise(ONE);
    // Never linked: the executor's walk neither finds nor wakes it, and the
    // fact stays for a take.
    service::<Refusing>();
    assert_eq!(WAKES.with(Cell::get), 0);
    assert_eq!(signal.take(), Ok(ONE));
}

#[test]
fn a_new_task_replaces_the_registered_one() {
    let signal = signal();
    let (first, first_waker) = counting(None);
    let (second, second_waker) = counting(None);
    assert!(
        signal
            .poll_take(&mut Context::from_waker(&first_waker))
            .is_pending()
    );
    assert!(
        signal
            .poll_take(&mut Context::from_waker(&second_waker))
            .is_pending()
    );
    signal.raise(ONE);
    service::<TestExecutor>();
    assert_eq!(
        (
            first.wakes.load(Ordering::Relaxed),
            second.wakes.load(Ordering::Relaxed)
        ),
        (0, 1)
    );
}

#[test]
fn cross_thread_raiser_publishes_without_accessing_or_waking_payload() {
    let (signal, raiser) = host::signal();
    fn transferable<T: Send + Sync>(_: T) {}
    transferable(raiser);
    let (counting, waker) = counting(None);
    let mut cx = Context::from_waker(&waker);
    assert_eq!(signal.poll_take(&mut cx), Poll::Pending);
    std::thread::spawn(move || {
        assert!(raiser.raise(ONE));
        assert!(!raiser.raise(ONE));
        assert!(raiser.raise(TWO));
    })
    .join()
    .expect("raising thread");
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 0);
    assert_eq!(signal.has_pending(), Ok(true));
    signal.service();
    assert_eq!(counting.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(signal.take(), Ok(ONE | TWO));
    assert_eq!(signal.take(), Ok(NONE));
}

#[test]
fn deferred_owners_keep_independent_payloads_while_raisers_cross_threads() {
    let (first, first_raiser) = host::deferred_signal();
    let (second, second_raiser) = host::deferred_signal();
    std::thread::spawn(move || {
        first_raiser.raise(ONE);
        second_raiser.raise(TWO);
    })
    .join()
    .expect("raising thread");
    assert_eq!(first.take(), Ok(ONE));
    assert_eq!(second.take(), Ok(TWO));
    assert_eq!(first.take(), Ok(NONE));
    assert_eq!(second.take(), Ok(NONE));
}
