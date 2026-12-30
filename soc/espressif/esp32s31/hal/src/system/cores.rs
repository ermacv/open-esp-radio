//! The chip's HP cores (harts): the cores' owner ([`Cores`]), a secondary
//! hart's one-shot start ([`Cores::start_secondary`], with the runtime root's
//! [`LaunchPermit`]), the fatal path's stop of every other hart
//! ([`StopTheWorld`]) and the chip's software reset ([`software_reset`]).
//!
//! The reset root installs the core-control words once ([`install`]) in one
//! [`ClaimCell`], whose state only a compare-and-swap changes and nothing
//! waits for:
//!
//! - The installation makes the cores' owner ([`Cores`]), which the adoption gives
//!   with the devices; each of its operations borrows the words (`Free → Lent → Free`) for a
//!   few register accesses and a bounded wait.
//! - `Free → Held(hart)` when a fatal path of `hart` takes them, for good;
//!   the same hart's path reaches them again, one call at a time. That
//!   compare-and-swap is the election of harts that fail at once: the
//!   loser never requests a stall, so two fatal harts never stall each
//!   other. A fatal path that finds the words lent (an operation of the
//!   cores' owner, or its own hart's path it interrupted) does not wait
//!   for them.
//!
//! A fatal path is the only one that gets a [`Fatal`]: [`fatal`] masks the
//! hart's interrupts before lending it, then halts if the path returns.
//! The path never returns to the code it interrupted. With it,
//! [`stop_the_world`] takes the words, stops every peer and confirms it:
//! the hardware's stall status, or a peer held in reset with its clock
//! gated. A stall the hardware does not confirm within [`STALL_POLLS`] is a
//! typed failure. The stop only prepares the chip's reset: the fatal path
//! keeps its record for the next boot and resets ([`software_reset`]).
//!
//! The stop gives no right to a block another owner holds. The stall status
//! says that the other hart issues no new instruction; no source states
//! that the bus transactions it issued before completed (ESP-IDF's
//! `hp_system_reg.h` defines only the status, and the ESP32-S31 TRM has no
//! HP-CPU chapter), so a write of the stopped hart may still reach a block
//! after the stop. Nor does the stop halt DMA engines or a debugger. The MAC's DMA
//! ends with the reset after it, which takes the modem down with the harts
//! (`HW_S31_ENDS_UNDER_A_STREAM_20261225`); until then its memory is this
//! program's still. The third core both leave: the bootstrap of every start
//! holds that core (`LpCore::hold`), and no image of ours starts it. A takeover of a held block needs a documented drain after the
//! stall, or one a stand run shows, and a revocation of the old owner's
//! accesses.
//!
//! UART0's function clock, which the boot ROM prints through, has its own
//! cell: the reset restores it even when it cannot hold the core-control
//! words.
//!
//! A fatal path that cannot hold the core-control words resets through the
//! watchdog: [`software_reset`] returns [`AwaitWatchdog`] after the console's
//! fatal note (if the block is free), and the path halts its masked hart
//! until the RTC watchdog, which stage two arms when it takes its watchdogs
//! (the family adoption driver), resets the chip; no second owner of the
//! words is made.

use core::{marker::PhantomData, sync::atomic::Ordering};

use oer_portable_machine_mmio::Placement;
use oer_portable_memory_placement::{Claim, ClaimCell, Held, HoldKey, Right};

use crate::system::root::rights::{CoreControl, Uart0Clock};
use oer_soc_espressif_family_boot::drivers::cores::{
    self as driver, CoreState, STALL_POLLS, Stopped, Unconfirmed,
};

use crate::system::platform::Hart1Grant;
use crate::system::platform::core_control::{CoreControlRegisters, Uart0ClockRegisters};
pub use crate::system::platform::{BOOT_HART, HARTS, Hart, SecondaryHart};

mod launch;
#[cfg(test)]
mod tests;

pub use launch::LaunchPermit;
pub use oer_soc_espressif_family_contracts_platform::{RomClock, SecondaryEntry};

/// Keeps a value on the hart that made it: not `Send`.
type ThisHart = PhantomData<*const ()>;

/// Every hart's fatal key in the cells, made from its index by the
/// constructor that refuses an index not below the cells' keys: a hart
/// without a key does not build.
const HART_KEYS: [HoldKey; HARTS] = {
    let [first, second] = Hart::ALL;
    match (HoldKey::new(first as u8), HoldKey::new(second as u8)) {
        (Ok(first), Ok(second)) => [first, second],
        _ => panic!("every hart has a fatal election key"),
    }
};

/// A fatal path's key of its hart in the cells.
pub(crate) const fn key(hart: Hart) -> HoldKey {
    *hart.at(&HART_KEYS)
}

/// The chip's core-control words, installed once by the reset root.
static CORE_CONTROL: ClaimCell<CoreControlRegisters, Right<CoreControl>> = ClaimCell::new();

/// UART0's function clock word, installed once by the reset root.
static UART0_CLOCK: ClaimCell<Uart0ClockRegisters, Right<Uart0Clock>> = ClaimCell::new();

/// Install the core-control words and UART0's clock word for the cores'
/// owner and the fatal paths, from the reset root, and make that owner. The
/// adoption calls it on the boot hart, where the owner stays (not `Send`).
pub(crate) fn install(
    (core_control, core_right): (CoreControlRegisters, Right<CoreControl>),
    (uart0_clock, uart0_right): (Uart0ClockRegisters, Right<Uart0Clock>),
) -> Cores {
    CORE_CONTROL.fill(core_right, core_control);
    UART0_CLOCK.fill(uart0_right, uart0_clock);
    Cores(PhantomData)
}

/// An impossible architectural identity, retained before resetting the image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    InvalidHart { raw: u32 },
}

fn current_hart() -> Result<Hart, Fault> {
    #[cfg(target_arch = "riscv32")]
    let raw = crate::system::platform::word(oer_portable_machine_riscv::hart_id());
    #[cfg(not(target_arch = "riscv32"))]
    let raw = BOOT_HART as u32;
    Hart::new(raw).map_err(|invalid| Fault::InvalidHart { raw: invalid.raw })
}

/// Why the cores' owner did not run an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoresError {
    /// A fatal path holds the words for good.
    Stopped,
    /// The hardware did not confirm the request within [`STALL_POLLS`].
    Unconfirmed,
}

impl CoresError {
    /// The step's code and its observations, for the retained record. The codes that are
    /// missing named refusals that are gone: an older record may hold them.
    pub const fn observations(self) -> [u32; 3] {
        match self {
            Self::Stopped => [2, 1, 0],
            Self::Unconfirmed => [6, 0, 0],
        }
    }
}

/// The cores' owner: secondary status, park, stall and run requests. One exists per
/// image: the installation of the words makes it, and the adoption gives it with the
/// devices. It never leaves the boot hart (not `Send`).
pub struct Cores(ThisHart);

impl Cores {
    /// MEASURE (770/17): they are read.
    pub fn timeouts(&mut self) -> [u32; 2] {
        self.operate(|words| words.timeouts())
            .unwrap_or([u32::MAX; 2])
    }

    /// MEASURE (770/9): the timeouts of the harts' buses are cleared.
    pub fn clear_timeouts(&mut self) {
        let _ = self.operate(|words| words.clear_timeouts());
    }

    fn operate<T>(
        &mut self,
        operation: impl FnOnce(&mut CoreControlRegisters) -> T,
    ) -> Result<T, CoresError> {
        operate(&CORE_CONTROL, operation)
    }

    /// How a secondary hart stands: held in reset with its clock gated, stalled by the
    /// hardware's report, or neither.
    ///
    /// # Errors
    /// A fatal path holds the words.
    pub fn status(&mut self, hart: SecondaryHart) -> Result<CoreState, CoresError> {
        self.operate(|words| driver::state(words, hart))
    }

    /// Park a secondary hart as ESP-IDF's single-core start does: request its stall,
    /// then gate its clocks and hold it in its global reset.
    ///
    /// # Errors
    /// A fatal path holds the words.
    pub fn park(&mut self, hart: SecondaryHart) -> Result<(), CoresError> {
        self.operate(|words| driver::park(words, hart))
    }

    /// Stall a secondary hart and wait for the hardware to confirm it.
    ///
    /// # Errors
    /// A fatal path holds the words, or the hardware did not confirm the stall within [`STALL_POLLS`].
    pub fn stall(&mut self, hart: SecondaryHart) -> Result<(), CoresError> {
        self.operate(|words| driver::stall(words, hart.hart(), STALL_POLLS))?
            .map_err(|Unconfirmed| CoresError::Unconfirmed)
    }

    /// Start hart 1 in `entry`, the staged runtime's generated entry of it, consuming the
    /// root's one-shot `permit`: the ROM's wake stub word cleared, every route of the
    /// hart's bank closed, then the hart released, its boot word written last. It gives
    /// the hart's interrupt grant. The caller retires the boot word
    /// ([`Self::retire_boot_word`]) once the hart reports its entry.
    ///
    /// # Errors
    /// A fatal path holds the words, or the hardware did not confirm the run within
    /// [`STALL_POLLS`]: the hart has no clock and no boot word then.
    #[inline(never)]
    pub fn start_secondary(
        &mut self,
        permit: LaunchPermit,
        entry: SecondaryEntry,
    ) -> Result<Hart1Grant, CoresError> {
        launch::start_with(&CORE_CONTROL, permit, entry)
    }

    /// Clear the started hart's boot word, so the ROM cannot enter its entry a second time.
    ///
    /// # Errors
    /// A fatal path holds the words.
    pub fn retire_boot_word(&mut self) -> Result<(), CoresError> {
        launch::retire_with(&CORE_CONTROL)
    }

    /// Have a hart that locks stand where it did, whichever it is, instead of its own reset,
    /// which the loader switches on at each start: a watchdog has to end it.
    ///
    /// # Errors
    /// A fatal path holds the words.
    pub fn leave_lock_ups_to_the_watchdog(&mut self) -> Result<(), CoresError> {
        self.operate(CoreControlRegisters::clear_lock_up_resets)
    }

    /// Let a secondary hart run and wait for the hardware to report it no longer
    /// stalled.
    ///
    /// # Errors
    /// A fatal path holds the words, or the hardware did not confirm the run within [`STALL_POLLS`].
    pub fn run(&mut self, hart: SecondaryHart) -> Result<(), CoresError> {
        self.operate(|words| driver::run(words, hart.hart(), STALL_POLLS))?
            .map_err(|Unconfirmed| CoresError::Unconfirmed)
    }
}

/// Run `operation` on the words of `cell`, as the cores' owner.
fn operate<W, G, T>(
    cell: &ClaimCell<W, G>,
    operation: impl FnOnce(&mut W) -> T,
) -> Result<T, CoresError> {
    // The owner is made by the installation and borrowed whole by each operation: what
    // refuses is a fatal path, which keeps the words.
    cell.lend(operation).map_err(|_| CoresError::Stopped)
}

/// Proof that this hart runs a fatal path: interrupts were masked at entry,
/// it never returns to the code it interrupted, and it stays on this hart (not
/// `Send`). Only [`fatal`] makes one, and the proof does not leave the
/// closure it is lent to.
pub struct Fatal<'a> {
    hart: Result<Hart, Fault>,
    _path: PhantomData<fn(&'a ()) -> &'a ()>,
    _hart: ThisHart,
}

impl Fatal<'_> {
    /// The hart that fails.
    pub const fn hart(&self) -> Result<Hart, Fault> {
        self.hart
    }
}

/// Mask this hart (the CLIC threshold at its maximum, then `mstatus.MIE`
/// clear), lend `fatal_path` its proof, then halt if it returns. The path
/// keeps interrupts masked while preparing its record and reset. This is
/// a correctness requirement; the proof grants no peripheral takeover.
pub fn fatal(fatal_path: impl for<'a> FnOnce(Fatal<'a>)) -> ! {
    fatal_with(
        mask_threshold,
        disable_interrupts,
        current_hart,
        fatal_path,
        halt,
    )
}

/// The CLIC threshold at its maximum. Functions of this module rather than
/// closures of [`fatal`]: a closure of a generic function is a type of each
/// instance, and these keep one body for every fatal path.
fn mask_threshold() {
    #[cfg(target_arch = "riscv32")]
    let _ = oer_portable_machine_riscv::mask_interrupt_threshold();
}

/// `mstatus.MIE` clear.
fn disable_interrupts() {
    #[cfg(target_arch = "riscv32")]
    oer_portable_machine_riscv::disable_interrupts();
}

/// The terminal wait.
#[expect(
    clippy::infinite_loop,
    reason = "the terminal wait: it returns `Infallible`, the type the fatal path's halt parameter takes"
)]
fn halt() -> core::convert::Infallible {
    #[cfg(target_arch = "riscv32")]
    oer_portable_machine_riscv::disable_interrupts();
    loop {
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::wait_for_interrupt();
        #[cfg(not(target_arch = "riscv32"))]
        #[expect(
            clippy::disallowed_methods,
            reason = "the host has no WFI; this fatal path is terminal"
        )]
        core::hint::spin_loop();
    }
}

/// Keep the mask, record/reset and terminal wait in order; host tests supply
/// a local hart model and a terminal observer.
fn fatal_with<M: FnOnce(), D: FnOnce(), I: FnOnce() -> Result<Hart, Fault>>(
    mask_threshold: M,
    disable_interrupts: D,
    identify: I,
    fatal_path: impl for<'a> FnOnce(Fatal<'a>),
    halt: impl FnOnce() -> core::convert::Infallible,
) -> ! {
    let hart = masked(mask_threshold, disable_interrupts, identify);
    fatal_path(Fatal {
        hart,
        _path: PhantomData,
        _hart: PhantomData,
    });
    match halt() {}
}

/// Mask, then identify the hart: one body for every fatal path of the image.
#[inline(never)]
fn masked<M: FnOnce(), D: FnOnce(), I: FnOnce() -> Result<Hart, Fault>>(
    mask_threshold: M,
    disable_interrupts: D,
    identify: I,
) -> Result<Hart, Fault> {
    mask_threshold();
    disable_interrupts();
    // No access of the fatal path moves before the mask.
    core::sync::atomic::compiler_fence(Ordering::SeqCst);
    identify()
}

/// Why a fatal path did not stop the world.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopError {
    InvalidHart {
        raw: u32,
    },
    /// The reset root installed no core-control words.
    NotInstalled,
    /// The other hart's fatal path holds the core-control words: it stops
    /// this hart.
    Lost,
    /// The words are lent: to an operation of the cores' owner, which this
    /// path may have interrupted, or to this hart's own fatal path it
    /// interrupted. It is not waited for.
    Busy,
    /// This hart's fatal path took the words before: a second stop.
    Reentered,
    /// The hardware did not confirm the other hart's stall within
    /// [`STALL_POLLS`]: a hart that waits for an interrupt is told as stalled only once it is woken,
    /// and stands all the same. SOURCE: `HW_S31_STALL_OF_A_HART_IN_WFI_20261229`.
    Unconfirmed,
}

/// The other hart stopped for the chip's reset: this hart's interrupts are
/// masked and the other hart is confirmed stopped. It prepares the reset
/// and gives no right to a block another owner holds: the stop does not
/// show that the other hart's bus transactions completed. It stays in its
/// fatal path, on its hart (not `Send`).
pub struct StopTheWorld<'a> {
    /// MEASURE (770/9): `HP_CORE_TIMEOUT_INT_RAW` and `HP_CORE_IBUS_TIMEOUT_CONF`.
    timeouts: [u32; 2],
    hart: Hart,
    stopped: [Option<Stopped>; HARTS],
    _path: PhantomData<fn(&'a ()) -> &'a ()>,
    _hart: ThisHart,
}

impl StopTheWorld<'_> {
    pub(crate) const fn timeouts(&self) -> [u32; 2] {
        self.timeouts
    }

    /// The hart of the fatal path.
    pub const fn hart(&self) -> Hart {
        self.hart
    }

    /// How a selected peer was found stopped.
    pub const fn stopped(&self, hart: Hart) -> Option<Stopped> {
        *hart.at(&self.stopped)
    }
}

/// Stop the world from `fatal`'s path before its reset: hold the
/// core-control words for good, then stop the other hart and confirm it.
/// The path resets with the same proof afterwards ([`software_reset`]).
///
/// # Errors
/// [`StopError`]: no words are installed, the other hart's fatal path or the
/// cores' owner holds them, this hart stopped the world before, or the other
/// hart's stall was not confirmed. The caller keeps its record and resets
/// all the same.
pub fn stop_the_world<'a>(fatal: &Fatal<'a>) -> Result<StopTheWorld<'a>, StopError> {
    let hart = fatal
        .hart
        .map_err(|Fault::InvalidHart { raw }| StopError::InvalidHart { raw })?;
    let stopped = stop_with(&CORE_CONTROL, hart, STALL_POLLS)?;
    // MEASURE (770/9).
    let timeouts = CORE_CONTROL
        .hold(key(hart), |words| words.timeouts())
        .map_or([0; 2], |held| held.value);
    Ok(StopTheWorld {
        hart,
        stopped,
        timeouts,
        _path: PhantomData,
        _hart: PhantomData,
    })
}

fn stop_with<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement, G>(
    cell: &ClaimCell<CoreControlRegisters<P, Q, R, S, T>, G>,
    hart: Hart,
    polls: u32,
) -> Result<[Option<Stopped>; HARTS], StopError> {
    match cell.hold(key(hart), |words| driver::stop_other(words, hart, polls)) {
        Ok(Held { value, first: true }) => value.map_err(|Unconfirmed| StopError::Unconfirmed),
        Ok(Held { first: false, .. }) => Err(StopError::Reentered),
        Err(Claim::Empty) => Err(StopError::NotInstalled),
        Err(Claim::Lent) => Err(StopError::Busy),
        Err(Claim::Kept) => Err(StopError::Lost),
    }
}

/// A fatal path that could not prepare the chip's reset: the other hart's
/// fatal path or a lent borrow holds the core-control words, or none are
/// installed. The path halts its masked hart, without returning to the code
/// it interrupted, until an armed watchdog resets the chip.
#[must_use = "the path halts its masked hart until a watchdog resets the chip"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AwaitWatchdog {
    /// Why the words could not be held.
    pub reason: StopError,
    /// Whether UART0's clock was restored for the boot ROM.
    pub rom_clock: RomClock,
}

/// Reset the chip from `fatal`'s path, as the boot ROM expects it: UART0's
/// clock restored, no boot address for hart 1, the other hart reset and
/// stalled, then the system reset trigger and a terminal interrupt wait.
/// UART0's clock has its own cell, so every path restores it unless the other
/// hart's fatal path took it first to restore it itself.
///
/// A path that cannot hold the core-control words returns
/// [`AwaitWatchdog`]: its hart then halts, masked, until an armed watchdog
/// resets the chip. No second owner of the words is made.
#[expect(
    clippy::infinite_loop,
    reason = "after the reset trigger the hart waits for the reset; the path that cannot reset returns `AwaitWatchdog`"
)]
pub fn software_reset(fatal: Fatal<'_>) -> AwaitWatchdog {
    let (rom_clock, reset) = match fatal.hart {
        Ok(hart) => (
            restore_uart0_with(&UART0_CLOCK, hart),
            reset_with(&CORE_CONTROL, hart),
        ),
        Err(Fault::InvalidHart { raw }) => {
            // HW_PANIC_SOURCE: invalid-hart
            // An invalid identity grants no keyed hart authority. Seal free owners
            // permanently; a lent/held owner is never taken over.
            (
                restore_uart0_sealed_with(&UART0_CLOCK),
                reset_sealed_with(&CORE_CONTROL, raw),
            )
        }
    };
    match reset {
        Ok(()) => loop {
            #[cfg(target_arch = "riscv32")]
            oer_portable_machine_riscv::wait_for_interrupt();
            #[cfg(not(target_arch = "riscv32"))]
            #[expect(
                clippy::disallowed_methods,
                reason = "the host has no WFI; this reset path is terminal"
            )]
            core::hint::spin_loop();
        },
        Err(reason) => AwaitWatchdog { reason, rom_clock },
    }
}

/// Restore UART0's clock for the boot ROM if `hart` holds the word.
fn restore_uart0_with<P: Placement, G>(
    cell: &ClaimCell<Uart0ClockRegisters<P>, G>,
    hart: Hart,
) -> RomClock {
    match cell.hold(key(hart), |clock| clock.restore_uart0_clock()) {
        Ok(Held { value: (), .. }) => RomClock::Restored,
        Err(Claim::Empty | Claim::Lent | Claim::Kept) => RomClock::NotRestored,
    }
}

/// The same for a path without a hart's key, which seals the word if it is free.
fn restore_uart0_sealed_with<P: Placement, G>(
    cell: &ClaimCell<Uart0ClockRegisters<P>, G>,
) -> RomClock {
    match cell.seal(|clock| clock.restore_uart0_clock()) {
        Ok(()) => RomClock::Restored,
        Err(Claim::Empty | Claim::Lent | Claim::Kept) => RomClock::NotRestored,
    }
}

/// Prepare and trigger the reset holding the words, or say why they
/// could not be held.
fn reset_with<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement, G>(
    cell: &ClaimCell<CoreControlRegisters<P, Q, R, S, T>, G>,
    hart: Hart,
) -> Result<(), StopError> {
    match cell.hold(key(hart), |words| {
        // Nothing of ours touches a register of the caches from here on: a hart reset in the
        // middle of a write-back may leave their sync engine busy, and an access of it then
        // faults. SOURCE: ESP-IDF e221483ac59f, the S31's `system_internal.c`, which waits
        // for the engine before the pulse.
        driver::prepare_reset(words, hart);
        words.order_accesses();
        words.request_system_reset();
    }) {
        Ok(Held { value: (), .. }) => Ok(()),
        Err(Claim::Empty) => Err(StopError::NotInstalled),
        Err(Claim::Lent) => Err(StopError::Busy),
        Err(Claim::Kept) => Err(StopError::Lost),
    }
}

/// Seal a free owner without manufacturing a valid hart's election key.
fn reset_sealed_with<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement, G>(
    cell: &ClaimCell<CoreControlRegisters<P, Q, R, S, T>, G>,
    raw: u32,
) -> Result<(), StopError> {
    cell.seal(|words| {
        driver::clear_boot_addresses(words);
        words.order_accesses();
        words.request_system_reset();
    })
    .map_err(|_| StopError::InvalidHart { raw })
}
