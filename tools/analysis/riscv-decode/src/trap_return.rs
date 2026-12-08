//! The returns from a trap: privileged instructions, which need no
//! unprivileged extension.
use crate::{Extensions, Instruction};
use core::fmt;

/// Which trap a trap return ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrapReturn {
    /// `mret`.
    Machine,
    /// `sret`.
    Supervisor,
    /// `dret`, the end of debug mode.
    Debug,
}

/// The trap return `word` encodes, if it is one.
///
/// SOURCE: the privileged ISA, "Trap-Return Instructions": MRET and SRET
/// are SYSTEM with funct3 PRIV and rd and rs1 zero, funct12 0x302 and
/// 0x102; the debug specification, "Debug Mode": DRET is funct12 0x7b2.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    let trap_return = match word {
        0x3020_0073 => TrapReturn::Machine,
        0x1020_0073 => TrapReturn::Supervisor,
        0x7b20_0073 => TrapReturn::Debug,
        _ => return None,
    };
    Some((Instruction::TrapReturn(trap_return), Extensions::EMPTY))
}

impl fmt::Display for TrapReturn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Machine => "mret",
            Self::Supervisor => "sret",
            Self::Debug => "dret",
        })
    }
}
