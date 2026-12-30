//! A sampler of the program counter on TIMG1 T0, for an image that takes it.
//!
//! A tick interrupts hart 0 and tells where. Of hart 1, in an image that runs
//! it, it tells the program counter alone, which the bus monitor shows
//! ([`Hart1Counter`](crate::secondary::Hart1Counter)): that hart is not
//! disturbed, and its code with interrupts masked is seen as any other. What
//! level it is at and who called stays unknown.
//!
//! The image binds the timer's interrupt above every level it wants to see. The
//! timer belongs to the handler for the program's life, and the task has the
//! handler's line. A session runs from [`Idle::start`] until the tick after
//! [`Runs::stop`], and the sampler's next look gives its account; outside it the
//! line is closed, and nothing enters the handler.
//!
//! **The line is the one switch between the two.** Between sessions an event of
//! the timer stands, which the handler left: it closed its own line under it
//! ([`Leaves::Stands`]). The start lays the session down and opens the line, so
//! the handler enters at once, finds the session and starts the schedule
//! (`HW_S31_TIMER_LANES_ENABLED_ONCE_20261227`). A
//! sampler that is let go closes the line, whatever its session.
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
//! - the **session** to the handler at the start, and its account back at its
//!   end. There is one, and a queue of one holds it;
//! - the **stop**, which names its session and which the handler finds at its
//!   next tick;
//! - the **samples**, of which the task takes what waits. The handler wakes it
//!   at the [`BATCH`]th that waits and at the session's end, and at no other
//!   tick: a wake is dearer than a tick. One that finds the
//!   queue full is left out and counted: it is not left out at random, as a
//!   full queue means a busy hart, so an account with many missed gives no
//!   shares.

use oer_portable_machine_riscv::clic::HartLevel;
use oer_portable_memory_hand_over::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::Target;
use oer_soc_espressif_family_interrupt_table::Leaves;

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

    /// Where a session's first tick lies on the timer's counter.
    const fn first(self) -> Target {
        Target::after_start(self.0)
    }
}

/// The timer the sessions run on, the handler's.
pub trait Alarm {
    /// Start the counter from zero with its first alarm at `target`.
    fn start(&mut self, target: Target);
    /// Move the alarm to `target` on the running counter.
    fn move_to(&mut self, target: Target);
    /// Stop the counter. An event that came stands.
    fn stop(&mut self);
    /// Clear the event that entered the handler.
    fn acknowledge(&mut self);
}

/// The way to the handler, which the task opens and the handler's entry closes.
/// Its end closes it.
pub trait Way {
    /// Open it again.
    fn again(&self);
}

/// Where a tick found the harts: four words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pc: u32,
    /// Zero for none: no code lies there.
    caller: u32,
    /// As the caller's.
    beside: u32,
    /// The tick above the level's octet.
    mark: u32,
}

/// How many samples wait as the task is woken for them.
pub const BATCH: usize = 30;

/// The number of a tick in its session. A session ends with the last.
type TickNumber = U32<TICK_BITS>;
const TICK_BITS: u32 = 24;

impl Sample {
    const fn new(tick: TickNumber, at: Interrupted) -> Self {
        Self {
            pc: at.pc,
            caller: match at.caller {
                Some(caller) => caller,
                None => 0,
            },
            beside: match at.beside {
                Some(beside) => beside,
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

    /// Where hart 1 was; none in an image that has the sampler look at hart 0 alone.
    pub const fn beside(self) -> Option<u32> {
        if self.beside == 0 {
            None
        } else {
            Some(self.beside)
        }
    }

    /// The interrupted code's level.
    pub const fn level(self) -> HartLevel {
        let [level, ..] = self.mark.to_le_bytes();
        HartLevel::of_byte(level)
    }
}

/// What a tick interrupted, and what it saw beside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interrupted {
    pub pc: u32,
    pub caller: Option<u32>,
    pub level: HartLevel,
    /// Hart 1's program counter, if the tick looks at it.
    pub beside: Option<u32>,
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// It was stopped.
    Stopped,
    /// The ticks' numbers ended before the stop: what ran after has no samples.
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

/// A session, as the task asks for it.
#[derive(Clone, Copy, Debug)]
struct Asked {
    number: SessionNumber,
    period: Period,
}

/// A session that runs: its schedule and its account.
struct Session {
    asked: Asked,
    /// The running tick's target.
    due: Target,
    ticks: u32,
    missed: u32,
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
pub struct Queues<const N: usize> {
    sessions: AffineSpscQueue<Asked, 1>,
    stops: AffineSpscQueue<Stop, STOPS>,
    ended: AffineSpscQueue<Account, 1>,
    samples: AffineSpscQueue<Sample, N>,
}

impl<const N: usize> Queues<N> {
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

    /// The handler over `alarm`, whose first event it lays down: it stands until the way is
    /// open. And what the sampler is made of.
    pub fn split<A: Alarm>(&mut self, mut alarm: A) -> (Task<'_, N>, Handler<'_, A, N>) {
        let (sessions, started) = self.sessions.split();
        let (stops, stopped) = self.stops.split();
        let (ends, ended) = self.ended.split();
        let (sent, samples) = self.samples.split();
        alarm.start(Target::after_start(Period::LEAST));
        (
            Task {
                sessions,
                stops,
                ended,
                samples,
            },
            Handler {
                alarm,
                running: Running::No,
                sessions: started,
                stops: stopped,
                ended: ends,
                samples: sent,
            },
        )
    }
}

impl<const N: usize> Default for Queues<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The task's ends of the queues.
#[must_use = "a sampler is made of it"]
pub struct Task<'q, const N: usize> {
    sessions: AffineSpscSender<'q, Asked, 1>,
    stops: AffineSpscSender<'q, Stop, STOPS>,
    ended: AffineSpscReceiver<'q, Account, 1>,
    samples: AffineSpscReceiver<'q, Sample, N>,
}

impl<'q, const N: usize> Task<'q, N> {
    /// The sampler, whose handler `way` leads to: installed by now.
    pub const fn sampler<W: Way>(self, way: W) -> Sampler<'q, W, N> {
        Sampler {
            way,
            task: self,
            state: State::Idle(SessionNumber(0)),
        }
    }
}

enum Running {
    No,
    Session(Session),
}

/// Whether the task has a reason to look.
#[must_use = "the task is woken for what waits"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tells {
    Nothing,
    /// The [`BATCH`]th sample waits, or the session ended.
    Waits,
}

/// What an entry comes to: what it leaves of its event, and what the task is told.
#[must_use = "the entry closes its line under what stands"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entered {
    pub leaves: Leaves,
    pub tells: Tells,
}

/// The interrupt handler's end, with the timer.
pub struct Handler<'q, A, const N: usize> {
    alarm: A,
    running: Running,
    sessions: AffineSpscReceiver<'q, Asked, 1>,
    stops: AffineSpscReceiver<'q, Stop, STOPS>,
    ended: AffineSpscSender<'q, Account, 1>,
    samples: AffineSpscSender<'q, Sample, N>,
}

impl<A: Alarm, const N: usize> Handler<'_, A, N> {
    /// The timer's event, which interrupted the hart at `at`. A tick of a session: send its
    /// sample and move the alarm on; or, when a stop waits or it was the last, end the session
    /// and let the event stand. Without a session: start the one that waits, or let the event
    /// stand.
    pub fn enter(&mut self, at: Interrupted) -> Entered {
        let Running::Session(session) = &mut self.running else {
            let Ok(asked) = self.sessions.try_receive() else {
                return Entered {
                    leaves: Leaves::Stands,
                    tells: Tells::Nothing,
                };
            };
            self.alarm.acknowledge();
            self.alarm.start(asked.period.first());
            self.running = Running::Session(Session::new(asked));
            return Entered {
                leaves: Leaves::Over,
                tells: Tells::Nothing,
            };
        };
        // One of an earlier session, which ran out as it was asked, is read
        // here and stops nothing.
        let mut asked = false;
        while let Ok(Stop(number)) = self.stops.try_receive() {
            asked |= number == session.asked.number;
        }
        let end = match TickNumber::new(session.ticks) {
            Ok(tick) if !asked => {
                self.alarm.acknowledge();
                self.alarm.move_to(session.tick(tick, at, &self.samples));
                return Entered {
                    leaves: Leaves::Over,
                    // The task cannot run beside its handler, so each count is met once.
                    tells: match self.samples.len() {
                        BATCH => Tells::Waits,
                        _ => Tells::Nothing,
                    },
                };
            }
            Ok(_) => End::Stopped,
            Err(_) => End::RanOut,
        };
        self.alarm.stop();
        let account = session.account(end);
        // The next session is asked for behind this one's account, so its place is free: a
        // refusal would leave the session as it is, and its event with it.
        if self.ended.try_send(account).is_ok() {
            self.running = Running::No;
        }
        Entered {
            leaves: Leaves::Stands,
            tells: Tells::Waits,
        }
    }
}

impl Session {
    const fn new(asked: Asked) -> Self {
        Self {
            due: asked.period.first(),
            asked,
            ticks: 0,
            missed: 0,
        }
    }

    const fn account(&self, end: End) -> Account {
        Account {
            ticks: self.ticks,
            missed: self.missed,
            end,
        }
    }

    /// Send the sample of the due `tick`: the target of the next one.
    fn tick<const N: usize>(
        &mut self,
        tick: TickNumber,
        at: Interrupted,
        samples: &AffineSpscSender<'_, Sample, N>,
    ) -> Target {
        self.ticks = self.ticks.saturating_add(1);
        if samples.try_send(Sample::new(tick, at)).is_err() {
            self.missed = self.missed.saturating_add(1);
        }
        self.due = self.due.later(self.asked.period.duration());
        self.due
    }
}

/// Whether a session's stop was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopAsked {
    No,
    Yes,
}

/// How the sampler stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    /// With the number of the next session.
    Idle(SessionNumber),
    Runs {
        number: SessionNumber,
        stop: StopAsked,
    },
}

/// The task's end: the sampler, with the way to its handler. Let go, it closes the way,
/// whatever its session.
pub struct Sampler<'q, W: Way, const N: usize> {
    way: W,
    task: Task<'q, N>,
    state: State,
}

/// The sampler as it stands.
pub enum Stands<'s, 'q, W: Way, const N: usize> {
    Idle(Idle<'s, 'q, W, N>),
    Runs(Runs<'s, 'q, W, N>),
    /// A session ended since the last look: its account, told once. The samples that wait stay
    /// for [`Sampler::sample`].
    Ended(Account),
}

/// The sampler while no session runs.
pub struct Idle<'s, 'q, W: Way, const N: usize> {
    sampler: &'s mut Sampler<'q, W, N>,
    number: SessionNumber,
}

/// The sampler while a session runs.
pub struct Runs<'s, 'q, W: Way, const N: usize> {
    sampler: &'s mut Sampler<'q, W, N>,
    number: SessionNumber,
}

impl<W: Way, const N: usize> Idle<'_, '_, W, N> {
    /// Start a session. Samples of an earlier one that still wait are let go.
    pub fn start(self, period: Period) {
        let Self { sampler, number } = self;
        while sampler.task.samples.try_receive().is_ok() {}
        // Its place is free: the last session was taken from it before it ended.
        if sampler
            .task
            .sessions
            .try_send(Asked { number, period })
            .is_ok()
        {
            sampler.state = State::Runs {
                number,
                stop: StopAsked::No,
            };
            sampler.way.again();
        }
    }
}

impl<W: Way, const N: usize> Runs<'_, '_, W, N> {
    /// Ask the session to stop: the handler finds it at the next tick, a period
    /// away at most. One that ran out by itself, or does so now, leaves the
    /// stop to a tick of the next session, whose it is not. Asked again, it
    /// sends nothing, unless the first found no room: a tick reads all that wait.
    pub fn stop(self) {
        let Self { sampler, number } = self;
        let State::Runs { stop, .. } = &mut sampler.state else {
            return;
        };
        if *stop == StopAsked::No && sampler.task.stops.try_send(Stop(number)).is_ok() {
            *stop = StopAsked::Yes;
        }
    }
}

impl<'q, W: Way, const N: usize> Sampler<'q, W, N> {
    /// How it stands.
    pub fn stands(&mut self) -> Stands<'_, 'q, W, N> {
        match self.state {
            State::Idle(number) => Stands::Idle(Idle {
                sampler: self,
                number,
            }),
            State::Runs { number, .. } => match self.task.ended.try_receive() {
                Ok(account) => {
                    self.state = State::Idle(SessionNumber(number.0.wrapping_add(1)));
                    Stands::Ended(account)
                }
                Err(_) => Stands::Runs(Runs {
                    sampler: self,
                    number,
                }),
            },
        }
    }

    /// How many samples wait.
    pub fn waits(&self) -> usize {
        self.task.samples.len()
    }

    /// Whether [`BATCH`] samples wait or a session ended, which the handler wakes the task for.
    pub fn is_due(&self) -> bool {
        self.task.samples.len() >= BATCH || !self.task.ended.is_empty()
    }

    /// The next sample that waits.
    pub fn sample(&self) -> Option<Sample> {
        self.task.samples.try_receive().ok()
    }
}

#[cfg(target_arch = "riscv32")]
pub use chip::{Due, Harts, Memory, Opened, OwnLine, Rest, SamplerPart, Signal, Timer, signal};

#[cfg(target_arch = "riscv32")]
mod chip {
    use core::mem::MaybeUninit;

    use super::{
        Alarm, Entered, Handler, Interrupted, Period, Queues, Sampler, TICK_BITS, Target, Task,
        Tells, Way,
    };
    use crate::{Esp32s31, secondary::Hart1Counter};
    use oer_portable_machine_riscv::OnHart;
    use oer_soc_espressif_esp32s31_hal::{
        peripherals::timer_group, peripherals::timer_group::AlarmInterrupt,
        peripherals::timer_group::AlarmOn, peripherals::timer_group::AlarmParts,
        peripherals::timer_group::Group1,
    };
    use oer_soc_espressif_family_interrupt_table::{
        Entry, InterruptSource, Leaves, Line, LineByte, Open, SourceNumber,
        signal::{FromHandler, IrqSignal},
    };
    use oer_soc_espressif_family_platform_executor::Executor;

    // The last tick's target is one the timer holds, so none is clamped.
    const _: () = {
        let ticks = 1_u64 << TICK_BITS;
        match Period::MOST.as_micros().checked_mul(ticks.wrapping_add(1)) {
            Some(last) if last <= Target::LONGEST.as_micros() => {}
            _ => panic!("a session's last tick lies within the timer's range"),
        }
    };

    /// TIMG1 T0, on.
    pub struct Timer {
        alarm: AlarmOn<'static, Group1>,
    }

    impl Alarm for Timer {
        fn start(&mut self, target: Target) {
            self.alarm.start(target);
        }

        fn move_to(&mut self, target: Target) {
            self.alarm.move_to(target);
        }

        fn stop(&mut self) {
            self.alarm.disarm();
        }

        fn acknowledge(&mut self) {
            self.alarm.acknowledge();
        }
    }

    /// The handler's line, open but while the handler's entry closed it.
    pub struct OwnLine<'l, I: Entry<Byte: LineByte<0>>>(Open<'l, I, 0>);

    impl<I: Entry<Byte: LineByte<0>>> Way for OwnLine<'_, I> {
        fn again(&self) {
            self.0.again();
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

    /// The signal of the sampler, which its handler raises for a task of hart 0.
    pub type Signal = IrqSignal<Executor<Esp32s31, 0>, Due>;

    /// The signal, whose raiser is the entry `I`, and the executor's wake entry is `W`.
    pub const fn signal<const N: usize, I, W>() -> Signal
    where
        I: Entry<Part = SamplerPart<N>>,
        W: Entry,
        W::Part: InterruptSource,
    {
        IrqSignal::new::<FromHandler<I>, W>()
    }

    /// What [`Rest::on`] gives: the sampler, and the signal that tells its task to look.
    pub type Opened<'l, I, const N: usize> = (Sampler<'static, OwnLine<'l, I>, N>, &'static Signal);

    /// The harts that a tick looks at.
    pub enum Harts {
        /// Hart 0, which the tick interrupts.
        Own,
        /// Hart 1 beside it, by its counter.
        Both(Hart1Counter),
    }

    /// What the interrupt works on.
    struct Ticks<const N: usize> {
        handler: Handler<'static, Timer, N>,
        harts: Harts,
        signal: &'static Signal,
    }

    /// The sampler's memory, for `N` samples of four words: its place lies in the image's
    /// critical data, as the handler reaches it.
    pub struct Memory<const N: usize> {
        queues: Queues<N>,
        /// The timer, off.
        timer: MaybeUninit<timer_group::Alarm<Group1>>,
        ticks: MaybeUninit<Ticks<N>>,
    }

    impl<const N: usize> Memory<N> {
        pub const fn new() -> Self {
            Self {
                queues: Queues::new(),
                timer: MaybeUninit::uninit(),
                ticks: MaybeUninit::uninit(),
            }
        }

        /// Switch the timer on, whose ticks look at `harts` and tell the task by `signal`: the
        /// sampler at rest, and the part of its handler's entry.
        pub fn split(
            &'static mut self,
            parts: AlarmParts<Group1>,
            harts: Harts,
            signal: &'static Signal,
        ) -> (Rest<N>, SamplerPart<N>) {
            let Self {
                queues,
                timer,
                ticks,
            } = self;
            let (task, handler) = queues.split(Timer {
                alarm: timer.write(parts.alarm).on(),
            });
            let ticks = ticks.write(Ticks {
                handler,
                harts,
                signal,
            });
            (
                Rest { task, signal },
                SamplerPart {
                    event: parts.interrupt,
                    ticks,
                },
            )
        }
    }

    impl<const N: usize> Default for Memory<N> {
        fn default() -> Self {
            Self::new()
        }
    }

    /// The sampler before its line is open.
    #[must_use = "the line of the bound handler makes a sampler of it"]
    pub struct Rest<const N: usize> {
        task: Task<'static, N>,
        signal: &'static Signal,
    }

    impl<const N: usize> Rest<N> {
        /// The sampler, for as long as it is lent the `line` that the bind of its handler gave.
        pub fn on<'l, I>(self, line: &'l mut Line<I>, hart: &'l OnHart<0>) -> Opened<'l, I, N>
        where
            I: Entry<Part = SamplerPart<N>, Byte: LineByte<0>>,
        {
            // The event that the split laid down enters, finds no session and stands.
            (self.task.sampler(OwnLine(line.open(hart))), self.signal)
        }
    }

    /// The part of the sampler's entry: its timer's event, and the handler where it lies.
    pub struct SamplerPart<const N: usize> {
        event: AlarmInterrupt<Group1>,
        ticks: &'static mut Ticks<N>,
    }

    impl<const N: usize> InterruptSource for SamplerPart<N> {
        const SOURCE: SourceNumber = AlarmInterrupt::<Group1>::SOURCE;
    }

    impl<const N: usize> SamplerPart<N> {
        /// The interrupt, by the image's table. An event that is none leaves the line open.
        pub fn enter(&mut self) -> Leaves {
            // SOURCE: RISC-V CLIC specification 3f8ee744, "mcause" (`mpil`
            // in bits 23:16), and the staged entry (`vectors.s`), which
            // restores `mepc` and `mcause` only on exit: with no level
            // above this one bound, nothing traps in between.
            let pc = oer_portable_machine_riscv::read_mepc() as u32;
            let level =
                oer_portable_machine_riscv::clic::mpil(oer_portable_machine_riscv::read_mcause());
            // The entry of this handler, at the hart's highest bound
            // level, recorded the interrupted `ra` last.
            #[cfg(oer_profile)]
            let caller = oer_soc_espressif_family_platform_runtime::stacks::interrupted_ra();
            #[cfg(not(oer_profile))]
            let caller = None;
            if !self.event.observe().came() {
                return Leaves::Over;
            }
            let Ticks {
                handler,
                harts,
                signal,
            } = &mut *self.ticks;
            let beside = match harts {
                Harts::Own => None,
                Harts::Both(counter) => Some(counter.now()),
            };
            let Entered { leaves, tells } = handler.enter(Interrupted {
                pc,
                caller,
                level,
                beside,
            });
            if tells == Tells::Waits {
                signal.raise(Due::Waits.set());
            }
            leaves
        }
    }
}

#[cfg(test)]
mod tests;
