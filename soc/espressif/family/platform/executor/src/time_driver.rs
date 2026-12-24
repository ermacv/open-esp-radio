//! The Embassy time driver: one timer queue and one SYSTIMER comparator per
//! executor, and our own sole writer of the SYSTIMER comparator registers.
//!
//! - Each executor given a comparator ([`init`], [`grant`]) owns a queue that only its own context
//!   touches: a timer is registered while the executor polls the task, and
//!   expired timers are dispatched before it polls. The queue holds one
//!   deadline per task, by the task's index, which the waker names; an
//!   expired deadline marks its task ready. A timer registered from another
//!   context than its task's executor, or with another executor's waker,
//!   wakes the task at once, so it registers again from its own context. No
//!   queue is shared between contexts, and none is locked.
//! - Each bound executor has its own comparator, whose alarm interrupt
//!   ([`alarm_interrupt`]) only acknowledges its own bit in `INT_CLR` (a
//!   write-one-to-clear, no read-modify-write) and pends that executor.
//! - Programming a comparator takes the vendor sequence (ESP-IDF
//!   `systimer_hal_set_alarm_target`: disable the alarm, write the target,
//!   load it, enable the alarm). The alarm enables share the `CONF` word, so
//!   one executor alone, the writer named at [`init`], writes the SYSTIMER
//!   registers. Another executor publishes its next deadline in a
//!   single-writer cell ([`DeadlineCell`]) and pends the writer, which
//!   programs that executor's comparator. A torn read is skipped: the
//!   publisher pends the writer again after every write.
//!
//! - An executor on another hart than the writer's gets its comparator
//!   through an [`AlarmGrant`]: [`grant`] borrows the writer's
//!   [`Time`] on the writer's hart, publishes the assignment and
//!   binds the comparator in the writer's bank (its mode, enable and
//!   interrupt enable, the shared words); the affine grant then moves to the
//!   executor's hart, whose own router routes the alarm there
//!   ([`AlarmGrant::bind`]). The alarm handler on that hart acknowledges its
//!   own `INT_CLR` bit; it writes no shared word, so the writer stays the
//!   one writer of the SYSTIMER configuration on every hart. The executor
//!   publishes its deadlines to the writer, whose pend crosses harts through
//!   its software line (`fence w, o`, then the raise).
//!
//! A timer on a hart other than the writer's waits, past its deadline, for
//! the publication's raise to reach the writer's hart, for the writer's
//! context to run there (it can be preempted by every handler above it) and
//! for the writer executor's round in progress to end, since the writer
//! programs published deadlines only when it serves its timers at the start
//! of a round; then for the alarm's own interrupt and the receiving
//! executor's round. The writer's longest round is therefore part of every
//! other hart's timer latency. These are stated parts of the bound, not
//! measured numbers.
//!
//! The time driver's statics that contexts of different harts touch (the
//! assignments, the published deadlines, the fired flags and the per-executor
//! slots, whose neighbours belong to other harts) sit in critical SRAM.
//!
//! [`init`] owns the running timer's blocks from the reset root without
//! resetting its counter or clock. The binding's platform port supplies the
//! source identities.

use core::{marker::PhantomData, task::Waker};

use crate::{Fault, SoftwareInterrupt};
use oer_portable_memory_placement::OnceValue;
use oer_portable_time_values::Duration;
use oer_soc_espressif_family_interrupt_table::{ContextCell, ContextProof, Leaves};

use embassy_time_driver::Driver;
use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_family_interrupt_table::{Entry, Line, LineByte, Open, Rows, SourceNumber};
use portable_atomic::{AtomicBool, AtomicU8, Ordering};

use crate::{
    binding::{Binding, TimeDriver},
    chip::{PortOf, SOFTWARE_INTERRUPT_COUNT, alarm_source},
    deadline_cell::DeadlineCell,
    executor::{NO_EXECUTOR, pend, ready, running},
    systimer::{AlarmPart, Comparator, ComparatorWriter, SystemTimer},
    task::TaskId,
    timer::{Registration, SystemClock, Timer, Waits, schedule},
    timer_queue::{Alarm, WakeQueue},
};
use oer_soc_espressif_family_contracts_platform::ExecutorPlatform;

const COMPARATOR_COUNT: usize = 3;
const NO_COMPARATOR: u8 = u8::MAX;
/// The comparators' 52-bit range.
const TICK_MASK: u64 = 0xF_FFFF_FFFF_FFFF;

fn alarm_slot<T>(comparator: Comparator, entries: &[T; COMPARATOR_COUNT]) -> &T {
    let [zero, one, two] = entries;
    match comparator {
        Comparator::Zero => zero,
        Comparator::One => one,
        Comparator::Two => two,
    }
}
fn alarm_slot_mut<T>(comparator: Comparator, entries: &mut [T; COMPARATOR_COUNT]) -> &mut T {
    let [zero, one, two] = entries;
    match comparator {
        Comparator::Zero => zero,
        Comparator::One => one,
        Comparator::Two => two,
    }
}

macro_rules! timer_observe {
    ($observer:expr, $executor:expr, $phase:ident, $at:expr, $value:expr) => {
        #[cfg(oer_trace)]
        crate::observation::timer::emit(
            &$observer,
            $executor,
            crate::observation::timer::Phase::$phase,
            $at,
            $value,
        );
    };
}

/// One executor's timers. Only that executor's context touches it.
struct Slot {
    queue: WakeQueue,
    /// The writer's view of each comparator it programs for another
    /// executor: the generation of the deadline it programmed.
    programmed: [Option<u32>; COMPARATOR_COUNT],
}

// Private to with_slot: no caller can apply a proof to a different slot.
struct SlotContext(PhantomData<*mut ()>);

#[expect(
    unsafe_code,
    reason = "the slot access proof replaces its Sync promise"
)]
// SAFETY: only with_slot constructs this proof, after checking running() for
// the selected slot. Each executor runs on one core and never concurrently
// with itself; preempting contexts cannot obtain that slot's proof. Slot is
// const-initialized and retained for the image's lifetime.
unsafe impl ContextProof for SlotContext {
    type Sharing = ();
    fn is_current(&self) -> bool {
        true
    }
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Each executor's timers. Executors of different harts touch
    /// neighbouring slots, so the array sits in critical SRAM.
    static SLOTS: [ContextCell<Slot, SlotContext>; SOFTWARE_INTERRUPT_COUNT] = [const {
        ContextCell::new(Slot {
            queue: WakeQueue::new(),
            programmed: [None; COMPARATOR_COUNT],
        })
    }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor_time";
}

/// A successful assignment always carries both bounded identities.
#[derive(Clone, Copy)]
struct Assignment {
    comparator: Comparator,
    writer: SoftwareInterrupt,
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    /// No assignment exists before the executor's alarm is bound. A grant
    /// publishes it on the writer's hart; the executor's hart reads it.
    static COMPARATOR_OF: [OnceValue<Assignment>; SOFTWARE_INTERRUPT_COUNT] =
        [const { OnceValue::new() }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor_time";
    /// An alarm has no receiving executor until its assignment is published.
    /// The alarm's handler reads it on its own hart.
    static EXECUTOR_OF: [OnceValue<SoftwareInterrupt>; COMPARATOR_COUNT] =
        [const { OnceValue::new() }; COMPARATOR_COUNT], in critical_data "executor_time";
    /// Each executor's next deadline, published to the writer, on any hart.
    static PUBLISHED: [DeadlineCell; SOFTWARE_INTERRUPT_COUNT] =
        [const { DeadlineCell::new(u64::MAX) }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor_time";
}
/// The one executor that writes the SYSTIMER registers.
static WRITER: AtomicU8 = AtomicU8::new(NO_EXECUTOR);

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Each comparator's fired flag, set by its alarm handler for its
    /// executor, on the alarm's hart; neighbouring flags belong to other
    /// harts' alarms.
    static ALARM_FIRED: [AtomicBool; COMPARATOR_COUNT] =
        [const { AtomicBool::new(false) }; COMPARATOR_COUNT], in critical_data "executor_time";
}

/// Run `f` on executor `swi`'s slot in its context; refuse a nested borrow.
fn with_slot<B: Binding, R>(swi: SoftwareInterrupt, f: impl FnOnce(&mut Slot) -> R) -> Option<R> {
    if running::<B>() != swi as u8 {
        return None;
    }
    let cell = swi.at(&SLOTS);
    cell.with(&SlotContext(PhantomData), f)
}

use crate::chip::now;

/// The comparator whose alarm interrupt is `source`.
const fn comparator_of_source<P: ExecutorPlatform>(source: SourceNumber) -> Option<Comparator> {
    if source.is(alarm_source::<P>(Comparator::Zero)) {
        Some(Comparator::Zero)
    } else if source.is(alarm_source::<P>(Comparator::One)) {
        Some(Comparator::One)
    } else if source.is(alarm_source::<P>(Comparator::Two)) {
        Some(Comparator::Two)
    } else {
        None
    }
}

/// The time, started: the system timer's counter runs and the writer's alarm is
/// bound. It lends the program's timers ([`Time::timer`]), gives its clock
/// ([`Time::clock`]) and is the authority to bind more alarms.
///
/// It remains on the hart that started it, the writer's: an alarm of another hart
/// leaves it as an [`AlarmGrant`].
#[must_use = "no task waits without the time"]
pub struct Time<B: Binding> {
    writer: SoftwareInterrupt,
    _binding: PhantomData<fn() -> B>,
    _local: PhantomData<*mut ()>,
}

impl<B: Binding> Time<B> {
    /// A timer for this hart's tasks, lent for as long as the time is borrowed. It is
    /// `Copy`, and never leaves the hart's executors.
    pub const fn timer(&self) -> Timer<'_, B> {
        Timer::of(self.clock())
    }

    /// The clock, for whoever only reads: a level's task, a handler, another hart.
    pub const fn clock(&self) -> SystemClock<B> {
        SystemClock::started()
    }
}

impl<B: Binding> Waits for B {
    fn counted() -> Duration {
        Duration::from_micros(now::<B>())
    }
    fn register(at: Duration, task: TaskId) -> Registration {
        register::<B, _>(
            at.as_micros(),
            task,
            &oer_portable_records_contracts_observer::Noop,
        )
    }
}

/// Register `task`'s deadline `at` in its executor's queue, in that executor's
/// context alone.
fn register<B: Binding, O: oer_portable_records_contracts_observer::Observer>(
    at: u64,
    task: TaskId,
    observer: &O,
) -> Registration {
    let _ = observer;
    let swi = task.executor();
    let Some(assignment) = swi.at(&COMPARATOR_OF).get().copied() else {
        Fault::MissingComparator {
            executor: swi as u8,
            comparator: NO_COMPARATOR,
        }
        .reset::<PortOf<B>>();
    };
    with_slot::<B, _>(swi, |slot| {
        timer_observe!(observer, swi, Registration, now::<B>(), at);
        if let Some(now) = slot
            .queue
            .schedule_wake(at, task.index(), now::<B>, mark(swi))
        {
            rearm::<B, _>(swi, assignment, slot, now, Alarm::Quiet, observer);
        }
    })
    .map_or(Registration::Elsewhere, |()| Registration::Queued)
}

/// Install the time driver over the SoC's system timer: `systimer` is
/// consumed for the rest of the program. Executor `WRITER` serves the
/// comparator of `alarm`'s source and writes the SYSTIMER registers for
/// every executor; give the others theirs with [`grant`].
///
/// Call it before interrupts are enabled.
///
/// # Errors
/// [`Fault::CounterLatchStuck`]: the counter's latch does not settle. Duplicate
/// installation records a fault and resets.
pub fn init<B: Binding, const WRITER_SWI: u8, A, C, const H: u8, IT>(
    systimer: SystemTimer<PortOf<B>>,
    hart: &oer_soc_espressif_family_platform_runtime::Hart<H>,
    router: &oer_soc_espressif_family_interrupt_table::Router<C, H, IT>,
    alarm: A,
    part: A::Part,
) -> Result<Time<B>, Fault>
where
    A: Entry<Table = IT, Byte = C::Byte>,
    A::Part: AlarmPart,
    C: oer_soc_espressif_family_interrupt_table::Controller,
    C::Byte: oer_soc_espressif_family_interrupt_table::LineByte<H>,
    IT: oer_soc_espressif_family_interrupt_table::Table,
{
    let identity = const { SoftwareInterrupt::constant::<WRITER_SWI>() };
    // ORDERING: Acquire, stronger than it needs: the word is read only here
    // and by the exchange below, which decides; it publishes no data.
    let writer = WRITER.load(Ordering::Acquire);
    if writer != NO_EXECUTOR {
        Fault::TimerInstalled { writer }.reset::<PortOf<B>>();
    }
    let bank = ComparatorWriter::adopt::<B>(systimer)?;
    if B::storage().bank.install(bank).is_err() {
        Fault::TimerInstalled { writer }.reset::<PortOf<B>>();
    }
    // ORDERING: AcqRel on success, Acquire on failure, stronger than they
    // need: the word is read only by this installation, and the bank above
    // is published by its own cell's `Release`.
    if let Err(writer) =
        WRITER.compare_exchange(NO_EXECUTOR, WRITER_SWI, Ordering::AcqRel, Ordering::Acquire)
    {
        Fault::TimerInstalled { writer }.reset::<PortOf<B>>();
    }
    crate::hart_binding::check::<H, A>();
    let mut part = part;
    assign::<B, WRITER_SWI, A>(identity, &mut part);
    router.bind(alarm, part).open_for_good(&hart.on_hart());
    Ok(Time {
        writer: identity,
        _binding: PhantomData,
        _local: PhantomData,
    })
}

/// The alarm of an executor of another hart: its comparator is the executor's in the
/// writer's bank, and this the right to its line, closed. It crosses to that hart (`Send`
/// with its line), which opens it for as long as it waits ([`AlarmGrant::open`]).
#[must_use = "without its line open an alarm wakes nobody"]
pub struct AlarmGrant<B: Binding, const SWI: u8, A: Entry> {
    line: Line<A>,
    _binding: PhantomData<fn() -> B>,
}

/// Give executor `SWI`, which runs on the hart of `alarm`'s table entry, the comparator of
/// `alarm`'s source: on the writer's hart, publish the assignment, bind the comparator in
/// the writer's bank and bind the entry among that hart's `rows`.
///
/// Duplicate assignment or an unavailable timer bank records a fault and
/// resets.
pub fn grant<B: Binding, const SWI: u8, A, C, const H: u8, IT>(
    ready: &mut Time<B>,
    rows: &Rows<C, H, IT>,
    alarm: A,
    mut part: A::Part,
) -> AlarmGrant<B, SWI, A>
where
    A: Entry<Table = IT, Byte = C::Byte>,
    A::Part: AlarmPart,
    C: oer_soc_espressif_family_interrupt_table::Controller,
    IT: oer_soc_espressif_family_interrupt_table::Table,
{
    assign::<B, SWI, A>(ready.writer, &mut part);
    AlarmGrant {
        line: rows.bind(alarm, part),
        _binding: PhantomData,
    }
}

impl<B: Binding, const SWI: u8, A: Entry> AlarmGrant<B, SWI, A> {
    /// Open the alarm's line on its hart. The timers of the hart's tasks last as long as
    /// what this gives, whose end closes the line.
    pub fn open<'l, const H: u8>(&'l mut self, hart: &'l OnHart<H>) -> OpenAlarm<'l, B, A, H>
    where
        A::Byte: LineByte<H>,
    {
        crate::hart_binding::check::<H, A>();
        OpenAlarm {
            _open: self.line.open(hart),
            _binding: PhantomData,
        }
    }
}

/// An alarm whose line is open: it lends the timers of its hart's tasks.
#[must_use = "the alarm's line is closed when this ends"]
pub struct OpenAlarm<'l, B: Binding, A: Entry, const H: u8>
where
    A::Byte: LineByte<H>,
{
    _open: Open<'l, A, H>,
    _binding: PhantomData<fn() -> B>,
}

impl<B: Binding, A: Entry, const H: u8> OpenAlarm<'_, B, A, H>
where
    A::Byte: LineByte<H>,
{
    /// A timer for this hart's tasks: `Copy`, and never off the hart.
    pub const fn timer(&self) -> Timer<'_, B> {
        Timer::of(SystemClock::started())
    }
}

/// The writer's half of a binding, on the writer's hart: publish executor
/// `SWI`'s assignment and its comparator's receiving executor, then bind the
/// comparator in one-shot mode (the writer's shared words).
fn assign<B: Binding, const SWI: u8, A>(writer: SoftwareInterrupt, part: &mut A::Part)
where
    A: Entry,
    A::Part: AlarmPart,
{
    let comparator = const {
        let comparator = comparator_of_source::<PortOf<B>>(
            <A::Part as oer_soc_espressif_family_interrupt_table::InterruptSource>::SOURCE,
        );
        let Some(comparator) = comparator else {
            panic!("the token is not a SYSTIMER alarm");
        };
        if SWI as usize >= SOFTWARE_INTERRUPT_COUNT {
            panic!("no such executor");
        }
        comparator
    };
    let executor = const { SoftwareInterrupt::constant::<SWI>() };
    if executor
        .at(&COMPARATOR_OF)
        .set(Assignment { comparator, writer })
        .is_err()
    {
        // init creates the only authority; bind and grant borrow it
        // exclusively and neither call yields. A duplicate therefore sees a
        // completed earlier publication. The sentinel also keeps diagnostics
        // nonblocking if a fault interrupts publication before its READY
        // marker.
        let previous = executor
            .at(&COMPARATOR_OF)
            .get()
            .copied()
            .map_or(NO_COMPARATOR, |assignment| assignment.comparator as u8);
        Fault::TimerBinding {
            executor: SWI,
            comparator: comparator as u8,
            previous,
        }
        .reset::<PortOf<B>>();
    }
    if alarm_slot(comparator, &EXECUTOR_OF)
        .set(const { SoftwareInterrupt::constant::<SWI>() })
        .is_err()
    {
        let previous = alarm_slot(comparator, &EXECUTOR_OF)
            .get()
            .copied()
            .map_or(NO_EXECUTOR, |executor| executor as u8);
        Fault::TimerBinding {
            executor: SWI,
            comparator: comparator as u8,
            previous,
        }
        .reset::<PortOf<B>>();
    }
    if B::storage().bank.lend(|bank| bank.bind(part)).is_err() {
        Fault::TimerBankUnavailable {
            comparator: comparator as u8,
        }
        .reset::<PortOf<B>>();
    }
}

/// Program `comparator` for `deadline` (microseconds), in the writer's
/// context only. A deadline already past fires at once: the S31 comparator
/// raises its interrupt when enabled with a target behind the counter
/// (ESP-IDF `SYSTIMER_LL_ALARM_MISS_COMPENSATE`).
fn program<B: Binding>(comparator: Comparator, deadline: u64) {
    let ticks = (deadline != u64::MAX).then(|| {
        deadline
            .saturating_mul(PortOf::<B>::TICKS_PER_MICROSECOND)
            .min(TICK_MASK)
    });
    if B::storage()
        .bank
        .lend(|bank| bank.program(comparator, ticks))
        .is_err()
    {
        Fault::TimerBankUnavailable {
            comparator: comparator as u8,
        }
        .reset::<PortOf<B>>();
    }
}

/// Mark executor `swi`'s task ready, in its context before it polls.
fn mark(swi: SoftwareInterrupt) -> impl FnMut(u8) {
    let ready = ready(swi as u8);
    move |index| {
        if let Some(ready) = ready {
            ready.mark(index);
        }
    }
}

/// After `slot`'s queue changed: program its comparator (the writer) or
/// publish its next deadline to the writer.
fn rearm<B: Binding, O: oer_portable_records_contracts_observer::Observer>(
    swi: SoftwareInterrupt,
    assignment: Assignment,
    slot: &mut Slot,
    now: u64,
    alarm: Alarm,
    observer: &O,
) {
    let _ = observer;
    let comparator = assignment.comparator;
    let Some(next) = slot.queue.alarm_deadline(alarm) else {
        return;
    };
    let writer = assignment.writer;
    #[cfg(oer_trace)]
    crate::observation::timer::emit(
        observer,
        swi,
        if next == u64::MAX {
            crate::observation::timer::Phase::Stop
        } else {
            crate::observation::timer::Phase::Arm
        },
        now,
        next,
    );
    if swi == writer {
        program::<B>(comparator, next);
    } else {
        swi.at(&PUBLISHED).publish(next);
        pend::<B>(writer);
    }
    #[cfg(oer_trace)]
    if next != u64::MAX {
        timer_observe!(observer, swi, Armed, self::now::<B>(), 0);
    }
    let _ = now;
}

/// Serve executor `swi`'s timers, in its context before it polls: dispatch
/// its expired timers and rearm; the writer also programs the comparators
/// whose executors published a new deadline.
pub(crate) fn service<B: Binding, T: crate::Tasks<Binding = B>>(swi: SoftwareInterrupt) {
    let _: PhantomData<T> = PhantomData;
    let Some(assignment) = swi.at(&COMPARATOR_OF).get().copied() else {
        return;
    };
    let comparator = assignment.comparator;
    #[cfg(oer_trace)]
    let observer = T::observer();
    #[cfg(not(oer_trace))]
    let observer = oer_portable_records_contracts_observer::Noop;
    let _ = with_slot::<B, _>(swi, |slot| {
        // ORDERING: AcqRel, stronger than it needs: the flag carries only
        // itself (the alarm fired, for the trace); the queue's deadlines are
        // read from the counter, not from the handler's writes.
        let fired = alarm_slot(comparator, &ALARM_FIRED).swap(false, Ordering::AcqRel);
        let alarm = if fired { Alarm::Came } else { Alarm::Quiet };
        let start = now::<B>();
        timer_observe!(observer, swi, Dispatch, start, u64::from(fired));
        slot.queue.dispatch_expired(start, mark(swi));
        timer_observe!(observer, swi, Dispatched, now::<B>(), 0);
        // Only an actual alarm leaves the comparator idle. A task's self-wake
        // must not disable and program an unchanged comparator on every poll.
        rearm::<B, _>(swi, assignment, slot, start, alarm, &observer);
        if swi == assignment.writer {
            program_published::<B>(slot);
        }
    });
}

/// Executor `swi` runs no more: its queue emptied in its context, and no deadline of its
/// published. The writer switches the comparator off in its next round.
pub(crate) fn forget<B: Binding>(swi: SoftwareInterrupt) {
    let Some(assignment) = swi.at(&COMPARATOR_OF).get().copied() else {
        return;
    };
    let _ = with_slot::<B, _>(swi, |slot| {
        slot.queue.clear();
        rearm::<B, _>(
            swi,
            assignment,
            slot,
            now::<B>(),
            Alarm::Quiet,
            &oer_portable_records_contracts_observer::Noop,
        );
    });
}

/// The writer programs every other executor's comparator whose published
/// deadline it has not programmed yet. A torn read is left for the next
/// pass, which the publisher's pend brings.
fn program_published<B: Binding>(writer: &mut Slot) {
    for (swi, (cell, assignment)) in PUBLISHED.iter().zip(COMPARATOR_OF.iter()).enumerate() {
        let Some(assignment) = assignment.get().copied() else {
            continue;
        };
        let comparator = assignment.comparator;
        if swi == assignment.writer.index() {
            continue;
        }
        let Some(published) = cell.read() else {
            continue;
        };
        let programmed = alarm_slot_mut(comparator, &mut writer.programmed);
        if *programmed != Some(published.generation) {
            program::<B>(comparator, published.value);
            *programmed = Some(published.generation);
        }
    }
}

/// The interrupt-table handler of comparator `COMPARATOR`'s alarm
/// (`SYSTIMER_TARGET<COMPARATOR>`), which holds the comparator's alarm part:
/// it acknowledges the alarm and pends the comparator's executor. It writes
/// no other register and touches no queue.
pub fn alarm_interrupt<T: crate::Tasks, const COMPARATOR: u8, P: AlarmPart>(part: &mut P) -> Leaves
where
    T::Binding: Binding,
{
    const {
        if P::COMPARATOR as u8 != COMPARATOR {
            panic!("the part is another comparator's");
        }
    };
    #[cfg(oer_trace)]
    let entered = now::<T::Binding>();
    part.acknowledge();
    #[cfg(oer_trace)]
    if let Some(executor) = alarm_slot(P::COMPARATOR, &EXECUTOR_OF).get().copied() {
        timer_observe!(
            T::observer(),
            executor,
            Interrupt,
            entered,
            now::<T::Binding>()
        );
    }
    // ORDERING: Release, stronger than it needs: the flag carries only itself;
    // the executor's pend below wakes its round.
    alarm_slot(P::COMPARATOR, &ALARM_FIRED).store(true, Ordering::Release);
    if let Some(executor) = alarm_slot(P::COMPARATOR, &EXECUTOR_OF).get().copied() {
        pend::<T::Binding>(executor);
    }
    Leaves::Over
}

impl<B: Binding, O: oer_portable_records_contracts_observer::Observer + Send + Sync + 'static>
    Driver for TimeDriver<B, O>
{
    #[inline]
    fn now(&self) -> u64 {
        now::<B>()
    }

    fn schedule_wake(&self, at: u64, waker: &Waker) {
        #[cfg(oer_trace)]
        let observer = &self.observer;
        #[cfg(not(oer_trace))]
        let observer = &oer_portable_records_contracts_observer::Noop;
        schedule::<B>(waker, |task| register::<B, _>(at, task, observer));
    }
}
