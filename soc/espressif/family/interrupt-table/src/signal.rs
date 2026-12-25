//! Static typed signals to one task of an executor, from an interrupt handler or
//! another task, never through that executor's waker.
//!
//! An [`IrqSignal`] is a `static` of the image bound to its executor by a
//! [`SignalExecutor`], which the executor provides. Its raising side ([`IrqSignal::raise`]) ORs facts into one atomic word with
//! Release and, only when a fact is new, pends the executor and invokes no waker.
//! Everything else happens in the executor's own context: before it polls, the
//! executor walks its signals ([`service`]), swaps each word to
//! zero with Acquire into the facts its task has yet to take and wakes the
//! task there by its executor's task handle ([`SignalExecutor::Task`]), a
//! direct call with no `Waker` vtable; the task registers that handle and
//! takes the facts ([`IrqSignal::poll_take`]). The handle never leaves the
//! executor's context, so no lock is shared between the interrupt and the
//! task.
//!
//! A fact raised while the executor walks its signals lands in the swapped
//! word, is new again, and pends the executor once more: it is never lost.
//! Facts raised before the executor services them coalesce into one wake.
//!
//! [`FromHandler`] is a handler of the receiving executor's hart, which is above it as
//! every handler is; [`FromOwnTask`] admits a task of the receiving executor itself, which
//! cannot preempt the executor's round: it publishes facts and pends the
//! next round, which services them in the executor's own context.
//! A task on another hart raises none: it wakes the receiver's task as any other
//! does. Construction checks each raiser's hart and
//! executor at compile time, including runtime
//! constructors through inline const evaluation at monomorphization.
//!
//! A raise publishes its facts (fetch-or, Release), then the executor's
//! pend fences `w, o` before its software interrupt's raise; the
//! receiving handler lowers its line and fences `o, rw` before it swaps
//! the facts (`oer-soc-espressif-family-platform-executor`'s software line).

mod binding;
mod cell;
pub use binding::{FromHandler, FromOwnTask, Raisers};
pub use cell::{AccessRefused, SignalList};

use cell::SignalCore;

use core::{
    marker::PhantomData,
    task::{Context, Poll},
};

use oer_portable_machine_mmio::SourceNumber;
use oer_portable_memory_hand_over::LatchSet;
use oer_portable_values_bounded::{Member, Set};

use crate::{Entered, ExecutionContext};

/// The executor a signal belongs to.
///
/// Its execution context owns the signal/list memory. Scheduling operations
/// run only after checked entry to that context; they do not grant memory
/// authority themselves. A pend schedules work; wake marks a task ready.
pub trait SignalExecutor: Sized + 'static {
    /// One task of this executor, valid for ever: its storage is static,
    /// and waking a task that has finished is a no-op.
    type Task: Copy + Eq + Send + 'static;
    type Context: ExecutionContext;
    /// Software interrupt source of this executor.
    const SOURCE: SourceNumber;
    fn pend<M: Member>(signal: &'static IrqSignal<Self, M>);
    fn list() -> &'static SignalList<Self::Task, Self::Context>;
    /// The task whose poll runs now, named by `cx`'s waker.
    ///
    /// # Errors
    /// The waker names no task this executor polls now.
    fn current(
        cx: &Context<'_>,
        context: &ContextToken<Self::Context>,
    ) -> Result<Self::Task, ForeignTask>;
    /// Mark `task` ready to be polled by this executor.
    fn wake(task: Self::Task, context: &ContextToken<Self::Context>);
}

/// Proof that the caller passed its executor's context check. Only this
/// crate constructs it; an executor's `current` and `wake` take it.
pub struct ContextToken<X: ExecutionContext>(Entered<X>);

fn context<E: SignalExecutor>() -> Result<ContextToken<E::Context>, ForeignContext> {
    Entered::enter().map(ContextToken).ok_or(ForeignContext)
}

/// The context proof and the polling task's handle.
fn context_task<E: SignalExecutor>(
    cx: &Context<'_>,
) -> Result<(ContextToken<E::Context>, E::Task), ForeignContext> {
    let token = context::<E>()?;
    match E::current(cx, &token) {
        Ok(task) => Ok((token, task)),
        Err(ForeignTask) => Err(ForeignContext),
    }
}

/// The word of `facts`, as the signal's atomic keeps it.
#[expect(
    clippy::disallowed_methods,
    reason = "a signal keeps its facts' word, as a latch does"
)]
#[inline(always)]
fn word<M: Member>(facts: Set<M>) -> u32 {
    facts.word()
}

/// The facts of `word`, a union of the words of [`word`].
#[expect(
    clippy::disallowed_methods,
    reason = "a signal keeps its facts' word, as a latch does"
)]
#[inline(always)]
fn facts<M: Member>(word: u32) -> Set<M> {
    Set::of_word(word)
}

/// The facts `M` from an interrupt handler to one task, coalesced in one word and
/// bound to its executor at the type level.
#[repr(transparent)]
pub struct IrqSignal<E: SignalExecutor, M: Member> {
    core: SignalCore<E::Task, E::Context>,
    kinds: PhantomData<fn() -> (E, M)>,
}

/// The caller cannot access the signal's executor-owned state: it runs in
/// another context, has a foreign task waker, or the state is already borrowed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForeignContext;

/// The waker of a poll names no task the signal's executor polls now: the
/// future runs under another executor's waker or none (`Waker::noop`).
/// [`IrqSignal`]'s polls report it as [`ForeignContext`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForeignTask;

impl<E: SignalExecutor, M: Member> IrqSignal<E, M> {
    /// A signal of `E` with no fact. `Target` is its executor's table entry;
    /// `R` names every raising handler or task (`FromHandler`,
    /// `FromOwnTask`, or nested pairs).
    /// The software source and the hart are checked
    /// at compile time. No scheduling metadata is stored in the signal.
    pub const fn new<R: Raisers, Target: crate::Entry>() -> Self
    where
        Target::Part: crate::InterruptSource,
    {
        const {
            match binding::executor_hart::<E, Target>() {
                Ok(hart) => {
                    if let Err(why) = R::CONTEXTS.check(hart, E::SOURCE) {
                        panic!("{}", why)
                    }
                }
                Err(why) => panic!("{}", why),
            }
        };
        Self::empty()
    }

    const fn empty() -> Self {
        Self {
            core: SignalCore::new(),
            kinds: PhantomData,
        }
    }

    /// A synthetic host signal without a chip table. Test support only.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn for_host_test() -> Self {
        Self::empty()
    }

    /// Raise `facts`; `true` when one is new and the executor was pended.
    /// The composition must call this only from the raisers declared at
    /// construction; this method does not check the caller's context.
    /// Inlined into the interrupt handler's placement.
    #[inline(always)]
    pub fn raise(&'static self, facts: Set<M>) -> bool {
        match self.raise_deferred(facts).pend {
            Some(pend) => {
                pend.pend();
                true
            }
            None => false,
        }
    }

    /// Raise facts, deferring a new fact's pend until the register
    /// transaction ends.
    #[inline(always)]
    pub fn raise_deferred(&'static self, raised: Set<M>) -> Raised<E, M> {
        let previous = facts::<M>(self.core.raise(word(raised)));
        Raised {
            previous,
            pend: (!previous.includes(raised)).then_some(SignalPend { signal: self }),
        }
    }

    /// Whether facts wait, without consuming them.
    ///
    /// # Errors
    /// The executor context is unavailable, including a nested state borrow.
    pub fn has_pending(&'static self) -> Result<bool, ForeignContext> {
        self.core
            .has_pending(&context::<E>()?.0)
            .ok_or(ForeignContext)
    }

    /// Take all facts raised so far.
    ///
    /// # Errors
    /// The executor context is unavailable, including a nested state borrow;
    /// facts stay raised.
    pub fn take(&'static self) -> Result<Set<M>, ForeignContext> {
        self.core
            .take(&context::<E>()?.0)
            .map(facts)
            .ok_or(ForeignContext)
    }

    /// Retain facts in the existing atomic instrumentation mask.
    #[cfg(oer_debug_control)]
    pub fn debug_hold(&'static self, facts: Set<M>) {
        self.core.debug_hold(word(facts));
    }

    /// Let go the facts [`Self::debug_hold`] retains. It touches no
    /// task-owned state; the image arranges another owning poll.
    #[cfg(oer_debug_control)]
    pub fn debug_release(&'static self, facts: Set<M>) {
        self.core.debug_release(word(facts));
    }

    /// Register the polling task, then take facts; pending while none
    /// exist. The first poll links the signal into its executor's list.
    ///
    /// # Errors
    /// The caller runs outside the signal's executor, or `cx`'s waker names
    /// no task that executor polls now ([`ForeignTask`]), or executor-owned
    /// state is already borrowed; facts stay raised.
    pub fn poll_take(&'static self, cx: &mut Context<'_>) -> Poll<Result<Set<M>, ForeignContext>> {
        let (token, task) = match context_task::<E>(cx) {
            Ok(found) => found,
            Err(e) => return Poll::Ready(Err(e)),
        };
        self.core
            .poll_take(task, E::list(), &token.0)
            .map(|result| result.map(facts).map_err(|_| ForeignContext))
    }

    /// Register the polling task, then report pending facts without taking
    /// them. The first poll links the signal into its executor's list.
    ///
    /// # Errors
    /// As [`poll_take`](Self::poll_take).
    pub fn poll_pending(&'static self, cx: &mut Context<'_>) -> Poll<Result<(), ForeignContext>> {
        let (token, task) = match context_task::<E>(cx) {
            Ok(found) => found,
            Err(e) => return Poll::Ready(Err(e)),
        };
        self.core
            .poll_pending(task, E::list(), &token.0)
            .map(|result| result.map_err(|_| ForeignContext))
    }

    /// Register the polling task and leave raised facts to
    /// [`service`](Self::service), which wakes it for them. The first poll
    /// links the signal into its executor's list.
    ///
    /// # Errors
    /// As [`poll_take`](Self::poll_take).
    pub fn poll_register(&'static self, cx: &mut Context<'_>) -> Result<(), ForeignContext> {
        let (token, task) = context_task::<E>(cx)?;
        self.core
            .poll_register(task, E::list(), &token.0)
            .map_err(|_| ForeignContext)
    }

    /// Wait for facts.
    ///
    /// # Errors
    /// The executor context is unavailable, including a nested state borrow.
    pub async fn wait(&'static self) -> Result<Set<M>, ForeignContext> {
        core::future::poll_fn(|cx| self.poll_take(cx)).await
    }

    /// Move raised facts to the task and wake it in the executor context.
    /// Outside that context, or during a nested state borrow, facts stay pending.
    pub fn service(&'static self) {
        if let Ok(token) = context::<E>() {
            self.core.service(&token.0, |task| E::wake(task, &token));
        }
    }
}

/// One raise: the previous facts and the pend a new fact owes.
#[must_use = "pend the executor after ending the register transaction"]
pub struct Raised<E: SignalExecutor, M: Member> {
    pub previous: Set<M>,
    pub pend: Option<SignalPend<E, M>>,
}

/// The pend a newly raised fact owes its executor.
#[must_use = "pend the executor after ending the register transaction"]
pub struct SignalPend<E: SignalExecutor, M: Member> {
    signal: &'static IrqSignal<E, M>,
}

impl<E: SignalExecutor, M: Member> SignalPend<E, M> {
    /// Pend the signal's executor.
    #[inline(always)]
    pub fn pend(self) {
        E::pend(self.signal);
    }
}

/// Service every signal of `E` before polling its tasks. Outside `E`'s
/// context, or during a nested state borrow, unvisited facts stay pending.
/// Checked entry admits traversal; every cell access rechecks its context.
pub fn service<E: SignalExecutor>() {
    if let Ok(token) = context::<E>() {
        E::list().service(&token.0, |task| E::wake(task, &token));
    }
}

/// Host executors for tests of signal users. Constructors return a local
/// owner (!Send/!Sync) and a Send + Sync atomic raiser. Only the owner may
/// take, poll or service payload. Cross-thread raises wait for owner service.
#[cfg(any(test, feature = "test-support"))]
pub mod host {
    extern crate std;
    use super::{
        ContextToken, ForeignTask, IrqSignal, Member, Set, SignalExecutor, SignalList,
        SourceNumber, cell, word,
    };
    use core::{cell::Cell, task::Context};
    use std::{boxed::Box, task::Waker, vec::Vec};

    std::thread_local! {
        static HOST_LIST: &'static SignalList<HostTask, crate::HostContext> = Box::leak(Box::new(SignalList::new()));
        static DEFERRED_LIST: &'static SignalList<HostTask, crate::HostContext> = Box::leak(Box::new(SignalList::new()));
        static FOREIGN_LIST: &'static SignalList<HostTask, crate::Never> = Box::leak(Box::new(SignalList::new()));
        static TASKS: Cell<Vec<&'static Waker>> = const { Cell::new(Vec::new()) };
    }

    oer_portable_values_bounded::members! {
        /// The facts of a test's signal.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Fact {
            One,
            Two,
            Three,
        }
    }

    /// The atomic half of a signal, which may cross a thread: no signal, list, task or proof.
    #[derive(Clone, Copy)]
    pub struct Raiser(cell::Raiser<'static>);

    impl Raiser {
        pub(super) fn of<E: SignalExecutor>(signal: &'static IrqSignal<E, Fact>) -> Self {
            Self(signal.core.raiser())
        }

        /// Publish `facts` for the owner's service; whether any is new.
        pub fn raise(self, facts: Set<Fact>) -> bool {
            self.0.raise(word(facts))
        }
    }

    /// One test task: a waker leaked on its thread's first poll with it.
    #[derive(Clone, Copy, Debug)]
    pub struct HostTask(&'static Waker);

    impl PartialEq for HostTask {
        fn eq(&self, other: &Self) -> bool {
            core::ptr::eq(self.0, other.0)
        }
    }

    impl Eq for HostTask {}

    impl HostTask {
        /// The host task of `cx` on this thread. A test task is a distinct
        /// waker: its data and the contents of its vtable (a clone of
        /// `Waker::noop` may carry another copy of the same vtable, which
        /// `will_wake` tells apart).
        pub fn of(cx: &Context<'_>) -> Self {
            let waker = cx.waker();
            // Nothing between the take and the set touches `TASKS`, `waker.clone()` included.
            let mut tasks = TASKS.take();
            let known = tasks
                .iter()
                .find(|task| task.data() == waker.data() && task.vtable() == waker.vtable())
                .copied();
            let task = match known {
                Some(task) => task,
                None => {
                    let task: &'static Waker = Box::leak(Box::new(waker.clone()));
                    tasks.push(task);
                    task
                }
            };
            TASKS.set(tasks);
            Self(task)
        }

        /// Wake the test's waker, from any thread.
        pub fn wake(self) {
            self.0.wake_by_ref();
        }
    }

    /// A pend services the signal immediately on the owning test thread.
    pub enum Host {}
    /// Facts wait until the owning test thread takes or services them.
    pub enum Deferred {}
    /// The executor context never runs.
    pub enum Foreign {}

    impl SignalExecutor for Host {
        type Context = crate::HostContext;
        type Task = HostTask;
        const SOURCE: SourceNumber = SourceNumber::new(5);
        fn pend<M: Member>(signal: &'static IrqSignal<Self, M>) {
            signal.service();
        }
        fn list() -> &'static SignalList<HostTask, Self::Context> {
            HOST_LIST.with(|list| *list)
        }
        fn current(
            cx: &Context<'_>,
            _: &ContextToken<Self::Context>,
        ) -> Result<HostTask, ForeignTask> {
            Ok(HostTask::of(cx))
        }
        fn wake(task: HostTask, _: &ContextToken<Self::Context>) {
            task.wake();
        }
    }

    impl SignalExecutor for Deferred {
        type Context = crate::HostContext;
        type Task = HostTask;
        const SOURCE: SourceNumber = SourceNumber::new(5);
        fn pend<M: Member>(_: &'static IrqSignal<Self, M>) {}
        fn list() -> &'static SignalList<HostTask, Self::Context> {
            DEFERRED_LIST.with(|list| *list)
        }
        fn current(
            cx: &Context<'_>,
            _: &ContextToken<Self::Context>,
        ) -> Result<HostTask, ForeignTask> {
            Ok(HostTask::of(cx))
        }
        fn wake(task: HostTask, _: &ContextToken<Self::Context>) {
            task.wake();
        }
    }

    impl SignalExecutor for Foreign {
        type Context = crate::Never;
        type Task = HostTask;
        const SOURCE: SourceNumber = SourceNumber::new(6);
        fn pend<M: Member>(_: &'static IrqSignal<Self, M>) {}
        fn list() -> &'static SignalList<HostTask, Self::Context> {
            FOREIGN_LIST.with(|list| *list)
        }
        fn current(
            _: &Context<'_>,
            _: &ContextToken<Self::Context>,
        ) -> Result<HostTask, ForeignTask> {
            Err(ForeignTask)
        }
        fn wake(_: HostTask, _: &ContextToken<Self::Context>) {}
    }

    pub fn signal() -> (&'static IrqSignal<Host, Fact>, Raiser) {
        let owner = Box::leak(Box::new(IrqSignal::for_host_test()));
        (owner, Raiser::of(owner))
    }
    pub fn deferred_signal() -> (&'static IrqSignal<Deferred, Fact>, Raiser) {
        let owner = Box::leak(Box::new(IrqSignal::for_host_test()));
        (owner, Raiser::of(owner))
    }
    pub fn foreign_signal<M: Member>() -> &'static IrqSignal<Foreign, M> {
        Box::leak(Box::new(IrqSignal::for_host_test()))
    }
}

#[cfg(test)]
mod tests;
