//! What a boot observes about itself and about the boot before it.
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// Platform reset classification, independent of radio protocol resets.
/// [`BootEvidence::raw_reset_reason`] keeps the chip's own code, so a reason
/// this classification merges or does not name is never lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum ResetReason {
    Other,
    Software,
    MainWatchdog1,
    /// Power-on, which on some chips also covers a brownout or super
    /// watchdog; an end that was recorded tells them apart.
    PowerOn,
    Brownout,
    /// A glitch of the supply, seen by a detector of its own.
    PowerGlitch,
    MainWatchdog0,
    RtcWatchdog,
    SuperWatchdog,
    /// The USB Serial/JTAG controller's JTAG or UART side reset the core.
    UsbSerialJtag,
    /// A JTAG debugger reset the CPU.
    Jtag,
    /// An exception inside the exception handler.
    CpuLockup,
}

/// Observed cause of the boot identified by the enclosing envelope, and what
/// the previous boot left behind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct BootEvidence {
    pub reset_reason: ResetReason,
    /// The chip's reset reason code; 0 when the target did not report one.
    pub raw_reset_reason: u8,
    /// How the start before this one ended.
    pub end: End,
    /// The starts since the last one that called itself well, this one among them.
    pub starts: u32,
}

/// The octets of a stage's, a fault's and an end's name.
pub const END_NAME: usize = 32;

/// How a start ended, as the retained memory of the chip tells the next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum End {
    /// Nothing says: a watchdog, the supply, a lock-up before any record was whole.
    Unrecorded,
    /// Before its program: in the bootstrap, at this stage.
    Bootstrap {
        stage: heapless::String<END_NAME>,
    },
    Panic(PlatformPanic),
    Exception(ExceptionFault),
    /// On a hart the chip does not have.
    InvalidHart {
        raw: u32,
    },
    /// A named fault of the platform's, with its four words.
    Fault {
        name: heapless::String<END_NAME>,
        hart: u32,
        observations: [u32; 4],
    },
    /// A step of its start refused.
    Refused {
        reason: heapless::String<END_NAME>,
    },
    /// The running program ended by a fault of its own.
    Program {
        reason: heapless::String<END_NAME>,
    },
    /// The program restarted the chip by its own word.
    Restart,
}

/// The platform panic entry's record of the previous boot's panic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct PlatformPanic {
    pub hart: u8,
    /// The panic ran on the hart's interrupt stack.
    pub in_interrupt: bool,
    /// The interrupted instruction, when [`Self::in_interrupt`].
    pub interrupted_pc: Option<u32>,
    /// The end of the location's file path, as recorded.
    pub file: heapless::String<48>,
    pub line: u32,
    pub column: u32,
}

/// The previous boot took a CPU exception.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct ExceptionFault {
    /// The registers as the trap left them, retained before the fatal path
    /// stopped the other hart.
    pub trap: TrapState,
    /// What the image's exception hook read after that stop; `None` when
    /// the image's hook reads nothing, or its path ended before that was whole. A source may have become pending, or
    /// a route changed, between the trap and these reads.
    pub observed: Option<TrapObservation>,
}

/// A hart's trap registers at the trap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct TrapState {
    pub hart: u8,
    pub mcause: u32,
    pub mepc: u32,
    pub mtval: u32,
    pub ra: u32,
    pub sp: u32,
    pub mscratch: u32,
}

/// The interrupt controller as an exception hook read it after the trap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct TrapObservation {
    /// Whether the other hart was stopped for the reads; without the stop
    /// no route or line is read.
    pub stopped: bool,
    pub mtvec: u32,
    pub mtvt: u32,
    /// The sources pending on the trapping hart, one bit each.
    pub pending: [u32; TRAP_SOURCE_WORDS],
    /// For an interrupt of a line without a handler, that line; `None` for
    /// an exception, which names no line.
    pub line: Option<TrapLine>,
}

/// Words of a source bit set: 32 sources each.
pub const TRAP_SOURCE_WORDS: usize = 6;

/// An interrupt line as an exception hook read it after the trap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct TrapLine {
    /// The line's number.
    pub vector: u16,
    /// The handler address the vector table holds for it.
    pub slot: u32,
    /// The line's CLIC word as the hardware has it, rendered against the
    /// chip's register model; zero when nothing is routed to it or the stop
    /// failed.
    pub state: u32,
    /// The sources routed to it on the trapping hart.
    pub routed: [u32; TRAP_SOURCE_WORDS],
}
