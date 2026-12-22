//! The privileged instructions this crate decodes, which need no
//! unprivileged extension: the returns from a trap, and `wfi`.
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

/// The privileged instruction `word` encodes, if it is one.
///
/// SOURCE: the privileged ISA, "Trap-Return Instructions": MRET and SRET
/// are SYSTEM with funct3 PRIV and rd and rs1 zero, funct12 0x302 and
/// 0x102; the debug specification, "Debug Mode": DRET is funct12 0x7b2;
/// the privileged ISA, "Wait for Interrupt": WFI is SYSTEM with funct3
/// PRIV, funct12 0x105 and rd and rs1 zero.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    let instruction = match word {
        0x3020_0073 => Instruction::TrapReturn(TrapReturn::Machine),
        0x1020_0073 => Instruction::TrapReturn(TrapReturn::Supervisor),
        0x7b20_0073 => Instruction::TrapReturn(TrapReturn::Debug),
        0x1050_0073 => Instruction::Wfi,
        _ => return None,
    };
    Some((instruction, Extensions::EMPTY))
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
