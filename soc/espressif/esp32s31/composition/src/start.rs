//! A program's start on the S31: what its `main` is given, and the steps it writes.
//!
//! `main` is given the [`Chip`] by value, once. Each step is a call the program makes,
//! takes what it needs from the one before, and refuses with a [`StartFault`] for what
//! no build can know. Until the executor runs there is no level that could handle a
//! failure, so all of them end in one place, the program's `main`, which records the
//! reason and resets the chip:
//!
//! ```ignore
//! use oer_soc_espressif_esp32s31_composition::start::{Chip, StartFault};
//!
//! oer_soc_espressif_esp32s31_composition::entry!(main);
//!
//! fn main(chip: Chip) -> ! {
//!     let Err(fault) = start(chip);
//!     fault.record_and_reset()
//! }
//!
//! fn start(chip: Chip) -> Result<Infallible, StartFault> {
//!     let (chip, irq, hart) = chip.adopt(InterruptTable)?;
//!     let Interrupts { alarm, wake } = irq;
//!     let time = Time::start(chip.system_timer)?;
//!     let waits = Waits::new();
//!     let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
//!     pinned!(app = app(own.timer()));
//!     let lines = chip.software_interrupts;
//!     hart.run(own, chip.watchdogs.rtc, lines.line0, wake, lines.irq0, Root::new(app))
//! }
//! ```
//!
//! What a task needs that is larger than two words lies in `start`'s frame, and the
//! task borrows it.

use oer_ip_espressif_systimer_access_order::{AlarmPart, LatchStuck};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Right, pinned};
use oer_protocols_host_link_line::early_line;
use oer_soc_espressif_esp32s31_drivers_brownout as brownout;
use oer_soc_espressif_esp32s31_drivers_psram::PsramStartFailure;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        bus_monitor::BusMonitor,
        reset_cause::ResetCauses,
        software_interrupt::{FromCpu0, FromCpu0Irq, WakeLine},
        system_timer::{
            Alarm, Enables, Started, SystimerAlarm0, SystimerAlarm1, SystimerAlarm2,
            SystimerCounter,
        },
    },
    system::{
        cores::Cores,
        platform::{BOOT_HART, HARTS, Hart, InterruptController, LineEnable, Port},
        root::{
            Cpu0Line, Gate, HandedOver, Hardware, Hart1Parts, Kept, PlatformParts,
            Root as ChipRoot, SystemTimerParts,
        },
    },
};
use oer_soc_espressif_family_boot::boot_clock::BootClock;
use oer_soc_espressif_family_boot::slow_clock::NoSlowClock;
use oer_soc_espressif_family_boot::wait::WaitFailure;
use oer_soc_espressif_family_contracts_platform::{EarlyLog as _, HartLine};
use oer_soc_espressif_family_interrupt_table::{Entry, Router, Table};
use oer_soc_espressif_family_platform_executor::{
    self as executor, Executor, Fault, HartAlarm, Root, Roots, RowAlarm, Waits, Wake,
    publish_counter,
};
use oer_soc_espressif_family_platform_runtime::panic::FaultReason;
use oer_soc_espressif_family_platform_runtime::{
    Adopted, Entered, Handoff, diagnostics, fatal, last, panic, stacks::isr_stack_bytes, starts,
};
use oer_soc_espressif_family_platform_runtime::{Name, name};

pub use oer_soc_espressif_family_platform_runtime::{
    last::{Before, End, Reason},
    panic::PanicRecord,
    trap::PreviousException,
};

use crate::{
    Esp32s31, early, exception,
    reset_causes::{self, HpcoreResetCause, ResetCause},
    secondary::{self, Hart1, Hart1Failure, Second},
    stood::{self, Lockup, Stood},
};

/// The program's first right to a place of its own.
pub type First = oer_soc_espressif_esp32s31_hal::system::root::ProgramRight;

/// A timer that hart 0's [`Own`] lends its tasks.
pub type Timer<'t> = executor::Timer<'t, Esp32s31, 0>;
/// What hart 0's executor waits by, by the row of its alarm.
pub type Own<'w, A> = executor::Own<'w, Esp32s31, 0, A>;
/// The part of the table's row of hart 0's own line.
pub type Wake0 = Wake<Esp32s31, 0, FromCpu0Irq>;
/// The part of the table's row of hart 0's alarm, by comparator `P`.
pub type Alarm0<P> = executor::Alarm<Esp32s31, 0, P>;
/// The clock of a started time.
pub type SystemClock = executor::SystemClock<Esp32s31>;

/// The system timer, started: the clock, which goes anywhere, and the three comparators, each
/// of which is one hart's, or the program's.
pub struct Time {
    pub clock: SystemClock,
    pub alarm0: Alarm<SystimerAlarm0>,
    pub alarm1: Alarm<SystimerAlarm1>,
    pub alarm2: Alarm<SystimerAlarm2>,
    /// The enables that the start wrote, for who asks whether they stand.
    pub enables: Enables,
}

impl Time {
    /// Start the comparators over the counter, which runs since the bootstrap, and have every
    /// context find it.
    ///
    /// # Errors
    /// The counter's latch does not settle.
    pub fn start(SystemTimerParts { timer, clock }: SystemTimerParts) -> Result<Self, StartFault> {
        let Started {
            counter,
            alarms,
            enables,
        } = timer.start()?;
        Ok(Self {
            clock: publish_counter::<Esp32s31>(counter, clock),
            alarm0: alarms.alarm0,
            alarm1: alarms.alarm1,
            alarm2: alarms.alarm2,
            enables,
        })
    }
}

/// The chip as the boot left it, whole: what a program is entered with.
pub struct Chip {
    entered: Entered<Port>,
    root: ChipRoot,
    causes: ResetCauses,
    starts: u32,
}

/// A CPU exception's trap, with what the chip read after it, where that was written whole.
pub type Trapped = (PreviousException, Option<exception::Observed>);

/// How the last start ended, and how many ended so in a row: what a program decides by
/// what it does with a start that fails, and when to give up the way it goes.
#[derive(Clone, Copy, Debug)]
pub struct Last {
    /// Why each hart left reset.
    pub causes: ResetCauses,
    /// Where each hart stood when it was reset, by its number.
    pub stood: [Stood; HARTS],
    /// How the start before this one ended.
    pub end: End<Trapped>,
    /// The starts since the last well one, this one among them: 1 is the first after a
    /// start that was well ([`Well`]), after a program's own restart or after a power-on.
    pub starts: u32,
}

impl Last {
    /// The last start, for a program that takes its chip by hand, which has the bus
    /// `monitor`. It is asked once, before any record is printed.
    pub fn of(causes: ResetCauses, monitor: &BusMonitor) -> Self {
        Self {
            causes,
            stood: stood(|hart| monitor.lockup(hart)),
            end: end(),
            starts: count(causes),
        }
    }

    /// Why the boot hart left reset.
    pub const fn cause(&self) -> ResetCause {
        self.causes.of(BOOT_HART)
    }

    /// Why hart 1 left reset, whether the program runs it or not: with the boot hart's, it
    /// tells which of the two reset the chip.
    pub const fn cause_of_hart1(&self) -> ResetCause {
        self.causes.of(Hart::H1)
    }
}

/// How the start before this one ended, with the chip's observations of an exception.
fn end() -> End<Trapped> {
    last::end().with(|trap| {
        // One record holds both, so what was read is this trap's.
        (trap, exception::peek_previous())
    })
}

/// Where each hart stood, by the counters the bootstrap handed on and the last `lockup` the
/// bus monitor keeps of a hart. An image declares the harts it runs, and each has its
/// interrupt stack.
fn stood(lockup: impl Fn(Hart) -> Lockup) -> [Stood; HARTS] {
    let counters = starts::stood();
    let runs = oer_soc_espressif_family_contracts_platform::Hart::ALL
        .map(|hart| isr_stack_bytes(hart).get() > 0);
    Hart::ALL.map(|hart| {
        if *hart.at(&runs) {
            Stood::of(*hart.at(&counters), lockup(hart))
        } else {
            Stood::Held
        }
    })
}

/// The starts in a row. A power-on begins a new row whatever memory holds.
fn count(causes: ResetCauses) -> u32 {
    let supply = match causes.of(BOOT_HART) {
        ResetCause::Named(HpcoreResetCause::ChipPowerOn) => starts::Supply::Lost,
        ResetCause::Named(_) | ResetCause::Other(_) => starts::Supply::Kept,
    };
    starts::count(supply)
}

/// Say how the last start ended: in a frame of its own, or each line's octets would lie in the
/// frame of the program's start for good.
#[inline(never)]
fn say_the_last(mut early: early::Booting<'_>, causes: ResetCauses, stood: &[Stood; HARTS]) {
    reset_causes::say(causes, &mut early);
    stood::say(stood, |line| early.line(line).is_whole());
    if let Some(record) = panic::peek_previous() {
        // The start goes on whether or not the last one's panic was said: a record that stays is the
        // next start's to say.
        let _kept = diagnostics::say_previous_panic(&mut early, &record);
    }
}

impl Chip {
    /// Below the program: the entry makes it once, from the boot's one hand-over.
    #[doc(hidden)]
    pub fn received(handoff: Handoff<Port>) -> Self {
        let (rights, entered) = handoff.into_parts();
        let root = ChipRoot::take(rights);
        let causes = root.reset_causes();
        Self {
            entered,
            root,
            causes,
            starts: count(causes),
        }
    }

    /// How the last start ended, and how many in a row did. It is asked of the chip
    /// before [`Self::adopt`], which prints the records and clears them.
    pub fn last(&self) -> Last {
        Last {
            causes: self.causes,
            stood: self.stood(),
            end: end(),
            starts: self.starts,
        }
    }

    fn stood(&self) -> [Stood; HARTS] {
        stood(|hart| self.root.lockup(hart))
    }

    /// Take the ground over from the bootstrap: the watchdog armed,
    /// hart 0's interrupt context over `table` with every source silent. How the last
    /// boot ended is printed on the way.
    ///
    /// The devices come whole, with the table's tokens: what a program does not name it
    /// drops in sight.
    ///
    /// # Errors
    /// The bootstrap left no rate of the slow clock, or the image has no interrupt stack.
    pub fn adopt<T: Table>(self, table: T) -> Result<(Hardware, T::Tokens, Hart0<T>), StartFault> {
        let (hardware, tokens, hart, _hart1) = self.adopt_with_hart1_held(table)?;
        Ok((hardware, tokens, hart))
    }

    /// [`Self::adopt`], with what hart 1 is started by: who has it knows that the hart was never started.
    ///
    /// # Errors
    /// As [`Self::adopt`].
    pub fn adopt_with_hart1_held<T: Table>(
        self,
        table: T,
    ) -> Result<(Hardware, T::Tokens, Hart0<T>, Hart1Parts), StartFault> {
        let (hardware, (tokens, _own), hart, hart1) = self.ground(table)?;
        Ok((hardware, tokens, hart, hart1))
    }

    /// [`Self::adopt`] for an image that runs hart 1 too: the hart is up as this returns,
    /// and rests. Its own line is the table's row of class `Rest`, whose token stays here.
    ///
    /// # Errors
    /// As [`Self::adopt`]; or the system timer's latch does not settle; or hart 1 did not
    /// come up.
    pub fn adopt_both<S: Second>(self, table: S::Table) -> Result<Both<S>, StartFault> {
        let (mut hardware, (tokens, own), hart, hart1) = self.ground(table)?;
        // The counter runs since the bootstrap; it is the program's again after the
        // bring-up, which counts its waits by it.
        let clock = BringUpClock::start_initial_latch_check(hardware.system_timer.timer.counter)?;
        let hart1 = secondary::bring_up::<S>(hart1, own, &mut hardware.cores, &clock)?;
        hardware.system_timer.timer.counter = clock.into_counter();
        Ok((hardware, tokens, hart, hart1))
    }

    fn ground<T: Table>(self, table: T) -> Result<Ground<T>, StartFault> {
        // Before the adoption prints the records and lets them go.
        let hang = reset_causes::hang_reset(self.causes, Before::of(&last::end(), self.starts));
        let stood = self.stood();
        let PlatformParts {
            mut hardware,
            interrupts,
            table: right,
            mut hart1,
            kept,
        } = self
            .root
            .into_runtime(
                early::speaks(),
                oer_soc_espressif_family_platform_runtime::layout::sections().dma,
            )
            .adopt(|parts, _| crate::arm_watchdogs(parts, hang))?;
        // How the last start ended, before this one has an interrupt.
        say_the_last(early::Booting::of(&mut hardware), self.causes, &stood);
        let adopted = self.entered.adopt(
            table,
            interrupts.grant,
            |grant, hart| grant.into_controller(hart),
            &mut early::Booting::of(&mut hardware),
            exception::report_beside,
        );
        // From here on a hart that locks stands there, and the watchdog ends it: its own reset
        // would leave the other hart and the devices running into a start.
        hardware
            .cores
            .leave_lock_ups_to_the_watchdog()
            .map_err(|_| StartFault::Named(name!("cores-not-free"; 32)))?;
        // What the bootstrap opened for this start and it found shut: opened by now, and the bootstrap's fault.
        let HandedOver { system_timer } = hardware.found;
        if system_timer == Gate::Shut {
            exception::tell(
                &mut early::Booting::of(&mut hardware),
                &early_line!(
                    Error,
                    "the bootstrap left the system timer's clock shut: its count begins anew"
                ),
            );
        }
        // It runs since the bootstrap, which wrote the same words.
        if brownout::taken(&mut hardware.brownout) == brownout::Found::Differs {
            exception::tell(
                &mut early::Booting::of(&mut hardware),
                &early_line!(
                    Error,
                    "the brownout detector stood otherwise, and is set up anew"
                ),
            );
        }
        // What the next start is told of this hart, by the loader's word already; what is
        // relied on is written here.
        hardware.monitor_clock.open();
        hart1.permit.monitor().record(BOOT_HART);
        exception::report_stack_guard(&mut early::Booting::of(&mut hardware));
        Ok((
            hardware,
            table.tokens(right),
            Hart0 {
                adopted,
                _kept: kept,
            },
            hart1,
        ))
    }
}

/// What [`Chip::adopt_both`] gives.
type Both<S> = (
    Hardware,
    <<S as Second>::Table as Table>::Tokens,
    Hart0<<S as Second>::Table>,
    Hart1<S>,
);

/// The ground taken over: the devices, every token, hart 0 and what hart 1 is brought up
/// with.
type Ground<T> = (
    Hardware,
    (<T as Table>::Tokens, <T as Table>::Own),
    Hart0<T>,
    Hart1Parts,
);

/// The clock of the bring-up: the system timer's counter, before the program has its time.
type BringUpClock = BootClock<SystimerCounter>;

/// Hart 0 before its interrupts are enabled: its entries are bound, nothing runs.
pub struct Hart0<T: Table> {
    adopted: Adopted<InterruptController, T>,
    /// What the program has no hand in: kept with the hart that runs, and lent to nobody.
    _kept: Kept,
}

impl<T: Table> Hart0<T> {
    /// The router, by which a driver binds its entry.
    pub fn router(&self) -> &Router<InterruptController, 0, T> {
        self.adopted.router()
    }

    /// The proof that this code runs on hart 0, for who opens a line of it.
    pub fn on_hart(&self) -> OnHart<0> {
        self.adopted.parts().0.on_hart()
    }

    /// What the program says it is well by, whenever it finds that it is: the next start
    /// is then the first of a new row. The start gives it to the program alone.
    pub const fn well(&self) -> Well {
        Well(())
    }

    /// The deadlines of this hart's tasks in `waits`, served by `alarm`, a comparator of the
    /// started time, whose row of the table is `token`'s. It lends the tasks their timer
    /// ([`Own::timer`]), and [`run`](Self::run) takes it.
    pub fn waits<'w, A, P>(
        &self,
        waits: &'w Waits,
        clock: SystemClock,
        token: A,
        alarm: Alarm<P>,
    ) -> Own<'w, A>
    where
        A: Entry<Table = T, Part = Alarm0<P>, Byte = LineEnable<0>>,
        P: AlarmPart,
    {
        let line = self
            .router()
            .bind(token, executor::Alarm::of(alarm.interrupt));
        HartAlarm::of(clock, line, alarm.target).waits(waits)
    }

    /// Enable the interrupts and run `roots` for good by `own`, with `watchdog` fed beside
    /// them. It takes the armed watchdog: no executor runs without a clock, and none unfed.
    /// No entry is bound after it.
    pub fn run<R: Roots, A, W>(
        self,
        own: Own<'_, A>,
        watchdog: ArmedRtcWatchdog,
        line: HartLine<WakeLine<FromCpu0>, Right<Cpu0Line>>,
        wake: W,
        irq: FromCpu0Irq,
        roots: R,
    ) -> !
    where
        A: Entry<Part: RowAlarm<Esp32s31, 0>, Byte = LineEnable<0>>,
        W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
    {
        let timer = own.timer();
        pinned!(
            feeding =
                async { match feed_every(watchdog, &timer, RTC_WATCHDOG_FEED_PERIOD).await {} }
        );
        let (router, hart) = self.adopted.enable_interrupts();
        Executor::<Esp32s31, 0>::new(line).run(
            &hart,
            router.bind(wake, Wake::of(irq)),
            own,
            (Root::new(feeding), roots),
        )
    }
}

/// What [`Hart0::run`] takes beside the roots, in one value: a start whose futures lie in the frames of several
/// functions gives it to the last of them.
pub struct Runner<'w, T: Table, A: Entry<Part: RowAlarm<Esp32s31, 0>>, W> {
    pub hart: Hart0<T>,
    pub own: Own<'w, A>,
    pub watchdog: ArmedRtcWatchdog,
    pub line: HartLine<WakeLine<FromCpu0>, Right<Cpu0Line>>,
    pub wake: W,
    pub irq: FromCpu0Irq,
}

impl<T, A, W> Runner<'_, T, A, W>
where
    T: Table,
    A: Entry<Part: RowAlarm<Esp32s31, 0>, Byte = LineEnable<0>>,
    W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
{
    /// [`Hart0::run`].
    pub fn run<R: Roots>(self, roots: R) -> ! {
        let Self {
            hart,
            own,
            watchdog,
            line,
            wake,
            irq,
        } = self;
        hart.run(own, watchdog, line, wake, irq, roots)
    }
}

/// The program's word that it is well ([`Hart0::well`]). No library has one: what a
/// program has to have done to be well is its own to know.
#[must_use = "a program that never says it is well counts every start"]
pub struct Well(());

impl Well {
    /// This start is well. To say it again changes nothing.
    pub fn said(&self) {
        starts::well();
    }
}

/// Restart the chip, by the program's own word: the next start is told
/// [`End::Restart`], and is the first of a new row. It takes the owner of the cores,
/// which the start gives to the program alone, so no library can call it.
///
/// The program ended its levels before it; what is not its own, this does: the other
/// hart stopped and reset, the watchdog left armed over it, both harts reset. PSRAM is
/// not written back, since the next boot copies its image anew: what is to outlive a
/// restart lies in retained memory. The radio may run: the reset takes the modem down
/// with the harts, and the next start's memory is its own.
///
/// SOURCE: the register evidence `HW_S31_ENDS_UNDER_A_STREAM_20261225`.
pub fn restart_chip(_: Cores) -> ! {
    fatal::restart_chip::<Port>()
}

/// End the running program by a fault of its own, `reason`, and reset the chip: the next
/// start is told [`End::Program`], and counts. Like [`restart_chip`] it is the program's
/// alone.
pub fn program_fault(_: Cores, reason: Name<32>) -> ! {
    fatal::program_fault::<Port>(reason)
}

/// The way out of a program whose PSRAM has no clock: record what did not come, and reset the chip. The next start
/// tells it. All of it lies in the SRAM, and no name is read: the record has the address of the failed wait's, which the
/// image tells.
///
/// HW_PANIC_SOURCE: psram-without-its-clock
pub fn memory_without_clock(failure: PsramStartFailure) -> ! {
    let named = |step: u32, wait: &'static str| {
        let at = u32::try_from(wait.as_ptr().addr()).unwrap_or(0);
        [step, at, u32::try_from(wait.len()).unwrap_or(0), 0]
    };
    let observed = match failure {
        PsramStartFailure::Wait(WaitFailure::TimedOut(wait) | WaitFailure::ZeroBound(wait)) => {
            named(1, wait)
        }
        PsramStartFailure::Wait(WaitFailure::DeadlineExceeded(wait)) => named(2, wait),
        PsramStartFailure::Analog(_) => [3, 0, 0, 0],
        _ => [4, 0, 0, 0],
    };
    panic::reset_fault::<Port>(FaultReason::MemoryWithoutClock, observed)
}

/// Why a start did not come to its end.
#[derive(Clone, Copy)]
pub enum StartFault {
    /// A step's own reason, or a program's.
    Named(Name<32>),
    /// The executor's or the timer's, with what it observed.
    Platform(Fault),
    /// Hart 1 did not come up.
    Hart1(Hart1Failure),
}

impl StartFault {
    /// The end of a program that did not start: the reason goes to the retained record,
    /// and the chip is reset. The next boot says it.
    pub fn record_and_reset(self) -> ! {
        match self {
            Self::Named(reason) => fatal::boot_failure::<Port>(reason),
            Self::Platform(fault) => fault.reset::<Port>(),
            Self::Hart1(failure) => failure.reset(),
        }
    }
}

impl From<Name<32>> for StartFault {
    fn from(reason: Name<32>) -> Self {
        Self::Named(reason)
    }
}

impl From<NoSlowClock> for StartFault {
    fn from(NoSlowClock: NoSlowClock) -> Self {
        Self::Named(name!("slow-clock-rate-unknown"; 32))
    }
}

impl From<Fault> for StartFault {
    fn from(fault: Fault) -> Self {
        Self::Platform(fault)
    }
}

impl From<LatchStuck> for StartFault {
    fn from(LatchStuck: LatchStuck) -> Self {
        Self::Platform(Fault::CounterLatchStuck)
    }
}

impl From<Hart1Failure> for StartFault {
    fn from(failure: Hart1Failure) -> Self {
        Self::Hart1(failure)
    }
}

/// What [`entry!`](crate::entry) calls below the program.
#[doc(hidden)]
pub mod __entry {
    pub use oer_soc_espressif_esp32s31_hal::system::platform::Port;
    pub use oer_soc_espressif_family_platform_runtime::{Handoff, entry};
}

/// Enter the program at `$main`, a `fn(Chip) -> !`. It places the entry's symbol and
/// the two fault handlers, which run no code of the program, and decides nothing.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        $crate::start::__entry::entry!(__received, $crate::start::__entry::Port);
        fn __received(handoff: $crate::start::__entry::Handoff<$crate::start::__entry::Port>) -> ! {
            $main($crate::start::Chip::received(handoff))
        }
    };
}
