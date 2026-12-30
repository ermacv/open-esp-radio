#![no_std]
#![forbid(unsafe_code)]
//! The Espressif family's platform contracts. A chip HAL implements them on
//! its own types, so family crates name a contract, never a chip, and the
//! dependency runs from the chip to the family.
//!
//! The HAL also selects its chip through this package's chip feature (an id
//! of `oer_build_chip_facts::tracked::ids`), which enables no dependency. The
//! build script then generates the chip's hart geometry ([`HARTS`],
//! [`BOOT_HART`], the checked [`Hart`]) with the PAC's generator over the
//! same facts and publishes the id as this package's `chip` metadata. A
//! build without a chip has no geometry, no [`Platform`] and no
//! [`ExecutorPlatform`].
//!
//! The contracts:
//!
//! - [`EarlyLog`]: the early console writer, as who says a line is lent it, and [`EarlyFrames`],
//!   as who has its clock and the name of its texts;
//! - [`Platform`]: the fatal path's mask and proof, the stop of every other
//!   hart, what the chip reads after an exception and its software reset;
//! - [`ExecutorPlatform`]: what the executor has of the chip: each hart's own software
//!   interrupt line ([`SoftwareLine`], [`HartLine`]) with its source, the counter's owner
//!   (the binding requires its family driver's latch atoms) and the debugger's read;
//! - [`LevelTaskLine`], [`LevelWait`] and [`LevelRun`]: what a driver that
//!   owns a level task needs of its line, and what the task's future needs
//!   of its level (the raise of the task below, the wait for its next
//!   entry);
//! - [`SecondaryStart`]: the release of a secondary hart into the staged
//!   runtime's generated entry ([`SecondaryEntry`]), consuming the root's
//!   one-shot launch permit, the retirement of its ROM boot word and the
//!   hand-over of its interrupt grant, which only the hart itself makes into
//!   its controller.

#[cfg(chip_geometry)]
use oer_portable_machine_mmio::SourceNumber;
use oer_protocols_host_link_line::EarlyLine;
use oer_protocols_host_link_wire::{Before, CrashStack, Stage, Stamp};

#[cfg(chip_geometry)]
use oer_portable_memory_placement::Single;
#[cfg(chip_geometry)]
use oer_soc_espressif_family_interrupt_table::Unserved;

mod level;
pub use level::{LevelRun, LevelTaskLine, LevelWait};

pub use oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry;

#[cfg(chip_geometry)]
mod geometry {
    include!(concat!(env!("OUT_DIR"), "/geometry.rs"));
}
#[cfg(chip_geometry)]
pub use geometry::{
    BOOT_HART, DEBUG_TRIGGER_OCTETS, DEBUG_TRIGGERS, EXCEPTION_FRAMES, HARTS, Hart, InvalidHart,
    SecondaryHart,
};

/// What became of one record of an early writer. Only [`Written::Whole`]
/// acknowledges the record: the FIFO took every octet and its sending was
/// started (the host's receipt is not observed). Another keeps
/// whatever the record reports, such as a retained diagnostic, for a later
/// attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "only a whole record acknowledges what it reports"]
pub enum Written {
    /// Every octet is in the FIFO and on its way.
    Whole,
    /// The FIFO took a part of it at the most; the rest was dropped.
    Cut,
}

impl Written {
    /// Whether the record went out whole.
    pub const fn is_whole(self) -> bool {
        matches!(self, Self::Whole)
    }
}

/// The early writer itself, which knows neither the time nor the name of its image's texts: who
/// lends it on as an [`EarlyLog`] says both.
pub trait EarlyFrames {
    /// Say `line`, which was said `at`, within one wait for room. Where it is the image's first,
    /// or a line before it was lost, `stage` goes before it, and with it the word of the loss:
    /// what was lost may be the frame that named the texts.
    fn line(&mut self, stage: Stage, at: Stamp, line: &EarlyLine) -> Written;
    /// As [`line`](Self::line), of the line that ends the start, which is said again and again:
    /// `stage` goes before it always, for who begins to read there, and one that is cut counts
    /// for no lost line, since the same comes behind it.
    fn last(&mut self, stage: Stage, at: Stamp, line: &EarlyLine) -> Written;
    /// What the next writer of this start goes on from.
    fn before(&self) -> Before;
}

/// The early writer, as who says the lines of a start is lent it. The answer says what
/// became of the line: a caller acknowledges what it reports, such as a retained record, only
/// of a whole one.
pub trait EarlyLog {
    /// Say `line` now.
    fn line(&mut self, line: &EarlyLine) -> Written;
}

/// The early writer of a program's start, which says how the last start ended.
pub trait EndLog: EarlyLog {
    /// Say what an exception left on its stack.
    fn crash_stack(&mut self, stack: &CrashStack<'_>) -> Written;
}

/// One software interrupt line: one level bit that wakers raise from every
/// context and the line's handler lowers.
pub trait SoftwareLine {
    /// Raise the line after the caller's published facts: every memory write
    /// before the call is ordered before the raise (`fence w, o`), and the
    /// raise has reached the interrupt matrix when this returns.
    fn raise(&self);
    /// Lower the line before the facts its raises announced are taken: every
    /// memory access after the call is ordered after it (`fence o, rw`).
    fn lower(&self);
}

/// A hart's own software interrupt line, with the one right to the cell in which its
/// raisers find it: its executor is made of it.
#[must_use = "without its line a hart is woken by nobody"]
pub struct HartLine<L, R> {
    pub line: L,
    pub right: R,
}

/// A fatal path that could not prepare the chip's reset: its hart halts,
/// masked, until an armed watchdog resets the chip.
#[must_use = "the path halts its masked hart until a watchdog resets the chip"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AwaitWatchdog<E> {
    /// Why the reset could not be prepared.
    pub reason: E,
    /// What came of the clock that the boot ROM needs behind the watchdog's reset.
    pub rom_clock: RomClock,
}

/// Whether a fatal path gave the boot ROM's console its clock back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RomClock {
    Restored,
    /// Nobody gave this path the clock's word: another path holds it, which restores it itself, or
    /// it is lent, or was never installed. The ROM may find the clock as the program left it.
    NotRestored,
}

/// The fatal path's primitives: the mask of the failing hart and its proof,
/// the stop of every other hart, what the chip reads of its interrupt blocks after an
/// exception and the chip's software reset. The family's
/// staged runtime keeps the policy (what a path records and when it resets);
/// the chip HAL holds the proof and the owned words.
#[cfg(chip_geometry)]
pub trait Platform: 'static {
    /// Proof that this hart runs a fatal path with its interrupts masked;
    /// it stays on its hart and in the closure it is lent to.
    type Fatal<'a>;
    /// Every other hart stopped for the chip's reset, under a fatal path.
    type Stop<'a>;
    /// Why a fatal path did not stop the world.
    type StopError: Copy;
    /// What the chip reads of its interrupt blocks after an exception, as retained memory
    /// holds it.
    type Observed: bytemuck::NoUninit;

    /// Mask this hart's interrupts, lend `path` its proof, then halt if it
    /// returns.
    fn fatal(path: impl for<'a> FnOnce(Self::Fatal<'a>)) -> !;

    /// The hart that fails, or the raw identity that names no hart.
    ///
    /// # Errors
    ///
    /// [`InvalidHart`] when the architectural identity is outside the
    /// chip's geometry.
    fn fatal_hart(fatal: &Self::Fatal<'_>) -> Result<Hart, InvalidHart>;

    /// Stop every other hart before the chip's reset and confirm it.
    ///
    /// # Errors
    ///
    /// [`Self::StopError`] when the stop could not be taken or confirmed;
    /// the path records and resets all the same.
    fn stop_the_world<'a>(fatal: &Self::Fatal<'a>) -> Result<Self::Stop<'a>, Self::StopError>;

    /// The address of the instruction whose access raised the exception of cause `mcause`, where
    /// the trap's `mepc` is not that one: a hart may be told of a refused load or store only
    /// behind later instructions. None where `mepc` is exact, or the chip does not know better.
    /// It is asked before the exception's record is written, on the hart that took it: it waits
    /// for nothing and touches no cached data.
    fn failed_access(mcause: u32) -> Option<u32>;

    /// Read the interrupt blocks after an exception, whose record is retained by then, under
    /// `stop` or without it. The path writes the value beside that record. It waits for
    /// nothing and touches no cached data; a fault inside it locks the hart and leaves the
    /// record.
    fn observe(stop: Result<&Self::Stop<'_>, Self::StopError>) -> Self::Observed;

    /// Close the line whose interrupt was `entered`, and mark it in the platform's
    /// diagnostic record: the answer to an interrupt of a line that the image's table has no
    /// row for. The line stays closed. The runtime's one entry of such lines alone has the
    /// witness.
    fn close_unserved(entered: &Unserved<'_>);

    /// Reset the chip from `fatal`'s path. It returns only when the reset
    /// could not be prepared and is left to the armed watchdog.
    fn software_reset(fatal: Self::Fatal<'_>) -> AwaitWatchdog<Self::StopError>;
}

/// A secondary hart's release, which the staged runtime's launch orders
/// around its handshake. The chip HAL closes the hart's interrupt routes and
/// releases it into `entry`, consuming
/// the root's one-shot `Permit`; the runtime then waits for the entry, retires
/// the boot word and acknowledges. No other path starts a hart.
#[cfg(chip_geometry)]
pub trait SecondaryStart: Platform {
    /// The secondary hart it starts.
    const HART: u8;
    /// The cores' owner, on the boot hart.
    type Cores;
    /// The root's one-shot authority to launch the hart.
    type Permit;
    /// What the hardware did not do, with its observations.
    type StartError: Copy;
    /// The started hart's interrupt grant: its route bank and its own local
    /// interrupt controller's parts, inert until the hart makes its
    /// controller from them.
    type Interrupts: Send;
    /// The proof that code runs on the hart whose grant this platform releases.
    type OnHart;
    /// A secondary hart's interrupt controller, which only that hart makes
    /// and which never leaves it.
    type Controller;

    /// Release the hart into `entry`, its generated one, and give its interrupt grant;
    /// the boot word is written last.
    ///
    /// # Errors
    ///
    /// The hardware did not confirm a step, or a fatal path holds the words: the hart has
    /// no boot word.
    fn release(
        cores: &mut Self::Cores,
        permit: Self::Permit,
        entry: SecondaryEntry,
    ) -> Result<Self::Interrupts, Self::StartError>;

    /// Clear the released hart's boot word, so the ROM cannot enter the hart's entry
    /// again.
    ///
    /// # Errors
    ///
    /// A fatal path holds the words.
    fn retire_boot_word(cores: &mut Self::Cores) -> Result<(), Self::StartError>;

    /// A refused step's code and observations, for the retained record.
    fn observations(error: Self::StartError) -> [u32; 3];

    /// Make the hart's interrupt controller from its grant, for the proof that
    /// the code runs on that hart: its local controller is reachable only from
    /// its own hart.
    fn controller(interrupts: Self::Interrupts, hart: Self::OnHart) -> Self::Controller;
}

/// The executor's platform: each hart's own software interrupt line with its source, the
/// counter, the debugger's read of a checked hart, and the rights by which what every
/// context reads is given once. No vendor interrupt enum or singleton crosses this
/// boundary.
#[cfg(chip_geometry)]
pub trait ExecutorPlatform {
    /// Software interrupt line 0, by which hart 0's executor is woken from any hart.
    type Line0: SoftwareLine + Sync + 'static;
    /// Its source.
    const SOURCE0: SourceNumber;
    /// The one right to the cell in which its raisers find it.
    type Line0Right: Single + 'static;
    /// Software interrupt line 1, hart 1's.
    type Line1: SoftwareLine + Sync + 'static;
    /// Its source.
    const SOURCE1: SourceNumber;
    /// The one right to its cell.
    type Line1Right: Single + 'static;
    /// The counter's owner, shared by every context. The executor binding
    /// requires its family timer driver's latch port on this owner.
    type Counter: Sync + 'static;
    /// The one right to the cell in which every clock finds the counter.
    type CounterRight: Single + 'static;
    /// Whether a debugger is attached to `hart`: a wait for an interrupt
    /// would stall its access.
    fn debugger_connected(hart: Hart) -> bool;
}
