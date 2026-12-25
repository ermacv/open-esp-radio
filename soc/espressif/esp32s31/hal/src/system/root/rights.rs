//! What the root spends the first of the program's rights on: the places and the
//! cells of this crate that the root fills once.
//!
//! The first right is the chip's own, by which the PAC gives its partitions. The
//! second is the interrupt table's ([`TableRight`]), whose tokens the program's start
//! takes. The rest of the series is the program's.

use oer_portable_memory_placement::{Next, Program, Right, Rights};
use oer_soc_espressif_family_interrupt_table::TableRight;

/// The place of the harts' pending and enable bytes.
pub(crate) type PendingBytes = Next<TableRight>;
/// The console's parts, for the early writer, the fatal note and the driver.
pub(crate) type ConsoleParts = Next<PendingBytes>;
/// The core-control words, for the cores' owner and the fatal paths.
pub(crate) type CoreControl = Next<ConsoleParts>;
/// UART0's clock word, for the fatal paths.
pub(crate) type Uart0Clock = Next<CoreControl>;
/// Each hart's debug status.
pub(crate) type DebugStatus = Next<Uart0Clock>;
/// Every hart's pending sources.
pub(crate) type PendingSources = Next<DebugStatus>;

/// Every hart's enable bytes, by which the entry of a line without a row closes it.
pub(crate) type UnservedLines = Next<PendingSources>;

/// Hart 0's software line, for who wakes its executor.
pub type Cpu0Line = Next<UnservedLines>;
/// Hart 1's.
pub type Cpu1Line = Next<Cpu0Line>;
/// The system timer's counter, for every clock.
pub type ClockCounter = Next<Cpu1Line>;

/// What is handed to hart 1 at its bring-up.
pub type Hart1Mail = Next<ClockCounter>;
/// What crosses between a program and hart 1.
pub type Hart1Work = Next<Hart1Mail>;

/// The first right the root leaves to its program.
pub type ProgramRight = Next<Hart1Work>;
/// The rights the root leaves to its program.
pub type ProgramRights = Rights<ProgramRight>;

/// The program's rights, told apart.
pub(super) struct Told {
    pub(super) chip: Right<Program>,
    pub(super) table: Right<TableRight>,
    pub(super) pending_bytes: Right<PendingBytes>,
    pub(super) console: Right<ConsoleParts>,
    pub(super) core_control: Right<CoreControl>,
    pub(super) uart0_clock: Right<Uart0Clock>,
    pub(super) debug_status: Right<DebugStatus>,
    pub(super) pending_sources: Right<PendingSources>,
    pub(super) unserved_lines: Right<UnservedLines>,
    pub(super) cpu0_line: Right<Cpu0Line>,
    pub(super) cpu1_line: Right<Cpu1Line>,
    pub(super) clock_counter: Right<ClockCounter>,
    pub(super) hart1_mail: Right<Hart1Mail>,
    pub(super) hart1_work: Right<Hart1Work>,
    pub(super) program: ProgramRights,
}

impl Told {
    pub(super) const fn of(rights: Rights<Program>) -> Self {
        let (chip, rights) = rights.next();
        let (table, rights) = rights.next();
        let (pending_bytes, rights) = rights.next();
        let (console, rights) = rights.next();
        let (core_control, rights) = rights.next();
        let (uart0_clock, rights) = rights.next();
        let (debug_status, rights) = rights.next();
        let (pending_sources, rights) = rights.next();
        let (unserved_lines, rights) = rights.next();
        let (cpu0_line, rights) = rights.next();
        let (cpu1_line, rights) = rights.next();
        let (clock_counter, rights) = rights.next();
        let (hart1_mail, rights) = rights.next();
        let (hart1_work, program) = rights.next();
        Self {
            chip,
            table,
            pending_bytes,
            console,
            core_control,
            uart0_clock,
            debug_status,
            pending_sources,
            unserved_lines,
            cpu0_line,
            cpu1_line,
            clock_counter,
            hart1_mail,
            hart1_work,
            program,
        }
    }
}
