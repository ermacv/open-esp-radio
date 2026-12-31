//! Where control goes after an instruction: what every extension answers
//! (`Instruction::flow`), each in its own module.
//!
//! The link registers are the psABI's: `ra` (`x1`) and the alternate `t0`
//! (`x5`). SOURCE: RISC-V ELF psABI, "Integer Register Convention": `ra`
//! the return address, `t0` the alternate link register.
use crate::{Imm, Reg, TrapReturn};
use serde::{Deserialize, Serialize};

/// Where control goes after the instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Flow {
    /// To the next instruction.
    Next,
    /// To `pc + offset` when `left comparison right` holds, else to the next
    /// instruction.
    Branch {
        comparison: Comparison,
        left: Reg,
        right: Reg,
        offset: Imm,
    },
    /// To its target, writing the address of the next instruction into
    /// the register `link` names.
    Jump { target: Target, link: Link },
    /// Back to the address a link register holds: a `jalr` that links
    /// nothing (`rd` is `x0`), through `ra` or `t0`, with offset 0; or
    /// Zcmp's `cm.popret` and `cm.popretz`, through `ra`. A `jalr` through
    /// a link register that writes another register is a [`Flow::Jump`].
    Return { through: Reg },
    /// Out of a trap, to its saved `epc`.
    TrapReturn(TrapReturn),
    /// Into a trap.
    Trap(Trap),
}

/// A branch's comparison of its two registers. Its serialized names are
/// the assembler's conditions, as the analysis's reports write them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Comparison {
    #[serde(rename = "eq")]
    Equal,
    #[serde(rename = "ne")]
    NotEqual,
    /// Signed.
    #[serde(rename = "lt")]
    Less,
    /// Signed.
    #[serde(rename = "ge")]
    GreaterOrEqual,
    #[serde(rename = "ltu")]
    LessUnsigned,
    #[serde(rename = "geu")]
    GreaterOrEqualUnsigned,
}

impl Comparison {
    /// Whether `left` and `right` satisfy the comparison, signed where it
    /// is signed.
    pub const fn evaluate(self, left: u32, right: u32) -> bool {
        let (signed_left, signed_right) = (left.cast_signed(), right.cast_signed());
        match self {
            Self::Equal => left == right,
            Self::NotEqual => left != right,
            Self::Less => signed_left < signed_right,
            Self::GreaterOrEqual => signed_left >= signed_right,
            Self::LessUnsigned => left < right,
            Self::GreaterOrEqualUnsigned => left >= right,
        }
    }

    /// What two registers satisfy where they do not satisfy this.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Equal => Self::NotEqual,
            Self::NotEqual => Self::Equal,
            Self::Less => Self::GreaterOrEqual,
            Self::GreaterOrEqual => Self::Less,
            Self::LessUnsigned => Self::GreaterOrEqualUnsigned,
            Self::GreaterOrEqualUnsigned => Self::LessUnsigned,
        }
    }
}

/// A jump's target.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Target {
    /// `pc + offset`.
    Direct { offset: Imm },
    /// `(base + offset) & !1`, `base` read before the jump writes its link.
    Indirect { base: Reg, offset: Imm },
}

/// What a jump writes the address of the next instruction into.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Link {
    /// Nothing: `rd` is `x0`.
    Nothing,
    /// A link register, `ra` or `t0`: a call, which returns through it.
    Call(Reg),
    /// Another register.
    Register(Reg),
}

impl Link {
    /// The register written, if any.
    pub const fn written(self) -> Option<Reg> {
        match self {
            Self::Nothing => None,
            Self::Call(register) | Self::Register(register) => Some(register),
        }
    }

    /// The link `rd` makes.
    pub(crate) fn of(rd: Reg) -> Self {
        match rd {
            Reg::ZERO => Self::Nothing,
            Reg::RA | Reg::T0 => Self::Call(rd),
            _ => Self::Register(rd),
        }
    }
}

/// What traps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Trap {
    /// An illegal instruction: `unimp`.
    Illegal,
    /// `ecall`.
    EnvironmentCall,
    /// `ebreak`.
    Breakpoint,
}

#[cfg(test)]
mod tests {
    use super::Comparison;

    #[test]
    fn of_two_registers_a_comparison_holds_or_its_opposite() {
        use Comparison::{
            Equal, GreaterOrEqual, GreaterOrEqualUnsigned, Less, LessUnsigned, NotEqual,
        };
        let words = [0, 1, 2, u32::MAX];
        for comparison in [
            Equal,
            NotEqual,
            Less,
            GreaterOrEqual,
            LessUnsigned,
            GreaterOrEqualUnsigned,
        ] {
            for (left, right) in words
                .into_iter()
                .flat_map(|left| words.map(|right| (left, right)))
            {
                let holds = comparison.evaluate(left, right);
                assert_eq!(
                    comparison.opposite().evaluate(left, right),
                    !holds,
                    "{comparison:?}"
                );
            }
        }
    }
}
