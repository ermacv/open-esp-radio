//! Zicsr: the CSR accesses, SYSTEM with funct3 other than 0 and 4; and the
//! assembler's `unimp`, a write of the read-only `cycle` CSR, illegal by the
//! ISA.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/zicsr.html>.
use crate::Extension;
use crate::effects::Registers;
use crate::{Extensions, Instruction, Operand, Reg, register_name};
use core::fmt;
use oer_portable_values_bounded::bits::{U8, U16};

/// `csrrw`, `csrrs`, `csrrc` and their immediate forms: `dest` takes the
/// old value of `csr`, which `source` then writes, sets or clears.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Csr {
    pub op: CsrOp,
    pub dest: Reg,
    pub source: Operand,
    pub csr: u16,
}

impl Csr {
    /// Whether the access writes its CSR: a write always does, even one
    /// whose `dest` is `x0`; a set or a clear does unless its source is
    /// `x0` or the immediate 0.
    ///
    /// SOURCE: the unprivileged ISA, Zicsr, "CSR Instructions": "For both
    /// CSRRS and CSRRC, if rs1=x0, then the instruction will not write to
    /// the CSR at all"; "For CSRRSI and CSRRCI, if the uimm[4:0] field is
    /// zero, then these instructions will not write to the CSR".
    pub const fn writes_csr(self) -> bool {
        !matches!(
            (self.op, self.source),
            (
                CsrOp::Set | CsrOp::Clear,
                Operand::Register(Reg::ZERO) | Operand::Immediate(0)
            )
        )
    }
}

impl Csr {
    /// The registers the access writes: its destination, which takes the
    /// CSR's old value.
    pub const fn writes(self) -> Registers {
        Registers::integer(self.dest)
    }

    /// The registers the access reads: its source register; an immediate
    /// source reads none.
    pub const fn reads(self) -> Registers {
        match self.source {
            Operand::Register(source) => Registers::integer(source),
            Operand::Immediate(_) => Registers::NONE,
        }
    }
}

/// How a Zicsr access changes its CSR.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CsrOp {
    Write,
    Set,
    Clear,
}

/// The twelve bits of a CSR's number, the word's highest.
const fn csr(word: u32) -> u16 {
    U16::<12>::field_u32::<20>(word).get()
}

/// `unimp` as the assembler writes it: `csrrw zero, cycle, zero`, which
/// traps as an illegal instruction since `cycle` is read-only.
///
/// SOURCE: the unprivileged ISA, Zicsr, "CSR Instructions": an attempt to
/// write a read-only CSR raises an illegal-instruction exception; the
/// assembler's `unimp` is that word.
pub(crate) const fn unimp(word: u32) -> bool {
    word == 0xc000_1073
}

/// The Zicsr access `word` encodes, if it is one.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    let funct3 = U8::<3>::field_u32::<12>(word).get();
    if U8::<7>::field_u32::<0>(word).get() != 0x73 || !matches!(funct3, 1..=3 | 5..=7) {
        return None;
    }
    let left = Reg::field::<15>(word);
    Some((
        Instruction::Zicsr(Csr {
            op: match funct3 & 3 {
                1 => CsrOp::Write,
                2 => CsrOp::Set,
                _ => CsrOp::Clear,
            },
            dest: Reg::field::<7>(word),
            source: if funct3 & 4 == 0 {
                Operand::Register(left)
            } else {
                Operand::Immediate(u32::from(left.number()))
            },
            csr: csr(word),
        }),
        Extension::Zicsr.set(),
    ))
}

impl fmt::Display for Csr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            op,
            dest,
            source,
            csr,
        } = *self;
        let mnemonic = match op {
            CsrOp::Write => "csrrw",
            CsrOp::Set => "csrrs",
            CsrOp::Clear => "csrrc",
        };
        match source {
            Operand::Register(r) => write!(
                f,
                "{mnemonic} {}, {csr:#x}, {}",
                register_name(dest),
                register_name(r)
            ),
            Operand::Immediate(v) => {
                write!(f, "{mnemonic}i {}, {csr:#x}, {v}", register_name(dest))
            }
        }
    }
}
