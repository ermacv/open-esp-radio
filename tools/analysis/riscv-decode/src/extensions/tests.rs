use super::*;
use crate::{Extensions, Instruction, Multiply, decode};

fn instruction(bytes: &[u8]) -> Instruction {
    match decode(bytes, Extensions::ALL) {
        Ok(decoded) => decoded.instruction(),
        Err(undecoded) => panic!("{bytes:02x?} does not decode: {undecoded:?}"),
    }
}

/// Encodings and display text from LLVM's assembler.
const STACK_FORMS: &[(u16, &str)] = &[
    (0xb892, "cm.push {ra, s0-s4}, -32"),
    (0xb842, "cm.push {ra}, -16"),
    (0xb8fe, "cm.push {ra, s0-s11}, -112"),
    (0xba52, "cm.pop {ra, s0}, 16"),
    (0xbe66, "cm.popret {ra, s0-s1}, 32"),
    (0xbc72, "cm.popretz {ra, s0-s2}, 16"),
    (0xaca2, "cm.mvsa01 s1, s0"),
    (0xad7e, "cm.mva01s s2, s7"),
];

#[test]
fn stack_forms_decode_as_the_assembler_wrote_them() {
    for (half, text) in STACK_FORMS {
        let decoded = decode(&half.to_le_bytes(), Extensions::ALL).unwrap();
        let (instruction, width) = (decoded.instruction(), decoded.length().bytes());
        assert_eq!(instruction.to_string(), *text);
        assert_eq!(width, 2);
        assert_eq!(
            matches!(
                instruction,
                Instruction::Zcmp(Stack::Pop { ret: Some(_), .. })
            ),
            text.starts_with("cm.popret"),
            "{text}"
        );
    }
    // The frame stores s11 at the top and ra at the bottom.
    assert_eq!(
        list_registers(RegisterList::S4)
            .map(Reg::number)
            .collect::<Vec<_>>(),
        [20, 19, 18, 9, 8, 1]
    );
    // Zcmt table jumps and a register list below {ra} are not decoded.
    assert!(decode(&0xa002u16.to_le_bytes(), Extensions::ALL).is_err());
    assert!(decode(&0xb832u16.to_le_bytes(), Extensions::ALL).is_err());
}

#[test]
fn integer_forms_decode_to_their_operations() {
    use BasicOp::*;
    use Operand::Immediate as I;
    let r = |n| Operand::Register(Reg::x(n));
    let zba = |op, dest, left, right| {
        let (dest, left) = (Reg::x(dest), Reg::x(left));
        Instruction::Zba(Integer {
            op,
            dest,
            left,
            right,
        })
    };
    let zbb = |op, dest, left, right| {
        let (dest, left) = (Reg::x(dest), Reg::x(left));
        Instruction::Zbb(Integer {
            op,
            dest,
            left,
            right,
        })
    };
    let zbs = |op, dest, left, right| {
        let (dest, left) = (Reg::x(dest), Reg::x(left));
        Instruction::Zbs(Integer {
            op,
            dest,
            left,
            right,
        })
    };
    // (LLVM encoding, instruction)
    let words: &[(u32, Instruction)] = &[
        (0x20c5a533, zba(AddressOp::ShiftAdd1, 10, 11, r(12))),
        (0x20c5c533, zba(AddressOp::ShiftAdd2, 10, 11, r(12))),
        (0x20f4e2b3, zba(AddressOp::ShiftAdd3, 5, 9, r(15))),
        (0x40c5f533, zbb(AndNot, 10, 11, r(12))),
        (0x40c5e533, zbb(OrNot, 10, 11, r(12))),
        (0x40c5c533, zbb(XorNot, 10, 11, r(12))),
        (0x0ac5c533, zbb(Min, 10, 11, r(12))),
        (0x0ac5d533, zbb(Minu, 10, 11, r(12))),
        (0x0ac5e533, zbb(Max, 10, 11, r(12))),
        (0x0ac5f533, zbb(Maxu, 10, 11, r(12))),
        (0x60c59533, zbb(RotateLeft, 10, 11, r(12))),
        (0x60c5d533, zbb(RotateRight, 10, 11, r(12))),
        (0x6075d513, zbb(RotateRight, 10, 11, I(7))),
        (0x60059513, zbb(CountLeadingZeros, 10, 11, I(0))),
        (0x60159513, zbb(CountTrailingZeros, 10, 11, I(0))),
        (0x60259513, zbb(PopCount, 10, 11, I(0))),
        (0x60459513, zbb(SignExtendByte, 10, 11, I(0))),
        (0x60559513, zbb(SignExtendHalf, 10, 11, I(0))),
        (0x0805c533, zbb(ZeroExtendHalf, 10, 11, I(0))),
        (0x2875d513, zbb(OrCombineBytes, 10, 11, I(0))),
        (0x6985d513, zbb(ByteReverse, 10, 11, I(0))),
        (0x28c59533, zbs(SingleBitOp::Set, 10, 11, r(12))),
        (0x29f59513, zbs(SingleBitOp::Set, 10, 11, I(31))),
        (0x48c59533, zbs(SingleBitOp::Clear, 10, 11, r(12))),
        (0x48359513, zbs(SingleBitOp::Clear, 10, 11, I(3))),
        (0x68c59533, zbs(SingleBitOp::Invert, 10, 11, r(12))),
        (0x68459513, zbs(SingleBitOp::Invert, 10, 11, I(4))),
        (0x48c5d533, zbs(SingleBitOp::Extract, 10, 11, r(12))),
        (0x4855d513, zbs(SingleBitOp::Extract, 10, 11, I(5))),
    ];
    for (word, expected) in words {
        assert_eq!(instruction(&word.to_le_bytes()), *expected, "{word:#010x}");
        assert_eq!(
            decode(&word.to_le_bytes(), Extensions::ALL)
                .unwrap()
                .length()
                .bytes(),
            4
        );
    }
    // The Zcb arithmetic decodes to the operation it encodes.
    let reg = Reg::x;
    let halves: &[(u16, Instruction)] = &[
        (
            0x9c61,
            Instruction::I(Base::Andi {
                imm: Imm::new_i32(0xff),
                dest: reg(8),
                src1: reg(8),
            }),
        ),
        (0x9ce5, zbb(SignExtendByte, 9, 9, I(0))),
        (0x9d69, zbb(ZeroExtendHalf, 10, 10, I(0))),
        (0x9ded, zbb(SignExtendHalf, 11, 11, I(0))),
        (
            0x9e75,
            Instruction::I(Base::Xori {
                imm: Imm::new_i32(-1),
                dest: reg(12),
                src1: reg(12),
            }),
        ),
        (
            0x9ed9,
            Instruction::M(Multiply::Mul {
                dest: reg(13),
                src1: reg(13),
                src2: reg(14),
            }),
        ),
    ];
    for (half, expected) in halves {
        let bytes = half.to_le_bytes();
        assert_eq!(instruction(&bytes), *expected, "{half:#06x}");
        assert_eq!(decode(&bytes, Extensions::ALL).unwrap().length().bytes(), 2);
    }
}

#[test]
fn zcb_memory_forms_decode_to_loads_and_stores() {
    let (reg, imm) = (Reg::x, Imm::new_u32);
    // (LLVM encoding, the base load or store it encodes)
    let forms: &[(u16, Base)] = &[
        (
            0x81e8,
            Base::Lbu {
                offset: imm(3),
                dest: reg(10),
                base: reg(11),
            },
        ),
        (
            0x8430,
            Base::Lhu {
                offset: imm(2),
                dest: reg(12),
                base: reg(8),
            },
        ),
        (
            0x87d4,
            Base::Lh {
                offset: imm(0),
                dest: reg(13),
                base: reg(15),
            },
        ),
        (
            0x88d8,
            Base::Sb {
                offset: imm(1),
                src: reg(14),
                base: reg(9),
            },
        ),
        (
            0x8d3c,
            Base::Sh {
                offset: imm(2),
                src: reg(15),
                base: reg(10),
            },
        ),
    ];
    for (half, expected) in forms {
        let bytes = half.to_le_bytes();
        assert_eq!(
            instruction(&bytes),
            Instruction::I(*expected),
            "{half:#06x}"
        );
        assert_eq!(decode(&bytes, Extensions::ALL).unwrap().length().bytes(), 2);
    }
}
