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
//!     let app = pin!(app(own.timer()));
//!     let lines = chip.software_interrupts;
//!     hart.run(own, chip.watchdogs.rtc, lines.line0, wake, lines.irq0, Root::new(app))
//! }
//! ```
//!
//! What a task needs that is larger than two words lies in `start`'s frame, and the
//! task borrows it.

use core::{marker::PhantomData, pin::pin};

use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::Right;
use oer_portable_records_diagnostics::{Name, Note, name};
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        bus_monitor::BusMonitor,
        reset_cause::ResetCauses,
        software_interrupt::{FromCpu0, FromCpu0Irq},
        system_timer::{
            Alarm, Enables, Started, SystimerAlarm0, SystimerAlarm1, SystimerAlarm2,
            SystimerCounter,
        },
        usb_serial_jtag::{early_text, fatal_note},
    },
    system::{
        cores::{Cores, StopError, StopTheWorld},
        platform::{BOOT_HART, HARTS, Hart, InterruptController, LineEnable, Port},
        root::{Cpu0Line, Hardware, Hart1Parts, ProgramMemory, Root as ChipRoot, SystemTimerParts},
    },
};
use oer_soc_espressif_family_boot::boot_clock::BootClock;
use oer_soc_espressif_family_contracts_platform::HartLine;
use oer_soc_espressif_family_drivers_system_timer::{AlarmPart, LatchStuck};
use oer_soc_espressif_family_interrupt_table::{Entry, Router, Table};
use oer_soc_espressif_family_platform_executor::{
    self as executor, Executor, Fault, HartAlarm, Root, Roots, RowAlarm, Waits, Wake,
    publish_counter,
};
use oer_soc_espressif_family_platform_runtime::{
    Adopted, Entered, Handoff, adoption, diagnostics, fatal, last, panic, stacks::isr_stack_bytes,
    starts,
};

pub use oer_soc_espressif_family_platform_runtime::{
    last::{Before, End, Reason},
    panic::{PanicDetails, PanicRecord},
    retained_fault::Claim,
    trap::{Beside, PreviousException, TrapFrame},
};

use crate::{
    Esp32s31, console, exception,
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

/// The chip as the boot left it, whole: what a program is entered with. `O` is what
/// the program observes at its own end, which its `main` names.
pub struct Chip<O = Nothing> {
    entered: Entered<Port>,
    root: ChipRoot,
    causes: ResetCauses,
    starts: u32,
    _observes: PhantomData<fn() -> O>,
}

/// Whether the other hart stood still for an observation.
pub type Stopped<'a, 'w> = Result<&'a StopTheWorld<'w>, StopError>;

/// What a program records beside the runtime's own record when it ends by a panic or
/// an exception. It runs on the fatal path, from SRAM.
pub trait Observe {
    /// After a panic's record.
    fn panic(_claim: &Claim<'_>, _details: &PanicDetails<'_>, _stop: Stopped<'_, '_>) {}
    /// After an exception's record.
    /// It may write what it reads beside that record.
    fn exception(
        _claim: &Claim<'_>,
        _frame: &TrapFrame,
        _stop: Stopped<'_, '_>,
        _beside: &mut Beside<'_>,
    ) {
    }
}

/// No more than the runtime's own record.
pub struct Nothing;
impl Observe for Nothing {}

/// The interrupt controller's words after an exception ([`exception::capture`]). It
/// needs more of the interrupt stack than the runtime's record alone.
pub struct Controller;
impl Observe for Controller {
    #[inline(always)]
    fn exception(
        claim: &Claim<'_>,
        frame: &TrapFrame,
        stop: Stopped<'_, '_>,
        beside: &mut Beside<'_>,
    ) {
        exception::capture(claim, frame, stop, beside);
    }
}

/// A CPU exception's trap, with what the hook read after it, where that was written whole.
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

/// How the start before this one ended, with the hook's observations of an exception.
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
        .map(|hart| isr_stack_bytes(hart) > 0);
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

impl<O> Chip<O> {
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
            _observes: PhantomData,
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
        let (hardware, (tokens, _own), hart, _hart1) = self.ground(table)?;
        Ok((hardware, tokens, hart))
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
        let ((mut hardware, right, mut hart1, memory), adopted) = adoption::run::<Esp32s31, _, _>(
            self.entered,
            self.root.into_runtime(),
            |parts| crate::arm_watchdogs(parts, hang),
            table,
            |parts| {
                reset_causes::say(self.causes);
                stood::say(&stood, |note| console::early(note).is_whole());
                if let Some(record) = panic::peek_previous() {
                    // A record that was not written whole stays for the next boot.
                    let _unwritten = diagnostics::emit_previous_panic(whole, &record);
                }
                parts
            },
        )?
        .into_parts();
        // From here on a hart that locks stands there, and the watchdog ends it: its own reset
        // would leave the other hart and the devices running into a start.
        hardware
            .cores
            .leave_lock_ups_to_the_watchdog()
            .map_err(|_| StartFault::Named(name!("cores-not-free"; 32)))?;
        // What the next start is told of this hart, by the loader's word already; what is
        // relied on is written here.
        hart1.monitor_clock.open();
        hart1.permit.monitor().record(BOOT_HART);
        exception::report_stack_guard();
        Ok((
            hardware,
            table.tokens(right),
            Hart0 {
                adopted,
                _memory: memory,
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
    /// The memory the program runs from: kept with the hart that runs, and lent to nobody.
    _memory: ProgramMemory,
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
        line: HartLine<FromCpu0, Right<Cpu0Line>>,
        wake: W,
        irq: FromCpu0Irq,
        roots: R,
    ) -> !
    where
        A: Entry<Part: RowAlarm<Esp32s31, 0>, Byte = LineEnable<0>>,
        W: Entry<Table = T, Part = Wake0, Byte = LineEnable<0>>,
    {
        let timer = own.timer();
        let feeding =
            pin!(async { match feed_every(watchdog, &timer, RTC_WATCHDOG_FEED_PERIOD).await {} });
        let (router, hart) = self.adopted.enable_interrupts();
        Executor::<Esp32s31, 0>::new(line).run(
            &hart,
            router.bind(wake, Wake::of(irq)),
            own,
            (Root::new(feeding), roots),
        )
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
/// restart lies in retained memory. Whether a transfer still under way ends without harm
/// to memory is not known, so the masters of the bus are the program's to stop.
pub fn restart_chip(_: Cores) -> ! {
    fatal::restart_chip::<Port>()
}

/// End the running program by a fault of its own, `reason`, and reset the chip: the next
/// start is told [`End::Program`], and counts. Like [`restart_chip`] it is the program's
/// alone.
pub fn program_fault(_: Cores, reason: Name<32>) -> ! {
    fatal::program_fault::<Port>(reason, || say(reason))
}

/// Say `reason` on the console, if nobody holds it: the next start says it from the
/// record.
fn say(reason: Name<32>) {
    let _note = fatal_note(&Note::runtime_fail(reason));
}

/// Write `bytes` whole to the early console, or fail.
fn whole(bytes: &[u8]) -> Result<(), ()> {
    early_text(bytes).is_whole().then_some(()).ok_or(())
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
    /// The end of a program that did not start: the reason goes to the retained record
    /// and the console, and the chip is reset. The next boot says it.
    pub fn record_and_reset(self) -> ! {
        match self {
            Self::Named(reason) => fatal::boot_failure::<Port>(reason, || say(reason)),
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

impl<I> From<console::NotOpened<I>> for StartFault {
    /// The token ends with the start, which nothing binds after.
    fn from(_: console::NotOpened<I>) -> Self {
        Self::Named(name!("console-retire"; 32))
    }
}

impl From<adoption::Error> for StartFault {
    fn from(error: adoption::Error) -> Self {
        Self::Named(error.name())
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

/// What [`entry!`](crate::entry) calls below the program: the type of its `main` says what is
/// observed.
#[doc(hidden)]
pub mod __entry {
    use super::{Beside, Chip, Claim, Observe, PanicDetails, Stopped, TrapFrame};
    pub use oer_soc_espressif_esp32s31_hal::system::platform::Port;
    pub use oer_soc_espressif_family_platform_runtime::{Handoff, entry};

    #[inline(always)]
    pub fn enter<O: Observe, R>(main: impl FnOnce(Chip<O>) -> R, handoff: Handoff<Port>) -> R {
        main(Chip::received(handoff))
    }
    #[inline(always)]
    pub fn panicked<O: Observe, R>(
        _main: impl FnOnce(Chip<O>) -> R,
        claim: &Claim<'_>,
        details: &PanicDetails<'_>,
        stop: Stopped<'_, '_>,
    ) {
        O::panic(claim, details, stop);
    }
    #[inline(always)]
    pub fn trapped<O: Observe, R>(
        _main: impl FnOnce(Chip<O>) -> R,
        claim: &Claim<'_>,
        frame: &TrapFrame,
        stop: Stopped<'_, '_>,
        beside: &mut Beside<'_>,
    ) {
        O::exception(claim, frame, stop, beside);
    }
}

/// Enter the program at `$main`, a `fn(Chip<O>) -> !`. It places the entry's symbol and
/// the two fault handlers, and decides nothing.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        $crate::start::__entry::entry!(
            __received,
            $crate::start::__entry::Port,
            hook = __panicked,
            exception = |claim, frame, stop, beside| {
                $crate::start::__entry::trapped($main, claim, frame, stop, beside)
            }
        );
        fn __received(handoff: $crate::start::__entry::Handoff<$crate::start::__entry::Port>) -> ! {
            $crate::start::__entry::enter($main, handoff)
        }
        #[inline(always)]
        fn __panicked(
            claim: &$crate::start::Claim<'_>,
            details: &$crate::start::PanicDetails<'_>,
            stop: $crate::start::Stopped<'_, '_>,
        ) {
            $crate::start::__entry::panicked($main, claim, details, stop)
        }
    };
}
