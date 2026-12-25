use crate::SoftwareInterrupt;
use core::{marker::PhantomData, task::Context};
use oer_soc_espressif_family_contracts_platform::ExecutorPlatform;
use oer_soc_espressif_family_interrupt_table::signal::SignalList;

use crate::Fault;
use oer_soc_espressif_family_interrupt_table::ExecutionContext;
use oer_soc_espressif_family_interrupt_table::{
    Entry, Line, SourceNumber,
    signal::{ContextToken, ForeignTask, IrqSignal, SignalExecutor},
};
use oer_soc_espressif_family_platform_runtime::Hart;
use portable_atomic::{AtomicU8, AtomicUsize, Ordering};

use crate::binding::Binding;
use crate::chip::{
    PortOf, SOFTWARE_INTERRUPT_COUNT, current_core, install_line, interrupt_level, raise_interrupt,
    serve_interrupt, software_interrupt_source,
};
pub(crate) use crate::context::NO_EXECUTOR;
use crate::context::Running;
use crate::task::{Current, Ready, Spawner, TaskId, Tasks};

use oer_soc_espressif_family_contracts_platform::HARTS;
const UNASSIGNED_CORE: usize = usize::MAX;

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
    /// The core that claimed each executor, [`UNASSIGNED_CORE`] before its start.
    static EXECUTOR_CORE: [AtomicUsize; SOFTWARE_INTERRUPT_COUNT] =
        [const { AtomicUsize::new(UNASSIGNED_CORE) }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor";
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

/// The executor whose context the caller runs in: [`NO_EXECUTOR`] outside
/// every executor and in a hardware interrupt that preempts one.
pub(crate) fn running<B: Binding>() -> u8 {
    crate::chip::current_hart::<B>()
        .at(&RUNNING)
        .at(interrupt_level())
}

/// [`running`] for the execution contexts, which name no binding: an
/// architectural ID that names no hart runs no executor's context. Every
/// round enters its context through [`as_running`], whose hart check
/// records that ID and resets first.
fn running_context() -> u8 {
    crate::chip::checked_hart().map_or(NO_EXECUTOR, |hart| hart.at(&RUNNING).at(interrupt_level()))
}

/// Executor `executor`'s ready mask.
pub(crate) fn ready(executor: u8) -> Option<&'static Ready> {
    READY.get(usize::from(executor))
}

/// Run `poll` as executor `swi`'s context, at the caller's interrupt level,
/// and restore the preempted one.
fn as_running<B: Binding, T: Tasks<Binding = B>>(swi: u8, poll: impl FnOnce()) {
    let _: PhantomData<T> = PhantomData;
    let hart = crate::chip::current_hart::<B>();
    #[cfg(oer_trace)]
    let observer = T::observer();
    #[cfg(oer_trace)]
    oer_portable_records_contracts_observer::observe!(
        observer,
        crate::observation::Activity::new(
            crate::words::halves(crate::chip::now::<B>())[0],
            swi,
            crate::words::low_octet(hart.get()),
            interrupt_level(),
            crate::observation::Phase::WorkStart
        )
    );
    hart.at(&RUNNING).enter(swi, interrupt_level(), poll);
    #[cfg(oer_trace)]
    oer_portable_records_contracts_observer::observe!(
        observer,
        crate::observation::Activity::new(
            crate::words::halves(crate::chip::now::<B>())[0],
            swi,
            crate::words::low_octet(hart.get()),
            interrupt_level(),
            crate::observation::Phase::WorkEnd
        )
    );
}

/// One poll round of executor `T::EXECUTOR`, in its context: whether a task
/// is ready again.
fn poll_tasks<B: Binding, T: Tasks<Binding = B>, R: crate::task::Roots>(roots: &mut R) -> bool {
    let swi = const {
        match SoftwareInterrupt::from_index(T::EXECUTOR) {
            Some(swi) => swi,
            None => panic!("software interrupt is out of range"),
        }
    };
    crate::task::poll_round::<T, R>(swi.at(&READY), swi.at(&CURRENT), roots)
}

/// The core an executor's word names: none before its start.
fn assigned_core(core: usize) -> Option<usize> {
    (core != UNASSIGNED_CORE).then_some(core)
}

/// Claim executor `swi` for the current core.
///
/// A duplicate claim records the core that holds it and resets.
fn claim_core<B: Binding>(swi: SoftwareInterrupt) {
    // ORDERING: AcqRel on success: the `Release` half publishes the core to
    // the other harts' `Acquire` loads in `pend`; the
    // `Acquire` half reads nothing, the word being unassigned before. Acquire
    // on failure, stronger than it needs: the core found is only recorded.
    swi.at(&EXECUTOR_CORE)
        .compare_exchange(
            UNASSIGNED_CORE,
            current_core::<B>(),
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .unwrap_or_else(|core| {
            Fault::ExecutorClaimed {
                executor: swi as u8,
                core,
            }
            .reset::<PortOf<B>>()
        });
}

/// Release executor `swi`: no core is its own, as before its claim. A waker that outlived
/// its task marks a bit and raises nothing from here on.
fn release_core(swi: SoftwareInterrupt) {
    // ORDERING: Release, stronger than it needs: nobody decides by the word but a pend,
    // and a pend that still read the core raises a line whose hart lowers it before it
    // looks at anything.
    swi.at(&EXECUTOR_CORE)
        .store(UNASSIGNED_CORE, Ordering::Release);
}

/// Executor `swi`'s own words as before its first run: no work, no ready task.
fn forget_work(swi: SoftwareInterrupt) {
    // ORDERING: Relaxed: this hart's executor alone decides by the flag, and it does not
    // run here.
    swi.at(&WORK_PENDING.0).store(0, Ordering::Relaxed);
    swi.at(&READY).clear();
}

/// Software interrupt `SWI`'s line, installed and lowered, before its executor is made: it
/// may cross to the hart the executor runs on, and from here on the line can be raised
/// ([`Raise`]).
#[must_use = "the line's executor is made of it"]
pub struct OwnLine<B, const SWI: u8>(PhantomData<fn() -> B>);

impl<B: Binding, const SWI: u8> OwnLine<B, SWI> {
    /// The line's executor, on hart `H`, whose own line `wake` is from here on: it wakes
    /// the hart where it rests ([`Executor::rest`]) and its executor while one runs
    /// ([`Executor::run_to_end`]). It is open for good.
    pub fn executor<W, const H: u8>(self, hart: &Hart<H>, wake: Line<W>) -> Executor<B, SWI>
    where
        W: Entry,
        W::Part: oer_soc_espressif_family_interrupt_table::InterruptSource,
        W::Byte: oer_soc_espressif_family_interrupt_table::LineByte<H>,
    {
        const {
            if !<W::Part as oer_soc_espressif_family_interrupt_table::InterruptSource>::SOURCE.is(
                software_interrupt_source::<PortOf<B>>(SoftwareInterrupt::constant::<SWI>()),
            ) {
                panic!("the token is not this executor's software interrupt");
            }
        };
        crate::hart_binding::check::<H, W>();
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
    /// Run the tasks `T` and `roots` on the calling core, woken through the
    /// executor's software interrupt: `wake` is that source's token of the
    /// image's interrupt table, whose entry names
    /// [`wake_handler::<B, SWI, _>`](wake_handler) on this core. `init`
    /// starts the first tasks; every root is ready for the first round
    /// ([`Roots`](crate::task::Roots), `()` for none). It never returns: the hart's program
    /// ends with the chip's reset. A foreign
    /// hart's entry fails at compile time; duplicate startup records a fault.
    pub fn run<T, R: crate::task::Roots, W, C, const H: u8, IT>(
        self,
        hart: &Hart<H>,
        router: &oer_soc_espressif_family_interrupt_table::Router<C, H, IT>,
        wake: W,
        part: W::Part,
        mut roots: R,
        init: impl FnOnce(&Spawner<T>),
    ) -> !
    where
        Self: SignalExecutor,
        T: Tasks<Binding = B>,
        W: Entry<Table = IT, Byte = C::Byte>,
        W::Part: oer_soc_espressif_family_interrupt_table::InterruptSource,
        C: oer_soc_espressif_family_interrupt_table::Controller,
        C::Byte: oer_soc_espressif_family_interrupt_table::LineByte<H>,
        IT: oer_soc_espressif_family_interrupt_table::Table,
    {
        const {
            if !<W::Part as oer_soc_espressif_family_interrupt_table::InterruptSource>::SOURCE.is(
                software_interrupt_source::<PortOf<B>>(SoftwareInterrupt::constant::<SWI>()),
            ) {
                panic!("the token is not this executor's software interrupt");
            }
            if T::EXECUTOR != SWI {
                panic!("the tasks are another executor's");
            }
        };
        crate::hart_binding::check::<H, W>();
        let _ = (self.not_send, self.binding);
        router.bind(wake, part).open_for_good(&hart.on_hart());
        claim_core::<B>(const { SoftwareInterrupt::constant::<SWI>() });
        init(&Spawner::new());
        ready_roots::<T, R, SWI>();
        loop {
            round::<B, T, R, SWI>(&mut roots);
            wait_for_work::<B, T, R, SWI>();
        }
    }

    /// Run `roots` on hart `H` until each has finished, and leave the executor's words as
    /// they were before: no core its own, no task ready, no deadline kept or published. The
    /// hart's interrupts are enabled meanwhile, and its own line is open
    /// ([`OwnLine::executor`]).
    ///
    /// A set with static tasks has none that ends, so it does not build here.
    pub fn run_to_end<T, R, const H: u8>(&mut self, _: &Hart<H>, mut roots: R)
    where
        Self: SignalExecutor,
        T: Tasks<Binding = B>,
        R: crate::task::Roots,
    {
        const {
            if T::EXECUTOR != SWI {
                panic!("the tasks are another executor's");
            }
            if T::COUNT != 0 {
                panic!("a run with static tasks does not end");
            }
        };
        let swi = const { SoftwareInterrupt::constant::<SWI>() };
        forget_work(swi);
        claim_core::<B>(swi);
        ready_roots::<T, R, SWI>();
        loop {
            round::<B, T, R, SWI>(&mut roots);
            match roots.standing() {
                crate::task::Standing::Running => wait_for_work::<B, T, R, SWI>(),
                crate::task::Standing::Ended => break,
            }
        }
        as_running::<B, T>(SWI, || crate::time_driver::forget::<B>(swi));
        release_core(swi);
        forget_work(swi);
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
    pub fn rest<T: Tasks<Binding = B>>(&mut self, mut step: impl FnMut(&mut Self) -> Looked) -> ! {
        loop {
            serve_interrupt::<B, _>(const { SoftwareInterrupt::constant::<SWI>() }, || ());
            match step(self) {
                Looked::Worked => {}
                Looked::Nothing => crate::chip::wait_for_interrupt::<B, T>(),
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
fn ready_roots<T: Tasks, R: crate::task::Roots, const SWI: u8>() {
    let ready = const { SoftwareInterrupt::constant::<SWI>() }.at(&READY);
    for root in T::COUNT..crate::task::root_end::<T, R>() {
        ready.mark(root);
    }
}

/// One round of executor `SWI`: its timers, its raised signals, then each ready task once.
fn round<B: Binding, T: Tasks<Binding = B>, R: crate::task::Roots, const SWI: u8>(roots: &mut R)
where
    Executor<B, SWI>: SignalExecutor,
{
    // ORDERING: Release: the flag only keeps `wait_for_work` from
    // sleeping; the round reads the ready marks and the signals
    // themselves. A pend on this hart is an interrupt, in sequence
    // with this code. A pend from another hart publishes its mark,
    // then the flag, then raises this executor's line behind `fence
    // w, o` (`SoftwareLine::raise`). If this clear overwrites that
    // flag, the line is raised, or its handler has lowered it behind
    // `fence o, rw` (`wake_handler`), and `wait_for_work`'s reading of
    // the ready marks follows that fence: it finds the mark and does
    // not sleep. Across harts this rests on the software line's two
    // hardware preconditions (`software_line.rs`), as every raise does.
    const { SoftwareInterrupt::constant::<SWI>() }
        .at(&WORK_PENDING.0)
        .store(0, Ordering::Release);
    as_running::<B, T>(SWI, || {
        crate::time_driver::service::<B, T>(const { SoftwareInterrupt::constant::<SWI>() });
        // Raised signals wake their tasks before the round; a signal
        // raised meanwhile marks the work flag again.
        oer_soc_espressif_family_interrupt_table::signal::service::<Executor<B, SWI>>();
        let _ = poll_tasks::<B, T, R>(roots);
    });
}

/// The memory context of the thread-mode executor on software interrupt
/// `SWI`, whatever its binding.
pub struct ThreadContext<const SWI: u8>(());

/// Whether the caller runs in the thread-mode executor `SWI`'s context: its
/// run loop on its core, at thread level, not an interrupt preempting it.
fn thread_context<const SWI: u8>() -> bool {
    running_context() == SWI
}

#[expect(unsafe_code, reason = "the executor's signal context contract")]
// SAFETY: thread_context is true only in this executor's run loop on
// its claimed hart. running_context() excludes preempting handlers, other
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
    ($number:literal, $block:ident, $take:ident) => {
        impl<B: Binding> SignalExecutor for Executor<B, $number> {
            type Task = TaskId;
            type Context = ThreadContext<$number>;
            const SOURCE: SourceNumber =
                software_interrupt_source::<PortOf<B>>(SoftwareInterrupt::constant::<$number>());
            fn pend(_: &'static IrqSignal<Self>) {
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
                crate::task::signal_current::<B>(&CURRENT[$number], $number, cx)
            }
            fn wake(task: TaskId, _: &ContextToken<Self::Context>) {
                crate::task::signal_wake(task);
            }
        }
        impl<B: Binding> OwnLine<B, $number> {
            /// Install the line's typed block from the reset root.
            pub fn new(interrupt: <PortOf<B> as ExecutorPlatform>::$block) -> Self {
                install_line::<B>(
                    const { SoftwareInterrupt::constant::<$number>() },
                    crate::chip::$take::<B>(interrupt),
                );
                Self(PhantomData)
            }
        }
        impl<B: Binding> Executor<B, $number> {
            /// The executor on software interrupt line `SWI`: it consumes
            /// the line's typed block from the reset root.
            pub fn new(interrupt: <PortOf<B> as ExecutorPlatform>::$block) -> Self {
                let OwnLine(_) = OwnLine::<B, $number>::new(interrupt);
                Self {
                    not_send: PhantomData,
                    binding: PhantomData,
                }
            }
        }
    };
}

impl_executor_constructors!(0, Line0, own_line_0);
impl_executor_constructors!(1, Line1, own_line_1);
impl_executor_constructors!(2, Line2, own_line_2);
impl_executor_constructors!(3, Line3, own_line_3);

/// The interrupt-table handler of a thread-mode executor's software interrupt
/// (`FROM_CPU_INTR<SWI>`), which holds the line's interrupt part: it lowers
/// the line, which wakes the executor's core from its wait.
pub fn wake_handler<
    B: Binding,
    const SWI: u8,
    P: oer_soc_espressif_family_interrupt_table::InterruptSource,
>(
    _: &mut P,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    const {
        if !P::SOURCE.is(software_interrupt_source::<PortOf<B>>(
            SoftwareInterrupt::constant::<SWI>(),
        )) {
            panic!("the part is another line's");
        }
    };
    serve_interrupt::<B, _>(const { SoftwareInterrupt::constant::<SWI>() }, || ());
    oer_soc_espressif_family_interrupt_table::Leaves::Over
}

/// Make executor `swi` run again: it sees its work flag at its next wake. On another
/// hart the
/// executor's software interrupt is raised, which its table entry routes to its hart:
/// the one way from hart to hart. A waker names an executor that has claimed its
/// hart, since only its poll makes one.
pub(crate) fn pend<B: Binding>(swi: SoftwareInterrupt) {
    let work = swi.at(&WORK_PENDING.0);
    let core = swi.at(&EXECUTOR_CORE);
    // ORDERING: Release: what the waker wrote before (a task's ready mark) is
    // seen by the executor whose `Acquire` load in `wait_for_work` finds 1.
    work.store(1, Ordering::Release);
    // ORDERING: Acquire: pairs with the claim's `Release` half, so the core
    // read is the claimer's.
    let target_core = assigned_core(core.load(Ordering::Acquire));
    if target_core.is_some_and(|core| core != current_core::<B>()) {
        raise_interrupt::<B>(swi);
    }
}

/// A level's waker woken on hart `current`, not on its own: the crossed-wake fault,
/// recorded and reset.
pub(crate) fn refuse_crossed_level_wake<B: Binding>(current: usize) {
    Fault::WakerCrossedHarts { current }.reset::<PortOf<B>>();
}

/// Pend executor `swi` for a task its ready mask holds. In the executor's
/// own context the round's end sees the mask and needs no pend.
pub(crate) fn pend_task<B: Binding>(swi: SoftwareInterrupt) {
    if running::<B>() != swi as u8 {
        pend::<B>(swi);
    }
}

fn wait_for_work<B: Binding, T: Tasks<Binding = B>, R: crate::task::Roots, const SWI: u8>() {
    let swi = const { SoftwareInterrupt::constant::<SWI>() };
    oer_portable_machine_riscv::interrupt_free(|| {
        // ORDERING: Acquire: pairs with a pend's `Release` store of 1, so the
        // ready mark the waker wrote before it is seen by `any` below.
        if swi.at(&WORK_PENDING.0).load(Ordering::Acquire) == 0
            && !swi.at(&READY).any(crate::task::root_end::<T, R>())
        {
            crate::chip::wait_for_interrupt::<B, T>();
        }
    });
}
