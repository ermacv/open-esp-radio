//! The program's rights as the root spends them: the chip's own, the interrupt table's, those
//! of the platform's places and cells
//! ([`rights`](oer_soc_espressif_esp32s31_platform::rights)), and its own. The rest of the series is the program's.

use oer_portable_memory_placement::{Next, Program, Right, Rights};
use oer_soc_espressif_esp32s31_platform::rights::{
    ClockCounter, CoreControl, Cpu0Line, Cpu1Line, DebugStatus, PendingBytes, PendingSources,
    Uart0Clock, UnservedLines,
};
use oer_soc_espressif_family_interrupt_table::TableRight;

/// What is handed to hart 1 at its bring-up.
pub type Hart1Mail = Next<ClockCounter>;
/// What crosses between a program and hart 1.
pub type Hart1Work = Next<Hart1Mail>;

/// What the console's handler tells its stream.
pub type ConsoleEvents = Next<Hart1Work>;

/// The first right the root leaves to its program.
pub type ProgramRight = Next<ConsoleEvents>;
/// The rights the root leaves to its program.
pub type ProgramRights = Rights<ProgramRight>;

/// The program's rights, told apart.
pub(super) struct Told {
    pub(super) chip: Right<Program>,
    pub(super) table: Right<TableRight>,
    pub(super) pending_bytes: Right<PendingBytes>,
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
    pub(super) console_events: Right<ConsoleEvents>,
    pub(super) program: ProgramRights,
}

impl Told {
    pub(super) const fn of(rights: Rights<Program>) -> Self {
        let (chip, rights) = rights.next();
        let (table, rights) = rights.next();
        let (pending_bytes, rights) = rights.next();
        let (core_control, rights) = rights.next();
        let (uart0_clock, rights) = rights.next();
        let (debug_status, rights) = rights.next();
        let (pending_sources, rights) = rights.next();
        let (unserved_lines, rights) = rights.next();
        let (cpu0_line, rights) = rights.next();
        let (cpu1_line, rights) = rights.next();
        let (clock_counter, rights) = rights.next();
        let (hart1_mail, rights) = rights.next();
        let (hart1_work, rights) = rights.next();
        let (console_events, program) = rights.next();
        Self {
            chip,
            table,
            pending_bytes,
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
            console_events,
            program,
        }
    }
}
