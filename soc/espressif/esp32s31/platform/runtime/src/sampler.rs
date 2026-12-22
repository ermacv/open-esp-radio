//! A sampler of the program counter on a TIMG1 timer, for an image that takes
//! it: T0 for hart 0, T1 for hart 1.
//!
//! The image binds the timer's interrupt above every level it wants to see. A
//! session runs between [`Sampler::start`] and [`Sampler::stop`]; outside it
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
//! - the **stop**, which the handler finds at its next tick;
//! - the **samples**, of which the task takes what waits. One that finds the
//!   queue full is left out and counted: it is not left out at random, as a
//!   full queue means a busy hart, so an account with many missed gives no
//!   shares.

use oer_portable_bounded::bits::U32;
use oer_portable_hand_over::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use oer_portable_time::Duration;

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
        if period.as_micros() < Self::LEAST.as_micros()
            || period.as_micros() > Self::MOST.as_micros()
        {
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
            mark: tick.place::<8>(at.level as u32),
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

    /// The interrupted code's raw level.
    pub const fn level(self) -> u8 {
        let [level, ..] = self.mark.to_le_bytes();
        level
    }
}

/// What a tick interrupted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interrupted {
    pub pc: u32,
    pub caller: Option<u32>,
    pub level: u8,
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
    period: Period,
    /// The running tick's target.
    due: Duration,
    ticks: u32,
    missed: u32,
    end: End,
}

/// The stop of the session that runs.
#[derive(Clone, Copy, Debug)]
pub struct Stop;

/// What the handler and the task hand over, for `N` samples.
pub struct Queues<A, const N: usize> {
    sessions: AffineSpscQueue<Session<A>, 1>,
    stops: AffineSpscQueue<Stop, 1>,
    ended: AffineSpscQueue<Session<A>, 1>,
    samples: AffineSpscQueue<Sample, N>,
}

impl<A: Alarm, const N: usize> Queues<A, N> {
    pub const fn new() -> Self {
        Self {
            sessions: AffineSpscQueue::new(),
            stops: AffineSpscQueue::new(),
            ended: AffineSpscQueue::new(),
            samples: AffineSpscQueue::new(),
        }
    }

    /// The task's sampler on `alarm`, which stands still, and the handler.
    pub fn split(&mut self, alarm: A) -> (Sampler<'_, A, N>, Handler<'_, A, N>) {
        let (sessions, started) = self.sessions.split();
        let (stops, stopped) = self.stops.split();
        let (ends, ended) = self.ended.split();
        let (sent, samples) = self.samples.split();
        (
            Sampler {
                state: State::Idle(alarm),
                sessions,
                stops,
                ended,
                samples,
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

/// Lay `value` in a queue that has a cell for every value that can enter it:
/// there is one session, and one stop a session.
fn put<T>(queue: &AffineSpscSender<'_, T, 1>, value: T) {
    match queue.try_send(value) {
        Ok(()) | Err(_) => {}
    }
}

enum Running<A> {
    No,
    Session(Session<A>),
}

/// The interrupt handler's end.
pub struct Handler<'q, A, const N: usize> {
    running: Running<A>,
    sessions: AffineSpscReceiver<'q, Session<A>, 1>,
    stops: AffineSpscReceiver<'q, Stop, 1>,
    ended: AffineSpscSender<'q, Session<A>, 1>,
    samples: AffineSpscSender<'q, Sample, N>,
}

impl<A: Alarm, const N: usize> Handler<'_, A, N> {
    /// The timer's event, which interrupted the hart at `at`: send the due
    /// tick's sample and move the alarm on; or, when a stop waits, send none,
    /// stop the timer and hand the session back.
    pub fn tick(&mut self, at: Interrupted) {
        if let (Running::No, Ok(session)) = (&self.running, self.sessions.try_receive()) {
            // A stop that still waits was the last session's, which ended by
            // itself.
            while self.stops.try_receive().is_ok() {}
            self.running = Running::Session(session);
        }
        let Running::Session(session) = &mut self.running else {
            return;
        };
        if self.stops.try_receive().is_err() {
            if session.report(at, &self.samples).is_ok() {
                return;
            }
            session.end = End::RanOut;
        }
        session.alarm.disarm();
        if let Running::Session(session) = core::mem::replace(&mut self.running, Running::No) {
            put(&self.ended, session);
        }
    }
}

impl<A: Alarm> Session<A> {
    const fn new(alarm: A, period: Period) -> Self {
        Self {
            alarm,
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

/// Why a session did not start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartRefused {
    /// One runs.
    Running,
    /// The timer takes no such period.
    Target,
}

enum State<A> {
    Idle(A),
    Running(Period),
}

/// The task's end.
pub struct Sampler<'q, A, const N: usize> {
    state: State<A>,
    sessions: AffineSpscSender<'q, Session<A>, 1>,
    stops: AffineSpscSender<'q, Stop, 1>,
    ended: AffineSpscReceiver<'q, Session<A>, 1>,
    samples: AffineSpscReceiver<'q, Sample, N>,
}

impl<A: Alarm, const N: usize> Sampler<'_, A, N> {
    /// Start a session. Samples of an earlier one that still wait are let go.
    ///
    /// # Errors
    ///
    /// [`StartRefused`]; what was there stays.
    pub fn start(&mut self, period: Period) -> Result<(), StartRefused> {
        let alarm = match core::mem::replace(&mut self.state, State::Running(period)) {
            State::Idle(alarm) => alarm,
            running @ State::Running(_) => {
                self.state = running;
                return Err(StartRefused::Running);
            }
        };
        while self.samples.try_receive().is_ok() {}
        let mut session = Session::new(alarm, period);
        // The first tick finds the session: no interrupt falls between the
        // timer's start and the queue.
        let refused = A::masked(|| match session.alarm.start(session.due) {
            Ok(()) => {
                put(&self.sessions, session);
                None
            }
            Err(TargetRefused) => Some(session),
        });
        match refused {
            None => Ok(()),
            Some(mut session) => {
                session.alarm.disarm();
                self.state = State::Idle(session.alarm);
                Err(StartRefused::Target)
            }
        }
    }

    /// The next sample that waits.
    pub fn sample(&mut self) -> Option<Sample> {
        self.samples.try_receive().ok()
    }

    /// Stop the session that runs and take its account; `None` when none
    /// does. The samples that wait stay for [`Self::sample`].
    ///
    /// `period` waits out one of its session's: the handler hands the session
    /// back at its next tick, and while it has it the timer runs.
    pub async fn stop(&mut self, mut period: impl AsyncFnMut(Duration)) -> Option<Account> {
        let State::Running(of) = self.state else {
            return None;
        };
        // One that ran out by itself, or does so now, leaves the stop to the
        // next session's first tick, which lets it go.
        put(&self.stops, Stop);
        loop {
            if let Ok(session) = self.ended.try_receive() {
                let account = session.account();
                self.state = State::Idle(session.alarm);
                return Some(account);
            }
            period(of.duration()).await;
        }
    }
}

#[cfg(target_arch = "riscv32")]
pub use chip::{SamplerTimer, Storage, Timer, Timer0, Timer1};

#[cfg(target_arch = "riscv32")]
mod chip {
    use super::{Account, Alarm, Handler, Interrupted, Queues, Sampler, TargetRefused};
    use oer_portable_clock::Timer as _;
    use oer_portable_time::Duration;
    use oer_soc_espressif_esp32s31_hal::peripherals::timg1_alarm::{
        Timg1AlarmInterrupt, Timg1AlarmParts, Timg1AlarmProgram, Timg1Timer1Interrupt,
        Timg1Timer1Parts, Timg1Timer1Program,
    };
    use oer_soc_espressif_family_platform_interrupt_table::{
        Bound, Controller, Entry, EventAuthority, HandlerCell, InterruptSources, Router, Table,
    };
    use static_cell::StaticCell;

    /// The timer a sampler ticks on: its parts, program and interrupt part.
    pub trait SamplerTimer: 'static {
        type Parts;
        type Program: 'static;
        type Interrupt: InterruptSources + Send + 'static;
        /// The program and interrupt parts, the timer stopped and a stale
        /// event discarded.
        fn quiet(parts: Self::Parts) -> (Self::Program, Self::Interrupt);
        fn arm_after(
            program: &mut Self::Program,
            target: Duration,
            authority: &impl EventAuthority<Self::Interrupt>,
        ) -> Result<(), TargetRefused>;
        fn alarm_at(
            program: &mut Self::Program,
            target: Duration,
            authority: &impl EventAuthority<Self::Interrupt>,
        ) -> Result<(), TargetRefused>;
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
            authority: &impl EventAuthority<Timg1AlarmInterrupt>,
        ) -> Result<(), TargetRefused> {
            program
                .arm_after(target, authority)
                .map_err(|_| TargetRefused)
        }
        fn alarm_at(
            program: &mut Timg1AlarmProgram,
            target: Duration,
            authority: &impl EventAuthority<Timg1AlarmInterrupt>,
        ) -> Result<(), TargetRefused> {
            program
                .alarm_at(target, authority)
                .map_err(|_| TargetRefused)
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
            authority: &impl EventAuthority<Timg1Timer1Interrupt>,
        ) -> Result<(), TargetRefused> {
            program
                .arm_after(target, authority)
                .map_err(|_| TargetRefused)
        }
        fn alarm_at(
            program: &mut Timg1Timer1Program,
            target: Duration,
            authority: &impl EventAuthority<Timg1Timer1Interrupt>,
        ) -> Result<(), TargetRefused> {
            program
                .alarm_at(target, authority)
                .map_err(|_| TargetRefused)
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

    /// The timer's program part with the handler's binding.
    pub struct Timer<I: Entry<Part = T::Interrupt> + 'static, T: SamplerTimer = Timer0> {
        program: T::Program,
        bound: Bound<I>,
    }

    impl<I: Entry<Part = T::Interrupt> + 'static, T: SamplerTimer> Alarm for Timer<I, T> {
        fn start(&mut self, target: Duration) -> Result<(), TargetRefused> {
            T::arm_after(&mut self.program, target, &self.bound)
        }

        fn alarm_at(&mut self, target: Duration) -> Result<(), TargetRefused> {
            T::alarm_at(&mut self.program, target, &self.bound)
        }

        fn disarm(&mut self) {
            T::disarm(&mut self.program);
        }

        fn masked<R>(body: impl FnOnce() -> R) -> R {
            oer_portable_riscv::interrupt_free(body)
        }
    }

    type ChipHandler<I, T, const N: usize> = Handler<'static, Timer<I, T>, N>;

    /// The sampler's storage, for `N` samples of three words: place it once in
    /// the image's critical data, as the handler reaches it. `T` is the timer
    /// it ticks on.
    pub struct Storage<
        I: Entry<Part = T::Interrupt> + 'static,
        const N: usize,
        T: SamplerTimer = Timer0,
    > {
        queues: StaticCell<Queues<Timer<I, T>, N>>,
        state: StaticCell<ChipHandler<I, T, N>>,
        handler: HandlerCell<ChipHandler<I, T, N>>,
    }

    impl<I, const N: usize, T> Storage<I, N, T>
    where
        I: Entry<Part = T::Interrupt> + 'static,
        T: SamplerTimer,
    {
        pub const fn new() -> Self {
            Self {
                queues: StaticCell::new(),
                state: StaticCell::new(),
                handler: HandlerCell::new(),
            }
        }

        /// Stop the timer, discard a stale event and bind the handler on
        /// `router`'s hart. `None` when the storage was initialized before.
        pub fn init<const H: u8, Tb: Table>(
            &'static self,
            parts: T::Parts,
            router: &mut Router<impl Controller, H, Tb>,
            token: I,
        ) -> Option<Sampler<'static, Timer<I, T>, N>>
        where
            I: Entry<Table = Tb>,
        {
            let (program, interrupt) = T::quiet(parts);
            let queues = self.queues.try_init_with(Queues::new)?;
            let bound = router.bind(token, interrupt).unwrap_or_else(|error| {
                oer_soc_espressif_family_platform_runtime::interrupts::reset_binding::<
                    oer_soc_espressif_esp32s31_hal::system::platform::Port,
                    _,
                >(error)
            });
            // The timer stands still: no tick comes before a session.
            let (sampler, handler) = queues.split(Timer { program, bound });
            let state = self.state.try_init_with(|| handler)?;
            self.handler.install(state).ok()?;
            Some(sampler)
        }

        /// The interrupt: the image's table entry calls it with its part.
        pub fn interrupt(&self, part: &mut T::Interrupt) {
            // SOURCE: RISC-V CLIC specification 3f8ee744, "mcause" (`mpil`
            // in bits 23:16), and the staged entry (`vectors.s`), which
            // restores `mepc` and `mcause` only on exit: with no level
            // above this one bound, nothing traps in between.
            let at = Interrupted {
                pc: oer_portable_riscv::read_mepc() as u32,
                // The entry of this handler, at the hart's highest bound
                // level, recorded the interrupted `ra` last.
                #[cfg(oer_profile)]
                caller: oer_soc_espressif_family_platform_runtime::stacks::interrupted_ra(),
                #[cfg(not(oer_profile))]
                caller: None,
                level: (oer_portable_riscv::read_mcause() >> 16) as u8,
            };
            if T::acknowledge(part) {
                let _ticked = self.handler.with(|handler| handler.tick(at));
            }
        }
    }

    impl<I, const N: usize, T> Default for Storage<I, N, T>
    where
        I: Entry<Part = T::Interrupt> + 'static,
        T: SamplerTimer,
    {
        fn default() -> Self {
            Self::new()
        }
    }

    impl<I: Entry<Part = T::Interrupt> + 'static, const N: usize, T: SamplerTimer>
        Sampler<'_, Timer<I, T>, N>
    {
        /// [`Sampler::stop`] on the image's time.
        pub async fn stopped(&mut self) -> Option<Account> {
            self.stop(async |period| {
                let _passed = oer_portable_embassy_time::EmbassyClock
                    .wait_for(period)
                    .await;
            })
            .await
        }
    }
}

#[cfg(test)]
mod tests;
