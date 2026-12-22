//! Zcb: the 16-bit loads, stores and arithmetic of the reserved spaces of
//! quadrants 0 and 1, each decoded to the base, Zbb or M form it encodes.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/zc.html>, "Zcb".
use crate::Extension;
use crate::Reg;
use crate::base::Base;
use crate::extensions::Classified;
use crate::fields::Imm;
use crate::integer::Integer;
use crate::multiply::Multiply;
use crate::zbb::BasicOp;
use crate::{Instruction, Operand};
use oer_portable_values_bounded::bits::U8;

/// How a 16-bit `word` falls into Zcb's spaces: none outside them.
pub(crate) fn half(word: u32) -> Option<Classified> {
    let found = |instruction, needs| Classified::Found(instruction, needs);
    let zcb = |instruction| found(instruction, Extension::Zcb.set());
    Some(
        match (
            U8::<2>::field_u32::<0>(word).get(),
            U8::<3>::field_u32::<13>(word).get(),
        ) {
            // Zcb loads and stores: the base loads and stores they encode.
            (0, 4) => {
                let (base, register) = (Reg::prime::<7>(word), Reg::prime::<2>(word));
                let (bit5, bit6) = (
                    U8::<1>::field_u32::<5>(word).get(),
                    U8::<1>::field_u32::<6>(word).get(),
                );
                let byte = Imm::new_u32(u32::from(bit6 | (bit5 << 1)));
                let half = Imm::new_u32(u32::from(bit5 << 1));
                let load_store = |form| zcb(Instruction::I(form));
                match U8::<6>::field_u32::<10>(word).get() {
                    0b100000 => load_store(Base::Lbu {
                        offset: byte,
                        dest: register,
                        base,
                    }),
                    0b100001 if bit6 == 0 => load_store(Base::Lhu {
                        offset: half,
                        dest: register,
                        base,
                    }),
                    0b100001 => load_store(Base::Lh {
                        offset: half,
                        dest: register,
                        base,
                    }),
                    0b100010 => load_store(Base::Sb {
                        offset: byte,
                        src: register,
                        base,
                    }),
                    0b100011 if bit6 == 0 => load_store(Base::Sh {
                        offset: half,
                        src: register,
                        base,
                    }),
                    _ => Classified::Reserved,
                }
            }
            // Zcb arithmetic; other quadrant-1 funct3=4 forms are base C.
            (1, 4) if U8::<6>::field_u32::<10>(word).get() == 0b100111 => {
                let dest = Reg::prime::<7>(word);
                let basic = |op| {
                    found(
                        Instruction::Zbb(Integer {
                            op,
                            dest,
                            left: dest,
                            right: Operand::Immediate(0),
                        }),
                        Extension::Zcb.set().union(Extension::Zbb.set()),
                    )
                };
                let (rd, rs2) = (dest, Reg::prime::<2>(word));
                match (
                    U8::<2>::field_u32::<5>(word).get(),
                    U8::<3>::field_u32::<2>(word).get(),
                ) {
                    (3, 0) => zcb(Instruction::I(Base::Andi {
                        imm: Imm::new_i32(0xff),
                        dest: rd,
                        src1: rd,
                    })),
                    (3, 1) => basic(BasicOp::SignExtendByte),
                    (3, 2) => basic(BasicOp::ZeroExtendHalf),
                    (3, 3) => basic(BasicOp::SignExtendHalf),
                    (3, 5) => zcb(Instruction::I(Base::Xori {
                        imm: Imm::new_i32(-1),
                        dest: rd,
                        src1: rd,
                    })),
                    (2, _) => found(
                        Instruction::M(Multiply::Mul {
                            dest: rd,
                            src1: rd,
                            src2: rs2,
                        }),
                        Extension::Zcb.set().union(Extension::M.set()),
                    ),
                    _ => Classified::Reserved,
                }
            }
            _ => return None,
        },
    )
}
