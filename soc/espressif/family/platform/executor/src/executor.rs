use crate::SoftwareInterrupt;
use core::{marker::PhantomData, task::Context};
use oer_soc_espressif_family_contracts_platform::{ExecutorPlatform, HartLine};
use oer_soc_espressif_family_interrupt_table::signal::SignalList;

use oer_soc_espressif_family_interrupt_table::ExecutionContext;
use oer_soc_espressif_family_interrupt_table::{
    Entry, InterruptSource, Leaves, Line, LineByte, SourceNumber,
    signal::{ContextToken, ForeignTask, IrqSignal, SignalExecutor},
};
use oer_soc_espressif_family_platform_runtime::Hart;
use portable_atomic::{AtomicU8, Ordering};

use crate::binding::Binding;
use crate::chip::{
    PortOf, SOFTWARE_INTERRUPT_COUNT, current_hart, interrupt_level, raise_interrupt,
    serve_interrupt, software_interrupt_source,
};
use crate::context::Running;
use crate::own::{Next, Serve, WaitsBy};
use crate::task::{Current, Ready, TaskId, TaskIndex};

use oer_soc_espressif_family_contracts_platform::HARTS;

/// Each thread-mode executor's wake flag: work other than a ready task (an
/// expired timer, a published deadline) for its next loop.
#[repr(transparent)]
struct WorkPending([AtomicU8; SOFTWARE_INTERRUPT_COUNT]);

#[expect(unsafe_code, reason = "zero wake flags are zero bytes")]
// SAFETY: `portable_atomic::AtomicU8` has the in-memory representation of
// `u8` (its documented guarantee). Zero means a clear wake flag.
unsafe impl bytemuck::Zeroable for WorkPending {}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// Placement: critical SRAM, where the executor's interrupt context reads it.
    static WORK_PENDING: WorkPending = zeroed in critical_bss "executor";
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Each executor's ready tasks, one bit each.
    static READY: [Ready; SOFTWARE_INTERRUPT_COUNT] =
        [const { Ready::new() }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor";
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Which executor's context runs on each core now: the software interrupt of
    /// the executor that is polling and the interrupt level it polls at. Each
    /// executor sets it for its run and restores the context it preempted; a
    /// hardware interrupt that preempts it runs at a higher level, which is no
    /// executor's context ([`crate::context`]).
    static RUNNING: [Running; HARTS] = [const { Running::new() }; HARTS], in critical_data "executor";
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The task each executor polls now; only that executor's context reads
    /// it, to name a polling task for its signals. Executors of different
    /// harts write neighbouring entries.
    static CURRENT: [Current; SOFTWARE_INTERRUPT_COUNT] =
        [const { Current::new() }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor";
}

/// The executor whose context the caller runs in: none outside
/// every executor and in a hardware interrupt that preempts one.
pub(crate) fn running<B: Binding>() -> Option<SoftwareInterrupt> {
    crate::chip::current_hart::<B>()
        .at(&RUNNING)
        .at(interrupt_level())
}

/// [`running`] for the execution contexts, which name no binding: an
/// architectural ID that names no hart runs no executor's context.
///
/// This is where a round asks whose context it is in; [`as_running`] asks nothing, for no other hart comes to
/// it. The runtime's entry (`_runtime_start`) stops every hart but the boot hart before it touches data or a stack, a
/// secondary's root compares `mhartid` with its own number and records another's, and an executor runs with
/// the runtime's `Hart<SWI>`, which is made behind those two alone and never leaves its hart.
fn running_context() -> Option<SoftwareInterrupt> {
    crate::chip::checked_hart()?
        .at(&RUNNING)
        .at(interrupt_level())
}

/// Mark executor `swi`'s task ready, in its context before it polls.
pub(crate) fn mark(swi: SoftwareInterrupt, index: TaskIndex) {
    swi.at(&READY).mark(index);
}

/// Executor `executor`'s ready mask.
pub(crate) fn ready(executor: SoftwareInterrupt) -> &'static Ready {
    executor.at(&READY)
}

/// Run `poll` as executor `SWI`'s context, on its hart, at the caller's interrupt level,
/// and restore the preempted one.
fn as_running<B: Binding, R, const SWI: u8>(poll: impl FnOnce() -> R) -> R {
    let swi = const { SoftwareInterrupt::constant::<SWI>() };
    let hart = crate::chip::hart_of::<SWI>();
    #[cfg(oer_trace)]
    let observer = B::observer();
    #[cfg(oer_trace)]
    oer_portable_records_contracts_observer::observe!(
        observer,
        crate::observation::Activity::new(
            crate::chip::counted::<B>(),
            swi,
            hart.index(),
            interrupt_level(),
            crate::observation::Phase::WorkStart
        )
    );
    let ran = hart.at(&RUNNING).enter(swi, interrupt_level(), poll);
    #[cfg(oer_trace)]
    oer_portable_records_contracts_observer::observe!(
        observer,
        crate::observation::Activity::new(
            crate::chip::counted::<B>(),
            swi,
            hart.index(),
            interrupt_level(),
            crate::observation::Phase::WorkEnd
        )
    );
    ran
}

/// Executor `swi`'s own words as before its first run: no work, no ready task.
fn forget_work(swi: SoftwareInterrupt) {
    // ORDERING: Relaxed: this hart's executor alone decides by the flag, and it does not
    // run here.
    swi.at(&WORK_PENDING.0).store(0, Ordering::Relaxed);
    swi.at(&READY).clear();
}

/// The part of the interrupt table's row of executor `SWI`'s wake: its software interrupt's,
/// with its one handler, [`Wake::enter`].
pub struct Wake<B, const SWI: u8, P> {
    _part: P,
    _executor: PhantomData<fn() -> B>,
}

impl<B, const SWI: u8, P> Wake<B, SWI, P> {
    pub const fn of(part: P) -> Self {
        Self {
            _part: part,
            _executor: PhantomData,
        }
    }
}

impl<B: Binding, const SWI: u8, P: InterruptSource> InterruptSource for Wake<B, SWI, P> {
    const SOURCE: SourceNumber = const {
        if !P::SOURCE.is(software_interrupt_source::<PortOf<B>>(
            SoftwareInterrupt::constant::<SWI>(),
        )) {
            panic!("the part is another line's");
        }
        P::SOURCE
    };
}

impl<B: Binding, const SWI: u8, P: InterruptSource> Wake<B, SWI, P> {
    /// Lower the line, which has woken the executor's hart from its wait.
    pub fn enter(&mut self) -> Leaves {
        serve_interrupt::<B, _>(const { SoftwareInterrupt::constant::<SWI>() }, || ());
        Leaves::Over
    }
}

/// Software interrupt `SWI`'s line, installed and lowered, before its executor is made: it
/// may cross to the hart the executor runs on, and from here on the line can be raised
/// ([`Raise`]).
#[must_use = "the line's executor is made of it"]
pub struct OwnLine<B, const SWI: u8>(PhantomData<fn() -> B>);

impl<B: Binding, const SWI: u8> OwnLine<B, SWI> {
    /// The line's executor, on its hart, whose own line `wake` is from here on: it wakes
    /// the hart where it rests ([`Executor::rest`]) and its executor while one runs
    /// ([`Executor::run_to_end`]). It is open for good.
    pub fn executor<W, P>(self, hart: &Hart<SWI>, wake: Line<W>) -> Executor<B, SWI>
    where
        W: Entry<Part = Wake<B, SWI, P>, Byte: LineByte<SWI>>,
    {
        crate::hart_binding::check::<SWI, W>();
        wake.open_for_good(&hart.on_hart());
        Executor {
            not_send: PhantomData,
            binding: PhantomData,
        }
    }
}

/// The notify of an end of a hand-over whose task is the rest of the hart that owns
/// software interrupt `SWI` ([`Executor::rest`]): told, it raises the line, from whatever
/// hart. It stores no waker.
pub struct Raise<B, const SWI: u8>(PhantomData<fn() -> B>);

impl<B, const SWI: u8> Raise<B, SWI> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<B, const SWI: u8> Default for Raise<B, SWI> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: Binding, const SWI: u8> oer_portable_memory_hand_over::QueueNotify for Raise<B, SWI> {
    /// Nothing: the hart looks by itself, after it lowered its line.
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        crate::chip::raise_interrupt::<B>(const { SoftwareInterrupt::constant::<SWI>() });
    }
}

/// Scheduler-free thread-mode executor of the chip binding `B`.
///
/// One software interrupt is reserved per executor. Its tasks are woken from any
/// hart, and run on the one that owns it.
pub struct Executor<B, const SWI: u8> {
    not_send: PhantomData<*mut ()>,
    binding: PhantomData<fn() -> B>,
}

impl<B: Binding, const SWI: u8> Executor<B, SWI> {
    /// Run `roots` on the calling hart, whose executor it is, woken through
    /// its software interrupt: `wake` is the line of its row of the image's interrupt table,
    /// whose part is [`Wake`]. It is open from here on, for good. Their timers are those of
    /// `waits` ([`Own`](crate::Own), or [`NoWaits`](crate::NoWaits)). Every
    /// root is ready for the first round ([`Roots`](crate::task::Roots)). It never returns: the hart's program ends with the chip's reset. A foreign
    /// hart's entry fails at compile time.
    pub fn run<R, W, P, D>(self, hart: &Hart<SWI>, wake: Line<W>, mut waits: D, mut roots: R) -> !
    where
        Self: SignalExecutor,
        R: crate::task::Roots,
        W: Entry<Part = Wake<B, SWI, P>, Byte: LineByte<SWI>>,
        D: WaitsBy<B, SWI>,
    {
        crate::hart_binding::check::<SWI, W>();
        let _ = (self.not_send, self.binding);
        let hart = hart.on_hart();
        wake.open_for_good(&hart);
        let mut served = waits.serve(&hart);
        ready_roots::<R, SWI>();
        loop {
            if round::<B, R, _, SWI>(&mut served, &mut roots) == Next::Sleep {
                wait_for_work::<B, R, SWI>();
            }
        }
    }

    /// Run `roots` on the executor's hart until each has finished, and leave the executor's
    /// words as they were before: no task ready, no deadline kept, and what `waits` had given
    /// back at rest. The hart's interrupts are enabled meanwhile, and its own line is open
    /// ([`OwnLine::executor`]).
    pub fn run_to_end<R, D>(&mut self, hart: &Hart<SWI>, mut waits: D, mut roots: R) -> D::Rest
    where
        Self: SignalExecutor,
        R: crate::task::Roots,
        D: WaitsBy<B, SWI>,
    {
        let swi = const { SoftwareInterrupt::constant::<SWI>() };
        forget_work(swi);
        ready_roots::<R, SWI>();
        let hart = hart.on_hart();
        {
            let mut served = waits.serve(&hart);
            loop {
                let next = round::<B, R, _, SWI>(&mut served, &mut roots);
                match (roots.standing(), next) {
                    (crate::task::Standing::Ended, _) => break,
                    (crate::task::Standing::Running, Next::Sleep) => {
                        wait_for_work::<B, R, SWI>();
                    }
                    (crate::task::Standing::Running, Next::Again) => {}
                }
            }
        }
        // A waker that outlived its task marks a bit and raises the line, which finds nothing:
        // the next run forgets it.
        forget_work(swi);
        waits.rest()
    }

    /// Rest for good, and do the work `step` finds: what a hart does that runs nothing. The
    /// caller keeps the hart's interrupts masked; the hart's own line, once raised, ends
    /// the wait all the same.
    ///
    /// The line is lowered before `step` looks, so what a raise announces meanwhile raises
    /// it again: `step` finds it, or the wait ends at once.
    ///
    /// SOURCE(esp32s31): a masked hart leaves `wfi` for an enabled line that pends: every
    /// wait of this executor stands in `interrupt_free` ([`wait_for_work`]), on both harts
    /// (HW_S31_FROM_CPU_ACROSS_HARTS_20261223).
    pub fn rest(&mut self, mut step: impl FnMut(&mut Self) -> Looked) -> ! {
        loop {
            serve_interrupt::<B, _>(const { SoftwareInterrupt::constant::<SWI>() }, || ());
            match step(self) {
                Looked::Worked => {}
                Looked::Nothing => crate::chip::wait_for_interrupt::<B, SWI>(),
            }
        }
    }
}

/// What a step of a hart at rest found ([`Executor::rest`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Looked {
    /// Work, which it did: it looks again before the hart waits.
    Worked,
    Nothing,
}

/// Every root of `R` is ready for the first round.
fn ready_roots<R: crate::task::Roots, const SWI: u8>() {
    let ready = const { SoftwareInterrupt::constant::<SWI>() }.at(&READY);
    for root in crate::task::tasks::<R>() {
        ready.mark(root);
    }
}

/// One round of executor `SWI`: the deadlines that have come, its raised signals, each ready
/// task once, then its alarm.
fn round<B, R, S, const SWI: u8>(served: &mut S, roots: &mut R) -> Next
where
    B: Binding,
    R: crate::task::Roots,
    S: Serve<B>,
    Executor<B, SWI>: SignalExecutor,
{
    // ORDERING: Release: the flag only keeps `wait_for_work` from
    // sleeping; the round reads the ready marks and the signals
    // themselves. A pend on this hart is an interrupt, in sequence
    // with this code. A pend from another hart publishes its mark,
    // then the flag, then raises this executor's line behind `fence
    // w, o` (`SoftwareLine::raise`). If this clear overwrites that
    // flag, the line is raised, or its handler has lowered it behind
    // `fence o, rw` (`Wake::enter`), and `wait_for_work`'s reading of
    // the ready marks follows that fence: it finds the mark and does
    // not sleep. Across harts this rests on the software line's two
    // hardware preconditions (`software_line.rs`), as every raise does.
    let swi = const { SoftwareInterrupt::constant::<SWI>() };
    swi.at(&WORK_PENDING.0).store(0, Ordering::Release);
    as_running::<B, _, SWI>(|| {
        served.dispatch();
        // Raised signals wake their tasks before the round; a signal
        // raised meanwhile marks the work flag again.
        oer_soc_espressif_family_interrupt_table::signal::service::<Executor<B, SWI>>();
        let _ = crate::task::poll_round::<B, R>(swi, swi.at(&READY), swi.at(&CURRENT), roots);
        // The tasks wrote their deadlines while they were polled, and nobody sleeps before
        // this: one load serves them all.
        served.settle()
    })
}

/// The memory context of the thread-mode executor on software interrupt
/// `SWI`, whatever its binding.
pub struct ThreadContext<const SWI: u8>(());

/// Whether the caller runs in the thread-mode executor `SWI`'s context: its
/// run loop on its core, at thread level, not an interrupt preempting it.
fn thread_context<const SWI: u8>() -> bool {
    running_context() == Some(const { SoftwareInterrupt::constant::<SWI>() })
}

#[expect(unsafe_code, reason = "the executor's signal context contract")]
// SAFETY: thread_context is true only in this executor's run loop on
// its hart. running_context() excludes preempting handlers, other
// executors and other harts. One owned software line starts this one
// non-concurrent polling context; no scheduling assumption supplies its
// memory exclusion.
unsafe impl<const SWI: u8> ExecutionContext for ThreadContext<SWI> {
    type Sharing = ();
    fn running() -> bool {
        thread_context::<SWI>()
    }
}

macro_rules! impl_executor_constructors {
    ($number:literal, $line:ident, $right:ident, $install:ident) => {
        impl<B: Binding> SignalExecutor for Executor<B, $number> {
            type Task = TaskId;
            type Context = ThreadContext<$number>;
            const SOURCE: SourceNumber =
                software_interrupt_source::<PortOf<B>>(SoftwareInterrupt::constant::<$number>());
            fn pend<M: oer_portable_values_bounded::Member>(_: &'static IrqSignal<Self, M>) {
                pend::<B>(const { SoftwareInterrupt::constant::<$number>() });
            }
            fn list() -> &'static SignalList<TaskId, Self::Context> {
                static LIST: SignalList<TaskId, ThreadContext<$number>> = SignalList::new();
                &LIST
            }
            fn current(
                cx: &Context<'_>,
                _: &ContextToken<Self::Context>,
            ) -> Result<TaskId, ForeignTask> {
                crate::task::signal_current::<B>(
                    &CURRENT[$number],
                    const { SoftwareInterrupt::constant::<$number>() },
                    cx,
                )
            }
            fn wake(task: TaskId, _: &ContextToken<Self::Context>) {
                crate::task::signal_wake(task);
            }
        }
        impl<B: Binding> OwnLine<B, $number> {
            /// Install the line's typed block from the reset root.
            pub fn new(
                line: HartLine<
                    <PortOf<B> as ExecutorPlatform>::$line,
                    <PortOf<B> as ExecutorPlatform>::$right,
                >,
            ) -> Self {
                crate::chip::$install::<B>(line);
                Self(PhantomData)
            }
        }
        impl<B: Binding> Executor<B, $number> {
            /// The executor on software interrupt line `SWI`: it consumes
            /// the line's typed block from the reset root.
            pub fn new(
                line: HartLine<
                    <PortOf<B> as ExecutorPlatform>::$line,
                    <PortOf<B> as ExecutorPlatform>::$right,
                >,
            ) -> Self {
                let OwnLine(_) = OwnLine::<B, $number>::new(line);
                Self {
                    not_send: PhantomData,
                    binding: PhantomData,
                }
            }
        }
    };
}

impl_executor_constructors!(0, Line0, Line0Right, install_line_0);
impl_executor_constructors!(1, Line1, Line1Right, install_line_1);

/// Make executor `swi` run again: it sees its work flag at its next wake. On another hart
/// than its own the executor's software interrupt is raised, which its table entry routes to
/// its hart.
pub(crate) fn pend<B: Binding>(swi: SoftwareInterrupt) {
    // ORDERING: Release: what the waker wrote before (a task's ready mark) is
    // seen by the executor whose `Acquire` load in `wait_for_work` finds 1.
    swi.at(&WORK_PENDING.0).store(1, Ordering::Release);
    // Executor `n` is hart `n`'s: its runs take that hart's token alone.
    if swi.index() != current_hart::<B>().get() {
        raise_interrupt::<B>(swi);
    }
}

/// Pend executor `swi` for a task its ready mask holds. In the executor's
/// own context the round's end sees the mask and needs no pend.
pub(crate) fn pend_task<B: Binding>(swi: SoftwareInterrupt) {
    if running::<B>() != Some(swi) {
        pend::<B>(swi);
    }
}

fn wait_for_work<B: Binding, R: crate::task::Roots, const SWI: u8>() {
    let swi = const { SoftwareInterrupt::constant::<SWI>() };
    oer_portable_machine_riscv::interrupt_free(|| {
        // ORDERING: Acquire: pairs with a pend's `Release` store of 1, so the
        // ready mark the waker wrote before it is seen by `any` below.
        if swi.at(&WORK_PENDING.0).load(Ordering::Acquire) == 0
            && !swi.at(&READY).any(crate::task::count::<R>())
        {
            crate::chip::wait_for_interrupt::<B, SWI>();
        }
    });
}
