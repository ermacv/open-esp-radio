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
//!     let (chip, irq, mut hart) = chip.adopt(InterruptTable, board::BootstrapPsram)?;
//!     let timer = chip.system_timer;
//!     let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm0)?;
//!     let mut app = pin!(app(time.timer()));
//!     let lines = chip.software_interrupts;
//!     hart.run(&time, chip.watchdogs.rtc, lines.line0, irq.wake, lines.irq0, Root::new(app))
//! }
//! ```
//!
//! What a task needs that is larger than two words lies in `start`'s frame, and the
//! task borrows it.

use core::{marker::PhantomData, pin::pin, task::Context};

use oer_portable_machine_riscv::OnHart;
use oer_portable_records_diagnostics::{Name, Note, name};
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        entropy::{Entropy, EntropyError, EntropyRegisters},
        software_interrupt::{FromCpu0, FromCpu0Irq},
        system_timer::{SystimerComparators, SystimerCounter},
        usb_serial_jtag::{early_text, fatal_note},
    },
    system::{
        cores::{StopError, StopTheWorld},
        cycles::CycleCounter,
        platform::{InterruptController, Port},
        root::{Hardware, Root as ChipRoot},
    },
};
use oer_soc_espressif_family_interrupt_table::{Entry, Router, Table};
use oer_soc_espressif_family_platform_executor::{
    self as executor, Executor, Fault, Root, Roots, Tasks,
    systimer::{AlarmPart, SystemTimer},
    task::{PollToken, Thread},
};
use oer_soc_espressif_family_platform_runtime::{
    Adopted, AdoptsBootstrapMapping, Handoff, adoption, diagnostics, fatal, panic, trap,
};

pub use oer_soc_espressif_family_platform_runtime::{
    panic::{PanicDetails, PanicRecord},
    retained_fault::Claim,
    trap::{PreviousException, TrapFrame},
};

use crate::{Esp32s31, exception, secondary::Hart1Failure};

/// The program's first right to a place of its own.
pub type First = oer_soc_espressif_esp32s31_hal::system::root::ProgramRight;

/// The time a program starts ([`Hart0::start_timer`]), which lends its timers.
pub type Time = executor::Time<Esp32s31>;
/// A timer the time lends a task.
pub type Timer<'t> = executor::Timer<'t, Esp32s31>;
/// The clock of a started time.
pub type SystemClock = executor::SystemClock<Esp32s31>;

/// The chip as the boot left it, whole: what a program is entered with. `O` is what
/// the program observes at its own end, which its `main` names.
pub struct Chip<O = Nothing> {
    handoff: Handoff<Port>,
    root: ChipRoot,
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
    fn exception(_claim: &Claim<'_>, _frame: &TrapFrame, _stop: Stopped<'_, '_>) {}
}

/// No more than the runtime's own record.
pub struct Nothing;
impl Observe for Nothing {}

/// The interrupt controller's words after an exception ([`exception::capture`]). It
/// needs more of the interrupt stack than the runtime's record alone.
pub struct Controller;
impl Observe for Controller {
    #[inline(always)]
    fn exception(claim: &Claim<'_>, frame: &TrapFrame, stop: Stopped<'_, '_>) {
        exception::capture(claim, frame, stop);
    }
}

/// How the last boot ended, as its records hold it.
#[derive(Clone, Copy)]
pub struct Previous {
    /// Its panic.
    pub panic: Option<PanicRecord>,
    /// Its CPU exception, with what the hook read after the trap where its record is
    /// of this trap.
    pub exception: Option<(PreviousException, Option<exception::Observed>)>,
}

impl<O> Chip<O> {
    /// Below the program: the entry makes it once, from the boot's one hand-over.
    #[doc(hidden)]
    pub fn received(handoff: Handoff<Port>) -> Self {
        // The hand-over is one and nothing took the root before it. The question is
        // the PAC's, whose claim any code may make.
        let Some(root) = ChipRoot::take() else {
            StartFault::Named(name!("root"; 32)).record_and_reset()
        };
        Self {
            handoff,
            root,
            _observes: PhantomData,
        }
    }

    /// How the last boot ended, for a program that serves it. It is asked of the chip
    /// before [`Self::adopt`], which prints the records and clears them.
    pub fn previous(&self) -> Previous {
        Previous {
            panic: panic::peek_previous(),
            // An earlier trap's record may outlive it: only this trap's is given.
            exception: trap::peek_previous_exception().map(|trap| {
                let observed = exception::peek_previous().filter(|seen| seen.follows(&trap));
                (trap, observed)
            }),
        }
    }

    /// Take the ground over from the bootstrap: the watchdog armed, its clock compared,
    /// hart 0's interrupt context over `table` with every source silent. How the last
    /// boot ended is printed on the way.
    ///
    /// The devices come whole, with the table's tokens: what a program does not name it
    /// drops in sight.
    ///
    /// # Errors
    /// The bootstrap left a clock no settle can be counted on, or the image has no
    /// interrupt stack.
    pub fn adopt<T: Table, M: AdoptsBootstrapMapping>(
        self,
        table: T,
        board: M,
    ) -> Result<(Hardware, T::Tokens, Hart0<T>), StartFault> {
        let ((hardware, right), _mapping, adopted) = adoption::run::<Esp32s31, _, _, _>(
            self.handoff,
            self.root.into_runtime(),
            table,
            board,
            |parts| {
                exception::report_previous();
                if let Some(record) = panic::peek_previous() {
                    // A record that was not written whole stays for the next boot.
                    let _unwritten = diagnostics::emit_previous_panic(whole, &record);
                }
                parts
            },
        )?
        .into_parts();
        exception::report_stack_guard();
        Ok((hardware, table.tokens(right), Hart0 { adopted }))
    }
}

/// Hart 0 before its interrupts are enabled: its entries are bound, nothing runs.
pub struct Hart0<T: Table> {
    adopted: Adopted<InterruptController, T>,
}

impl<T: Table> Hart0<T> {
    /// The router, by which a driver binds its entry.
    pub fn router(&mut self) -> &mut Router<InterruptController, 0, T> {
        self.adopted.router()
    }

    /// The proof that this code runs on hart 0, for the owner of a level's task.
    pub fn on_hart(&mut self) -> OnHart<0> {
        self.adopted.parts().0.on_hart()
    }

    /// Start the time: the system timer's counter, and its `alarm`, which wakes this
    /// hart's executor. The other two alarms stay the program's.
    ///
    /// # Errors
    /// The counter's latch does not settle.
    pub fn start_timer<A>(
        &mut self,
        counter: SystimerCounter,
        comparators: SystimerComparators,
        token: A,
        alarm: A::Part,
    ) -> Result<Time, StartFault>
    where
        A: Entry<Table = T>,
        A::Part: AlarmPart,
    {
        Ok(executor::init::<Esp32s31, 0, _, _, _, _>(
            SystemTimer {
                comparators,
                counter,
            },
            self.adopted.router(),
            token,
            alarm,
        )?)
    }

    /// Enable the interrupts and run `roots` for good, with `watchdog` fed beside them.
    /// It is lent the time and takes the armed watchdog: no executor runs without a
    /// clock, and none unfed. No entry is bound after it.
    pub fn run<R: Roots, W>(
        self,
        time: &Time,
        watchdog: ArmedRtcWatchdog,
        line: FromCpu0,
        wake: W,
        irq: FromCpu0Irq,
        roots: R,
    ) -> !
    where
        W: Entry<Table = T, Part = FromCpu0Irq>,
    {
        let timer = time.timer();
        let feeding =
            pin!(async { match feed_every(watchdog, &timer, RTC_WATCHDOG_FEED_PERIOD).await {} });
        let (mut router, hart) = self.adopted.enable_interrupts();
        Executor::<Esp32s31, 0>::new(line).run::<Hart0Tasks, _, _, _, 0, _>(
            &hart,
            &mut router,
            wake,
            irq,
            (Root::new(feeding), roots),
            |_| {},
        )
    }
}

/// Hart 0's set of static tasks: none, since a program's tasks are its roots. A row of
/// the interrupt table names it where it names the executor's handler.
pub struct Hart0Tasks;

impl Tasks for Hart0Tasks {
    type Binding = Esp32s31;
    type Mode = Thread;
    const EXECUTOR: u8 = 0;
    const COUNT: u8 = 0;
    fn poll(_: u8, _: &PollToken<Self>, _: &mut Context<'_>) {}
}

/// This boot's identity, drawn from the generator.
///
/// # Errors
/// The generator's health test failed.
pub fn identity(entropy: EntropyRegisters, cycles: CycleCounter) -> Result<u64, StartFault> {
    let mut rng = Entropy::new(entropy, cycles);
    Ok(u64::from(rng.random()?) << 32 | u64::from(rng.random()?))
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
    /// Hart 1 did not start.
    Hart1(Hart1Failure),
}

impl StartFault {
    /// The end of a program that did not start: the reason goes to the retained record
    /// and the console, and the chip is reset. The next boot says it.
    pub fn record_and_reset(self) -> ! {
        match self {
            Self::Named(reason) => fatal::boot_failure::<Port>(reason.as_str(), || {
                let _note = fatal_note(&Note::runtime_fail(reason));
            }),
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

impl From<adoption::Error> for StartFault {
    fn from(error: adoption::Error) -> Self {
        Self::Named(error.name())
    }
}

impl From<EntropyError> for StartFault {
    fn from(_: EntropyError) -> Self {
        Self::Named(name!("entropy"; 32))
    }
}

impl From<Fault> for StartFault {
    fn from(fault: Fault) -> Self {
        Self::Platform(fault)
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
    use super::{Chip, Claim, Observe, PanicDetails, Stopped, TrapFrame};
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
    ) {
        O::exception(claim, frame, stop);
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
            exception =
                |claim, frame, stop| { $crate::start::__entry::trapped($main, claim, frame, stop) }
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
