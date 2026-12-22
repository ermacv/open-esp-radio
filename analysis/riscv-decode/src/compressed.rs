//! The C extension on RV32: each 16-bit form is the base form it expands
//! to (C has no type of its own). The F forms of C are `float`'s, and the
//! Zcb and Zcmp spaces are sorted out before this module is asked.
//!
//! SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA,
//! "C Extension for Compressed Instructions" (its quadrants' opcode map,
//! the formats CR, CI, CSS, CIW, CL, CS, CA, CB and CJ, and the RV32 forms
//! of each quadrant).
use crate::Reg;
use crate::base::{Base, ShiftAmount};
use crate::fields::{Imm, bits, signed};
use oer_portable_values_bounded::bits::U8;

/// The half of zeros: illegal by the ISA, and so decoded as `unimp`.
///
/// SOURCE: the unprivileged ISA, "C Extension for Compressed
/// Instructions": "the all-zero 16-bit instruction is illegal".
pub(crate) const fn illegal(half: u16) -> bool {
    half == 0
}

/// The offset of `c.j` and `c.jal`: bits 12, 11, 10:9, 8, 7, 6, 5:3 and 2
/// as 11, 4, 9:8, 10, 6, 7, 3:1 and 5, signed.
const fn jump(word: u32) -> Imm {
    signed::<12>(
        bits::<12, 1, 11>(word)
            | bits::<11, 1, 4>(word)
            | bits::<9, 2, 8>(word)
            | bits::<8, 1, 10>(word)
            | bits::<7, 1, 6>(word)
            | bits::<6, 1, 7>(word)
            | bits::<3, 3, 1>(word)
            | bits::<2, 1, 5>(word),
    )
}

/// The offset of `c.beqz` and `c.bnez`: bits 12, 11:10, 6:5, 4:3 and 2 as
/// 8, 4:3, 7:6, 2:1 and 5, signed.
const fn branch(word: u32) -> Imm {
    signed::<9>(
        bits::<12, 1, 8>(word)
            | bits::<10, 2, 3>(word)
            | bits::<5, 2, 6>(word)
            | bits::<3, 2, 1>(word)
            | bits::<2, 1, 5>(word),
    )
}

/// The six-bit immediate of a CI form: bit 12 and bits 6:2, signed.
const fn six(word: u32) -> Imm {
    signed::<6>(bits::<12, 1, 5>(word) | bits::<2, 5, 0>(word))
}

/// The six-bit amount of a compressed shift: bit 12 and bits 6:2. RV32
/// shifts by its low five bits only: bit 12 set is reserved (a custom
/// extension's on RV32).
fn shift(word: u32) -> Option<ShiftAmount> {
    if U8::<1>::field_u32::<12>(word).get() == 0 {
        ShiftAmount::new(bits::<2, 5, 0>(word))
    } else {
        None
    }
}

/// The word-access offset of `c.lw` and `c.sw`: bits 12:10, 6 and 5 as
/// 5:3, 2 and 6.
const fn word_offset(word: u32) -> Imm {
    Imm::new_u32(bits::<10, 3, 3>(word) | bits::<6, 1, 2>(word) | bits::<5, 1, 6>(word))
}

/// The base form a 16-bit `half` of C expands to, if it is one.
pub(crate) fn half(half: u16) -> Option<Base> {
    let word = u32::from(half);
    let funct3 = U8::<3>::field_u32::<13>(word).get();
    let rd = Reg::field::<7>(word);
    let rs2 = Reg::field::<2>(word);
    let (rd_prime, rs2_prime) = (Reg::prime::<7>(word), Reg::prime::<2>(word));
    let form = match (U8::<2>::field_u32::<0>(word).get(), funct3) {
        // C.ADDI4SPN: `addi rd', sp, nzuimm`; a zero immediate is reserved.
        (0b00, 0b000) => {
            let imm = bits::<11, 2, 4>(word)
                | bits::<7, 4, 6>(word)
                | bits::<6, 1, 2>(word)
                | bits::<5, 1, 3>(word);
            if imm == 0 {
                return None;
            }
            Base::Addi {
                imm: Imm::new_u32(imm),
                dest: rs2_prime,
                src1: Reg::SP,
            }
        }
        // C.LW, C.SW.
        (0b00, 0b010) => Base::Lw {
            offset: word_offset(word),
            dest: rs2_prime,
            base: rd_prime,
        },
        (0b00, 0b110) => Base::Sw {
            offset: word_offset(word),
            src: rs2_prime,
            base: rd_prime,
        },
        // C.ADDI (with `rd` zero, or a zero immediate, a hint: still the
        // `addi` it encodes).
        (0b01, 0b000) => Base::Addi {
            imm: six(word),
            dest: rd,
            src1: rd,
        },
        // C.JAL (RV32 only), C.J.
        (0b01, 0b001) => Base::Jal {
            offset: jump(word),
            dest: Reg::RA,
        },
        (0b01, 0b101) => Base::Jal {
            offset: jump(word),
            dest: Reg::ZERO,
        },
        // C.LI: `addi rd, zero, imm`.
        (0b01, 0b010) => Base::Addi {
            imm: six(word),
            dest: rd,
            src1: Reg::ZERO,
        },
        // C.ADDI16SP: `addi sp, sp, nzimm`, bits 12, 6, 5, 4:3 and 2 as 9,
        // 4, 6, 8:7 and 5; a zero immediate is reserved.
        (0b01, 0b011) if rd == Reg::SP => {
            let imm = signed::<10>(
                bits::<12, 1, 9>(word)
                    | bits::<6, 1, 4>(word)
                    | bits::<5, 1, 6>(word)
                    | bits::<3, 2, 7>(word)
                    | bits::<2, 1, 5>(word),
            );
            if imm == Imm::ZERO {
                return None;
            }
            Base::Addi {
                imm,
                dest: Reg::SP,
                src1: Reg::SP,
            }
        }
        // C.LUI: `lui rd, nzimm`; a zero immediate is reserved.
        (0b01, 0b011) => {
            let uimm = signed::<18>(bits::<12, 1, 17>(word) | bits::<2, 5, 12>(word));
            if uimm == Imm::ZERO {
                return None;
            }
            Base::Lui { uimm, dest: rd }
        }
        // The arithmetic of quadrant 1 on `rd'`.
        (0b01, 0b100) => match U8::<2>::field_u32::<10>(word).get() {
            0b00 => Base::Srli {
                shamt: shift(word)?,
                dest: rd_prime,
                src1: rd_prime,
            },
            0b01 => Base::Srai {
                shamt: shift(word)?,
                dest: rd_prime,
                src1: rd_prime,
            },
            // C.ANDI: its immediate is signed, as every CI immediate.
            0b10 => Base::Andi {
                imm: six(word),
                dest: rd_prime,
                src1: rd_prime,
            },
            // C.SUB, C.XOR, C.OR, C.AND; bit 12 set is RV64's or Zcb's.
            _ if U8::<1>::field_u32::<12>(word).get() != 0 => return None,
            _ => {
                let (dest, src1, src2) = (rd_prime, rd_prime, rs2_prime);
                match U8::<2>::field_u32::<5>(word).get() {
                    0b00 => Base::Sub { dest, src1, src2 },
                    0b01 => Base::Xor { dest, src1, src2 },
                    0b10 => Base::Or { dest, src1, src2 },
                    _ => Base::And { dest, src1, src2 },
                }
            }
        },
        // C.BEQZ, C.BNEZ: against `zero`.
        (0b01, 0b110) => Base::Beq {
            offset: branch(word),
            src1: rd_prime,
            src2: Reg::ZERO,
        },
        (0b01, 0b111) => Base::Bne {
            offset: branch(word),
            src1: rd_prime,
            src2: Reg::ZERO,
        },
        // C.SLLI.
        (0b10, 0b000) => Base::Slli {
            shamt: shift(word)?,
            dest: rd,
            src1: rd,
        },
        // C.LWSP: bits 12, 6:4 and 3:2 as 5, 4:2 and 7:6; `rd` zero is
        // reserved.
        (0b10, 0b010) if rd != Reg::ZERO => Base::Lw {
            offset: Imm::new_u32(
                bits::<12, 1, 5>(word) | bits::<4, 3, 2>(word) | bits::<2, 2, 6>(word),
            ),
            dest: rd,
            base: Reg::SP,
        },
        // C.JR, C.MV, C.EBREAK, C.JALR, C.ADD.
        (0b10, 0b100) => match (
            U8::<1>::field_u32::<12>(word).get(),
            rd == Reg::ZERO,
            rs2 == Reg::ZERO,
        ) {
            (0, true, true) => return None,
            (0, false, true) => Base::Jalr {
                offset: Imm::ZERO,
                base: rd,
                dest: Reg::ZERO,
            },
            (0, _, false) => Base::Add {
                dest: rd,
                src1: Reg::ZERO,
                src2: rs2,
            },
            (_, true, true) => Base::Ebreak,
            (_, false, true) => Base::Jalr {
                offset: Imm::ZERO,
                base: rd,
                dest: Reg::RA,
            },
            (_, _, false) => Base::Add {
                dest: rd,
                src1: rd,
                src2: rs2,
            },
        },
        // C.SWSP: bits 12:9 and 8:7 as 5:2 and 7:6.
        (0b10, 0b110) => Base::Sw {
            offset: Imm::new_u32(bits::<9, 4, 2>(word) | bits::<7, 2, 6>(word)),
            src: rs2,
            base: Reg::SP,
        },
        _ => return None,
    };
    Some(form)
}
