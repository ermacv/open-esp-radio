//! An executor's own alarm: a comparator of the system timer whose target the executor
//! alone loads, once a round, and whose interrupt pends it.
//!
//! A [`HartAlarm`] is the comparator at rest: its target and its handler's line, closed. It
//! crosses to the hart whose executor it is. There [`HartAlarm::waits`] makes [`Own`] of it
//! and the executor's [`Waits`], which lends the tasks their timer and is taken by the run:
//! the line is open while the executor runs, and no longer.

use core::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering},
};

use oer_ip_espressif_systimer_access_order::{AlarmPart, AlarmTarget, Count, silence};
use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_family_interrupt_table::{
    Entry, InterruptSource, Leaves, Line, LineByte, Open, SourceNumber,
};

use crate::{
    SoftwareInterrupt, Waits,
    binding::Binding,
    chip::SOFTWARE_INTERRUPT_COUNT,
    executor::{mark, pend},
    timer::{Counts, SystemClock, Timer},
    waits::{Held, Settled},
};

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Whether an executor's alarm came since it last looked: its handler's word to it.
    static CAME: [AtomicBool; SOFTWARE_INTERRUPT_COUNT] =
        [const { AtomicBool::new(false) }; SOFTWARE_INTERRUPT_COUNT], in critical_data "executor_time";
}

/// The part of the interrupt table's row of executor `SWI`'s alarm: comparator `P`'s
/// interrupt, with its one handler, [`Alarm::enter`].
pub struct Alarm<B, const SWI: u8, P> {
    part: P,
    _executor: PhantomData<fn() -> B>,
}

impl<B, const SWI: u8, P> Alarm<B, SWI, P> {
    pub const fn of(part: P) -> Self {
        Self {
            part,
            _executor: PhantomData,
        }
    }
}

impl<B, const SWI: u8, P: InterruptSource> InterruptSource for Alarm<B, SWI, P> {
    const SOURCE: SourceNumber = P::SOURCE;
}

impl<B: Binding, const SWI: u8, P: AlarmPart + InterruptSource> Alarm<B, SWI, P> {
    /// Acknowledge the comparator's interrupt and have the executor go round. It writes no
    /// other register and touches no deadline.
    pub fn enter(&mut self) -> Leaves {
        let executor = const { SoftwareInterrupt::constant::<SWI>() };
        self.part.acknowledge();
        // ORDERING: Release, stronger than it needs: the flag carries only itself, and the
        // executor's pend below has it look.
        executor.at(&CAME).store(true, Ordering::Release);
        pend::<B>(executor);
        Leaves::Over
    }
}

/// The comparator of a row's part.
pub trait RowAlarm<B, const SWI: u8> {
    type Target: AlarmTarget;
}

impl<B, const SWI: u8, P: AlarmPart> RowAlarm<B, SWI> for Alarm<B, SWI, P> {
    type Target = P::Target;
}

/// The comparator of `A`'s row.
type TargetOf<B, const SWI: u8, A> = <<A as Entry>::Part as RowAlarm<B, SWI>>::Target;

/// Executor `SWI`'s alarm at rest: its comparator's target, and its handler's line, closed.
/// It crosses to the executor's hart.
#[must_use = "an executor without an alarm has no timer"]
pub struct HartAlarm<B: Counts, const SWI: u8, A: Entry<Part: RowAlarm<B, SWI>>> {
    clock: SystemClock<B>,
    line: Line<A>,
    target: TargetOf<B, SWI, A>,
}

impl<B: Counts, const SWI: u8, A: Entry<Part: RowAlarm<B, SWI>>> HartAlarm<B, SWI, A> {
    /// The alarm of the row that `line` is of, by a started timer.
    pub const fn of(clock: SystemClock<B>, line: Line<A>, target: TargetOf<B, SWI, A>) -> Self {
        const {
            if !A::HART.is(oer_portable_machine_riscv::OnHart::<SWI>::HART) {
                panic!("an executor's alarm is on its own hart");
            }
        };
        Self {
            clock,
            line,
            target,
        }
    }

    /// The deadlines of the executor's tasks in `waits`, served by this alarm.
    pub const fn waits(self, waits: &Waits) -> Own<'_, B, SWI, A> {
        Own { waits, alarm: self }
    }
}

/// What executor `SWI` waits by: the place of its tasks' deadlines, and its alarm.
///
/// It lends the timers, and the executor's run takes it. **Let go without a run, its timers
/// wake nobody.**
#[must_use = "its timers wake nobody unless an executor runs by it"]
pub struct Own<'w, B: Counts, const SWI: u8, A: Entry<Part: RowAlarm<B, SWI>>> {
    waits: &'w Waits,
    alarm: HartAlarm<B, SWI, A>,
}

impl<'w, B: Counts, const SWI: u8, A: Entry<Part: RowAlarm<B, SWI>>> Own<'w, B, SWI, A> {
    /// A timer for the executor's tasks: `Copy`, and never off the hart.
    pub const fn timer(&self) -> Timer<'w, B, SWI> {
        Timer::of(self.alarm.clock, self.waits)
    }
}

/// An executor that waits for no time: its tasks have no timer.
pub struct NoWaits;

/// Whether the executor may sleep once its round is over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// What it waits for wakes it.
    Sleep,
    /// A deadline has come meanwhile: it goes round again.
    Again,
}

/// What an executor waits a time by: [`Own`], or [`NoWaits`].
pub trait WaitsBy<B: Binding, const SWI: u8> {
    /// It while the executor runs. Its end closes the line and has the comparator hold none.
    type Served<'r>: Serve<B>
    where
        Self: 'r;
    /// What a run that ends gives back.
    type Rest;
    fn serve<'r>(&'r mut self, hart: &'r OnHart<SWI>) -> Self::Served<'r>;
    fn rest(self) -> Self::Rest;
}

/// The two steps of a round about its deadlines, in the executor's context.
pub trait Serve<B: Binding> {
    /// Before the polls: mark each task whose deadline has come.
    fn dispatch(&mut self);
    /// After them: have the comparator hold the earliest deadline.
    fn settle(&mut self) -> Next;
    /// The earliest deadline, which the comparator holds; none where no task waits for a time.
    fn until(&self) -> Option<Count>;
    /// The hart's interrupts are masked, and no task is ready: wait by `wait` until an enabled line pends. `_works` says whether a task
    /// was woken since.
    #[inline(always)]
    fn idle(&mut self, _works: impl Fn() -> bool, wait: impl FnOnce()) {
        wait();
    }
}

impl<B: Binding, const SWI: u8> WaitsBy<B, SWI> for NoWaits {
    type Served<'r> = NoWaits;
    type Rest = ();
    fn serve<'r>(&'r mut self, _: &'r OnHart<SWI>) -> NoWaits {
        NoWaits
    }
    fn rest(self) {}
}

impl<B: Binding> Serve<B> for NoWaits {
    fn dispatch(&mut self) {}
    fn until(&self) -> Option<Count> {
        None
    }
    fn settle(&mut self) -> Next {
        Next::Sleep
    }
}

impl<B: Binding, const SWI: u8, A> WaitsBy<B, SWI> for Own<'_, B, SWI, A>
where
    A: Entry<Part: RowAlarm<B, SWI>, Byte: LineByte<SWI>>,
{
    type Served<'r>
        = Served<'r, B, SWI, A>
    where
        Self: 'r;
    type Rest = HartAlarm<B, SWI, A>;

    /// The comparator holds none here: so the timer's start leaves it, and so each run.
    #[inline]
    fn serve<'r>(&'r mut self, hart: &'r OnHart<SWI>) -> Served<'r, B, SWI, A> {
        self.waits.clear();
        let HartAlarm {
            clock,
            line,
            target,
        } = &mut self.alarm;
        Served {
            _line: line.open(hart),
            target: Target {
                target,
                clock: *clock,
            },
            clock: *clock,
            waits: self.waits,
            held: Held::Far,
        }
    }
    fn rest(self) -> Self::Rest {
        self.alarm
    }
}

/// [`Own`] while its executor runs. The line is closed first at its end, then the
/// comparator holds none.
pub struct Served<'r, B: Binding, const SWI: u8, A>
where
    A: Entry<Part: RowAlarm<B, SWI>, Byte: LineByte<SWI>>,
{
    _line: Open<'r, A, SWI>,
    target: Target<'r, B, TargetOf<B, SWI, A>>,
    waits: &'r Waits,
    clock: SystemClock<B>,
    held: Held,
}

/// A comparator's target while an executor loads it. Its end leaves one that stands for none.
struct Target<'r, B: Binding, T: AlarmTarget> {
    target: &'r mut T,
    clock: SystemClock<B>,
}

impl<B: Binding, T: AlarmTarget> Drop for Target<'_, B, T> {
    fn drop(&mut self) {
        silence(self.target, self.clock.latch());
    }
}

/// `at` as a record has it: the time that the counter had counted then.
#[cfg(oer_trace)]
fn counted<B: Counts>(
    at: oer_ip_espressif_systimer_access_order::Count,
) -> oer_portable_time_values::Duration {
    use oer_ip_espressif_systimer_access_order::CounterLatch;
    <B::Counter as CounterLatch>::RATE.counted(at)
}

#[cfg(oer_trace)]
use crate::observation::timer::Told;

macro_rules! observed {
    ($at:expr, $told:expr) => {
        #[cfg(oer_trace)]
        crate::observation::timer::emit(
            &B::observer(),
            const { SoftwareInterrupt::constant::<SWI>() },
            counted::<B>($at),
            $told,
        );
    };
}

impl<B: Binding, const SWI: u8, A> Serve<B> for Served<'_, B, SWI, A>
where
    A: Entry<Part: RowAlarm<B, SWI>, Byte: LineByte<SWI>>,
{
    fn dispatch(&mut self) {
        let executor = const { SoftwareInterrupt::constant::<SWI>() };
        // ORDERING: AcqRel, stronger than it needs: the flag carries only itself; the
        // deadlines are this context's own.
        let came = executor.at(&CAME).swap(false, Ordering::AcqRel);
        if came {
            self.held.came();
        }
        let start = self.clock.count();
        observed!(start, Told::Dispatch { came });
        self.waits.take_due(start, |index| mark(executor, index));
        observed!(self.clock.count(), Told::Dispatched);
    }

    fn settle(&mut self) -> Next {
        #[cfg(oer_trace)]
        let start = self.clock.count();
        let settled = self
            .held
            .settle(self.waits, self.target.target, self.clock.latch());
        #[cfg(oer_trace)]
        match settled {
            Settled::Kept => {}
            Settled::Silenced => {
                observed!(start, Told::Stop);
            }
            Settled::Loaded(at, _) => {
                observed!(start, Told::Arm(counted::<B>(at)));
                observed!(self.clock.count(), Told::Armed);
            }
        }
        if Settled::sleeps(settled) {
            Next::Sleep
        } else {
            Next::Again
        }
    }

    fn until(&self) -> Option<Count> {
        self.waits.earliest()
    }
}
