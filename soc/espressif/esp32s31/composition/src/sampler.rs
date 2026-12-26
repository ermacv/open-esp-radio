//! A sampler of the program counter on a TIMG1 timer, for an image that takes
//! it: T0 for hart 0, T1 for hart 1.
//!
//! The image binds the timer's interrupt above every level it wants to see. A
//! session runs from [`Sampler::start`] until the tick after
//! [`Sampler::stop`], and [`Sampler::ended`] gives its account; outside it
//! the timer is stopped, and nothing enters the handler.
//!
//! The schedule is absolute: tick `k` is due `(k + 1) * period` after the
//! start on the timer's own counter, which runs on from zero without
//! reloads. Each tick moves the alarm one period on, so the handler's
//! latency never shifts later ticks. Ticks that fall into a stretch with the
//! hart's interrupts masked fire where it opens, one after another: a masked
//! stretch is counted by its length, at the code that ended it.
//!
//! What crosses between the handler and the task is a datum in a queue:
//!
//! - the **session**, which is the timer's program with the schedule and the
//!   account: to the handler at the start, and back at its end. There is one,
//!   and a queue of one holds it;
//! - the **stop**, which names its session and which the handler finds at its
//!   next tick;
//! - the **samples**, of which the task takes what waits. The handler wakes it
//!   at the [`BATCH`]th that waits and at the session's end, and at no other
//!   tick: a wake is dearer than a tick. One that finds the
//!   queue full is left out and counted: it is not left out at random, as a
//!   full queue means a busy hart, so an account with many missed gives no
//!   shares.

use oer_portable_machine_riscv::clic::HartLevel;
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSender, AffineSpscTrySendError,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

/// The time between two ticks, within what a sampler runs at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Period(Duration);

/// A period no session runs at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeriodRefused;

impl Period {
    /// The shortest: the handler's own run stays a small part of it.
    pub const LEAST: Duration = Duration::from_micros(50);
    /// The longest: a stop waits for a tick.
    pub const MOST: Duration = Duration::from_millis(100);

    /// `period`, from [`Self::LEAST`] to [`Self::MOST`].
    ///
    /// # Errors
    ///
    /// It lies outside.
    pub const fn new(period: Duration) -> Result<Self, PeriodRefused> {
        if period.is_shorter_than(Self::LEAST) || Self::MOST.is_shorter_than(period) {
            return Err(PeriodRefused);
        }
        Ok(Self(period))
    }

    /// The time between two ticks.
    pub const fn duration(self) -> Duration {
        self.0
    }
}

/// The timer a session runs on.
pub trait Alarm {
    /// Start the counter from zero with its first alarm at `target`.
    ///
    /// # Errors
    ///
    /// The timer takes no such target.
    fn start(&mut self, target: Duration) -> Result<(), TargetRefused>;
    /// Move the alarm to `target` on the running counter.
    ///
    /// # Errors
    ///
    /// The timer takes no such target.
    fn alarm_at(&mut self, target: Duration) -> Result<(), TargetRefused>;
    /// Stop the timer.
    fn disarm(&mut self);
    /// `body` with the hart's interrupts masked.
    fn masked<R>(body: impl FnOnce() -> R) -> R;
}

/// The timer's counter does not reach the target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetRefused;

/// Where a tick interrupted the hart: three words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pc: u32,
    /// Zero for none: no code lies there.
    caller: u32,
    /// The tick above the level's octet.
    mark: u32,
}

/// How many samples wait as the task is woken for them.
pub const BATCH: usize = 32;

/// The number of a tick in its session. A session ends with the last.
type TickNumber = U32<24>;

impl Sample {
    const fn new(tick: TickNumber, at: Interrupted) -> Self {
        Self {
            pc: at.pc,
            caller: match at.caller {
                Some(caller) => caller,
                None => 0,
            },
            mark: tick.place::<8>(at.level.byte() as u32),
        }
    }

    /// The tick, from the session's first.
    pub const fn tick(self) -> u32 {
        TickNumber::field::<8>(self.mark).get()
    }

    /// The interrupted instruction's address.
    pub const fn pc(self) -> u32 {
        self.pc
    }

    /// The interrupted return address register, which names the caller of a
    /// function that calls nothing; none in an image without the class
    /// `profile`.
    pub const fn caller(self) -> Option<u32> {
        if self.caller == 0 {
            None
        } else {
            Some(self.caller)
        }
    }

    /// The interrupted code's level.
    pub const fn level(self) -> HartLevel {
        let [level, ..] = self.mark.to_le_bytes();
        HartLevel::of_byte(level)
    }
}

/// What a tick interrupted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interrupted {
    pub pc: u32,
    pub caller: Option<u32>,
    pub level: HartLevel,
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// It was stopped.
    Stopped,
    /// The ticks' numbers, or the timer's range, ended before the stop: what
    /// ran after has no samples.
    RanOut,
}

/// A session's account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Account {
    /// The ticks of its schedule that came.
    pub ticks: u32,
    /// Those whose sample found the queue full.
    pub missed: u32,
    pub end: End,
}

/// The timer's program with the schedule and the account.
pub struct Session<A> {
    alarm: A,
    number: SessionNumber,
    period: Period,
    /// The running tick's target.
    due: Duration,
    ticks: u32,
    missed: u32,
    end: End,
}

/// The number that tells a session from the ones before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SessionNumber(u32);

/// The stop of a session, by its number.
#[derive(Clone, Copy, Debug)]
struct Stop(SessionNumber);

/// The stops that can wait at once: one of a session that ran out by itself
/// as it was asked, which no tick has read, and one of the session after it.
/// Every tick reads all that wait.
const STOPS: usize = 2;

/// What the handler and the task hand over, for `N` samples.
pub struct Queues<A, const N: usize> {
    sessions: AffineSpscQueue<Session<A>, 1>,
    stops: AffineSpscQueue<Stop, STOPS>,
    ended: AffineSpscQueue<Session<A>, 1>,
    samples: AffineSpscQueue<Sample, N>,
}

/// What [`Queues::split`] gives.
pub type Ends<'q, A, const N: usize> = (Sampler<'q, A, N>, Idle<A>, Handler<'q, A, N>);

impl<A: Alarm, const N: usize> Queues<A, N> {
    pub const fn new() -> Self {
        const {
            if N < BATCH {
                panic!("the samples that wake the task find room");
            }
        }
        Self {
            sessions: AffineSpscQueue::new(),
            stops: AffineSpscQueue::new(),
            ended: AffineSpscQueue::new(),
            samples: AffineSpscQueue::new(),
        }
    }

    /// The task's sampler, the right to its first session on `alarm`, which
    /// stands still, and the handler.
    pub fn split(&mut self, alarm: A) -> Ends<'_, A, N> {
        let (sessions, started) = self.sessions.split();
        let (stops, stopped) = self.stops.split();
        let (ends, ended) = self.ended.split();
        let (sent, samples) = self.samples.split();
        (
            Sampler {
                sessions,
                stops,
                ended,
                samples,
            },
            Idle {
                alarm,
                number: SessionNumber(0),
            },
            Handler {
                running: Running::No,
                sessions: started,
                stops: stopped,
                ended: ends,
                samples: sent,
            },
        )
    }
}

impl<A: Alarm, const N: usize> Default for Queues<A, N> {
    fn default() -> Self {
        Self::new()
    }
}

enum Running<A> {
    No,
    Session(Session<A>),
}

/// Whether the task has a reason to look.
#[must_use = "the task is woken for what waits"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tells {
    Nothing,
    /// The [`BATCH`]th sample waits, or the session ended.
    Waits,
}

/// The interrupt handler's end.
pub struct Handler<'q, A, const N: usize> {
    running: Running<A>,
    sessions: AffineSpscReceiver<'q, Session<A>, 1>,
    stops: AffineSpscReceiver<'q, Stop, STOPS>,
    ended: AffineSpscSender<'q, Session<A>, 1>,
    samples: AffineSpscSender<'q, Sample, N>,
}

impl<A: Alarm, const N: usize> Handler<'_, A, N> {
    /// The timer's event, which interrupted the hart at `at`: send the due
    /// tick's sample and move the alarm on; or, when a stop waits, send none,
    /// stop the timer and hand the session back.
    pub fn tick(&mut self, at: Interrupted) -> Tells {
        if let (Running::No, Ok(session)) = (&self.running, self.sessions.try_receive()) {
            self.running = Running::Session(session);
        }
        let Running::Session(session) = &mut self.running else {
            return Tells::Nothing;
        };
        // One of an earlier session, which ran out as it was asked, is read
        // here and stops nothing.
        let mut asked = false;
        while let Ok(Stop(number)) = self.stops.try_receive() {
            asked |= number == session.number;
        }
        if !asked {
            if session.report(at, &self.samples).is_ok() {
                // The task cannot run beside its handler, so each count is met once.
                return match self.samples.len() {
                    BATCH => Tells::Waits,
                    _ => Tells::Nothing,
                };
            }
            session.end = End::RanOut;
        }
        session.alarm.disarm();
        // The handler gives its session away through `&mut self`. The end's place has
        // room for the one session there is; one it had not would stay here, stopped,
        // for the next tick.
        if let Running::Session(session) = core::mem::replace(&mut self.running, Running::No)
            && let Err(AffineSpscTrySendError(session)) = self.ended.try_send(session)
        {
            self.running = Running::Session(session);
        }
        Tells::Waits
    }
}

impl<A: Alarm> Session<A> {
    const fn new(alarm: A, number: SessionNumber, period: Period) -> Self {
        Self {
            alarm,
            number,
            period,
            due: period.duration(),
            ticks: 0,
            missed: 0,
            end: End::Stopped,
        }
    }

    const fn account(&self) -> Account {
        Account {
            ticks: self.ticks,
            missed: self.missed,
            end: self.end,
        }
    }

    /// Send the due tick's sample and move the alarm to the next one.
    ///
    /// # Errors
    ///
    /// There is no next one.
    fn report<const N: usize>(
        &mut self,
        at: Interrupted,
        samples: &AffineSpscSender<'_, Sample, N>,
    ) -> Result<(), TargetRefused> {
        let tick = TickNumber::new(self.ticks).map_err(|_| TargetRefused)?;
        self.ticks = self.ticks.saturating_add(1);
        if samples.try_send(Sample::new(tick, at)).is_err() {
            self.missed = self.missed.saturating_add(1);
        }
        self.due = self
            .due
            .checked_add(self.period.duration())
            .ok_or(TargetRefused)?;
        self.alarm.alarm_at(self.due)
    }
}

/// The timer while no session runs: the right to start one. A start takes it
/// and the session's end gives it back, so there is one session at a time.
#[must_use = "a session is started with it"]
pub struct Idle<A> {
    alarm: A,
    /// The next session's.
    number: SessionNumber,
}

/// A session that was started: the right to stop it once, and to its account.
#[must_use = "a session's account is asked for with it"]
#[derive(Debug)]
pub struct Runs {
    number: SessionNumber,
    stop: StopAsked,
}

/// Whether a session's stop was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopAsked {
    No,
    Yes,
}

/// The task's end.
pub struct Sampler<'q, A, const N: usize> {
    sessions: AffineSpscSender<'q, Session<A>, 1>,
    stops: AffineSpscSender<'q, Stop, STOPS>,
    ended: AffineSpscReceiver<'q, Session<A>, 1>,
    samples: AffineSpscReceiver<'q, Sample, N>,
}

impl<A: Alarm, const N: usize> Sampler<'_, A, N> {
    /// Start a session. Samples of an earlier one that still wait are let go.
    ///
    /// # Errors
    ///
    /// The timer takes no such period: the right to start comes back.
    pub fn start(&mut self, idle: Idle<A>, period: Period) -> Result<Runs, Idle<A>> {
        let Idle { alarm, number } = idle;
        while self.samples.try_receive().is_ok() {}
        let mut session = Session::new(alarm, number, period);
        // The first tick finds the session: no interrupt falls between the
        // timer's start and the queue.
        let refused = A::masked(|| match session.alarm.start(session.due) {
            // The right to start is one, so the last session was taken; one that
            // still lay there would refuse this one as the timer does.
            Ok(()) => match self.sessions.try_send(session) {
                Ok(()) => None,
                Err(AffineSpscTrySendError(session)) => Some(session),
            },
            Err(TargetRefused) => Some(session),
        });
        match refused {
            None => Ok(Runs {
                number,
                stop: StopAsked::No,
            }),
            Some(mut session) => {
                session.alarm.disarm();
                Err(Idle {
                    alarm: session.alarm,
                    number,
                })
            }
        }
    }

    /// How many samples wait.
    pub fn waits(&self) -> usize {
        self.samples.len()
    }

    /// Whether [`BATCH`] samples wait or a session ended, which the handler wakes the task for.
    pub fn is_due(&self) -> bool {
        self.samples.len() >= BATCH || !self.ended.is_empty()
    }

    /// The next sample that waits.
    pub fn sample(&self) -> Option<Sample> {
        self.samples.try_receive().ok()
    }

    /// Ask a session to stop: the handler finds it at the next tick, a period
    /// away at most. One that ran out by itself, or does so now, leaves the
    /// stop to a tick of the next session, whose it is not. Asked again, it
    /// sends nothing, unless the first found no room: a tick reads all that wait.
    pub fn stop(&mut self, runs: Runs) -> Runs {
        let stop = match runs.stop {
            StopAsked::Yes => StopAsked::Yes,
            StopAsked::No => match self.stops.try_send(Stop(runs.number)) {
                Ok(()) => StopAsked::Yes,
                Err(AffineSpscTrySendError(Stop(_))) => StopAsked::No,
            },
        };
        Runs { stop, ..runs }
    }

    /// The account of a session that ended, with the right to start the next.
    /// The samples that wait stay for [`Self::sample`].
    ///
    /// # Errors
    ///
    /// It runs still.
    pub fn ended(&mut self, runs: Runs) -> Result<(Account, Idle<A>), Runs> {
        let Ok(session) = self.ended.try_receive() else {
            return Err(runs);
        };
        let account = session.account();
        let idle = Idle {
            alarm: session.alarm,
            number: SessionNumber(session.number.0.wrapping_add(1)),
        };
        Ok((account, idle))
    }
}

#[cfg(target_arch = "riscv32")]
pub use chip::{Due, Opened, SamplerTimer, Signal, Storage, Timer, Timer0, Timer1};

#[cfg(target_arch = "riscv32")]
mod chip {
    use super::{Alarm, Handler, Idle, Interrupted, Queues, Sampler, TargetRefused, Tells};
    use crate::Esp32s31;
    use oer_portable_machine_riscv::OnHart;
    use oer_portable_memory_placement::ClaimCell;
    use oer_portable_time_values::Duration;
    use oer_soc_espressif_esp32s31_hal::peripherals::timg1_alarm::{
        Timg1AlarmInterrupt, Timg1AlarmParts, Timg1AlarmProgram, Timg1Timer1Interrupt,
        Timg1Timer1Parts, Timg1Timer1Program,
    };
    use oer_soc_espressif_family_interrupt_table::{
        Controller, Entry, InterruptSource, InterruptSources, Leaves, LineByte, Router, Table,
        signal::{FromHandler, IrqSignal, SignalExecutor},
    };
    use oer_soc_espressif_family_platform_executor::Executor;
    use static_cell::ConstStaticCell;

    /// The timer a sampler ticks on: its parts, program and interrupt part.
    pub trait SamplerTimer: 'static {
        type Parts;
        type Program: 'static;
        type Interrupt: InterruptSources + Send + 'static;
        /// The executor of the hart that it samples, on which the task that takes the samples
        /// runs.
        type Executor: SignalExecutor;
        /// The program and interrupt parts, the timer stopped and a stale
        /// event discarded.
        fn quiet(parts: Self::Parts) -> (Self::Program, Self::Interrupt);
        fn arm_after(program: &mut Self::Program, target: Duration) -> Result<(), TargetRefused>;
        fn alarm_at(program: &mut Self::Program, target: Duration) -> Result<(), TargetRefused>;
        fn disarm(program: &mut Self::Program);
        /// Acknowledge the handler's event; whether it was pending.
        fn acknowledge(interrupt: &mut Self::Interrupt) -> bool;
    }

    /// TIMG1 T0: hart 0's sampler.
    pub enum Timer0 {}

    impl SamplerTimer for Timer0 {
        type Parts = Timg1AlarmParts;
        type Program = Timg1AlarmProgram;
        type Interrupt = Timg1AlarmInterrupt;
        type Executor = Executor<Esp32s31, 0>;
        fn quiet(parts: Timg1AlarmParts) -> (Timg1AlarmProgram, Timg1AlarmInterrupt) {
            let Timg1AlarmParts {
                mut program,
                mut interrupt,
            } = parts;
            program.disarm();
            let _stale = interrupt.acknowledge();
            (program, interrupt)
        }
        fn arm_after(
            program: &mut Timg1AlarmProgram,
            target: Duration,
        ) -> Result<(), TargetRefused> {
            program.arm_after(target).map_err(|_| TargetRefused)
        }
        fn alarm_at(
            program: &mut Timg1AlarmProgram,
            target: Duration,
        ) -> Result<(), TargetRefused> {
            program.alarm_at(target).map_err(|_| TargetRefused)
        }
        fn disarm(program: &mut Timg1AlarmProgram) {
            program.disarm();
        }
        fn acknowledge(interrupt: &mut Timg1AlarmInterrupt) -> bool {
            interrupt.acknowledge().pending
        }
    }

    /// TIMG1 T1: hart 1's sampler. Its enable lane is T0's program
    /// owner's to open ([`Timg1AlarmProgram::open_timer1`]).
    pub enum Timer1 {}

    impl SamplerTimer for Timer1 {
        type Parts = Timg1Timer1Parts;
        type Program = Timg1Timer1Program;
        type Interrupt = Timg1Timer1Interrupt;
        type Executor = Executor<Esp32s31, 1>;
        fn quiet(parts: Timg1Timer1Parts) -> (Timg1Timer1Program, Timg1Timer1Interrupt) {
            let Timg1Timer1Parts {
                mut program,
                mut interrupt,
            } = parts;
            program.disarm();
            interrupt.acknowledge();
            (program, interrupt)
        }
        fn arm_after(
            program: &mut Timg1Timer1Program,
            target: Duration,
        ) -> Result<(), TargetRefused> {
            program.arm_after(target).map_err(|_| TargetRefused)
        }
        fn alarm_at(
            program: &mut Timg1Timer1Program,
            target: Duration,
        ) -> Result<(), TargetRefused> {
            program.alarm_at(target).map_err(|_| TargetRefused)
        }
        fn disarm(program: &mut Timg1Timer1Program) {
            program.disarm();
        }
        fn acknowledge(interrupt: &mut Timg1Timer1Interrupt) -> bool {
            // T1's line asserts only for its pending alarm: the entry is
            // the observation.
            interrupt.acknowledge();
            true
        }
    }

    /// The timer's program part, its line open.
    pub struct Timer<T: SamplerTimer = Timer0> {
        program: T::Program,
    }

    impl<T: SamplerTimer> Alarm for Timer<T> {
        fn start(&mut self, target: Duration) -> Result<(), TargetRefused> {
            T::arm_after(&mut self.program, target)
        }

        fn alarm_at(&mut self, target: Duration) -> Result<(), TargetRefused> {
            T::alarm_at(&mut self.program, target)
        }

        fn disarm(&mut self) {
            T::disarm(&mut self.program);
        }

        fn masked<R>(body: impl FnOnce() -> R) -> R {
            oer_portable_machine_riscv::interrupt_free(body)
        }
    }

    oer_portable_values_bounded::members! {
        /// The one fact of the sampler's signal.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Due {
            /// Samples wait or a session ended ([`Sampler::is_due`]).
            Waits,
        }
    }

    /// The signal of a sampler on `T`, which its handler raises.
    pub type Signal<T> = IrqSignal<<T as SamplerTimer>::Executor, Due>;

    /// What [`Storage::init`] gives: the sampler, the right to its first
    /// session, and the signal that tells its task to look.
    pub type Opened<T, const N: usize> = (
        Sampler<'static, Timer<T>, N>,
        Idle<Timer<T>>,
        &'static Signal<T>,
    );

    type ChipHandler<T, const N: usize> = Handler<'static, Timer<T>, N>;

    /// The sampler's storage, for `N` samples of three words: place it once in
    /// the image's critical data, as the handler reaches it. `T` is the timer
    /// it ticks on.
    pub struct Storage<const N: usize, T: SamplerTimer = Timer0> {
        queues: ConstStaticCell<Queues<Timer<T>, N>>,
        handler: ClaimCell<ChipHandler<T, N>>,
        signal: Signal<T>,
    }

    impl<const N: usize, T: SamplerTimer> Storage<N, T> {
        /// Its handler is the entry `I`, and the executor's wake entry is `W`.
        pub const fn new<I, W>() -> Self
        where
            I: Entry<Part = T::Interrupt>,
            W: Entry,
            W::Part: InterruptSource,
        {
            Self {
                queues: ConstStaticCell::new(Queues::new()),
                handler: ClaimCell::new(),
                signal: IrqSignal::new::<FromHandler<I>, W>(),
            }
        }

        /// Stop the timer, discard a stale event and bind the handler on
        /// `router`'s hart, its line open for the program's life. `None` when the
        /// storage was initialized before.
        pub fn init<I, const H: u8, C: Controller, Tb: Table>(
            &'static self,
            parts: T::Parts,
            hart: &OnHart<H>,
            router: &Router<C, H, Tb>,
            token: I,
        ) -> Option<Opened<T, N>>
        where
            C::Byte: LineByte<H>,
            I: Entry<Part = T::Interrupt, Table = Tb, Byte = C::Byte>,
        {
            let (program, interrupt) = T::quiet(parts);
            let queues = self.queues.try_take()?;
            router.bind(token, interrupt).open_for_good(hart);
            // The timer stands still: no tick comes before a session.
            let (sampler, idle, handler) = queues.split(Timer { program });
            if self.handler.install(handler).is_err() {
                return None;
            }
            Some((sampler, idle, &self.signal))
        }

        /// The interrupt: the image's table entry calls it with its part.
        pub fn interrupt(&'static self, part: &mut T::Interrupt) -> Leaves {
            // SOURCE: RISC-V CLIC specification 3f8ee744, "mcause" (`mpil`
            // in bits 23:16), and the staged entry (`vectors.s`), which
            // restores `mepc` and `mcause` only on exit: with no level
            // above this one bound, nothing traps in between.
            let at = Interrupted {
                pc: oer_portable_machine_riscv::read_mepc() as u32,
                // The entry of this handler, at the hart's highest bound
                // level, recorded the interrupted `ra` last.
                #[cfg(oer_profile)]
                caller: oer_soc_espressif_family_platform_runtime::stacks::interrupted_ra(),
                #[cfg(not(oer_profile))]
                caller: None,
                level: oer_portable_machine_riscv::clic::mpil(
                    oer_portable_machine_riscv::read_mcause(),
                ),
            };
            if T::acknowledge(part) {
                // Before the handler is installed no session runs.
                self.handler.visit(|handler| {
                    if handler.tick(at) == Tells::Waits {
                        self.signal.raise(Due::Waits.set());
                    }
                });
            }
            Leaves::Over
        }
    }
}

#[cfg(test)]
mod tests;
