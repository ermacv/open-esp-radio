use super::*;
use oer_tools_analysis_riscv_model::{FunctionDecoder, InstructionFlow};

/// Integer register `number`, as a test states it.
fn x(number: u8) -> Reg {
    Reg::every()[usize::from(number)]
}

#[test]
fn base_classification_preserves_the_provenance_instruction_restriction() {
    for bytes in [
        &0x0015_0513u32.to_le_bytes()[..], // addi a0, a0, 1
        &0x0505u16.to_le_bytes(),          // c.addi a0, 1
        &0x02c5_8533u32.to_le_bytes(),     // mul a0, a1, a2
        &0x1005_252fu32.to_le_bytes(),     // lr.w a0, (a0)
        &0x0000_0073u32.to_le_bytes(),     // ecall: base, but unsupported semantics
        &0x81e8u16.to_le_bytes(),          // c.lbu a0, 3(a1): Zcb, the base load it encodes
        &0x9ed9u16.to_le_bytes(),          // c.mul a3, a4: Zcb, the M operation it encodes
    ] {
        assert!(riscv().is_base(bytes), "{bytes:02x?}");
    }
    for bytes in [
        &0x20c5_a533u32.to_le_bytes()[..], // sh1add: supported integer extension
        &0x3401_1073u32.to_le_bytes(),     // csrw mscratch, sp: opaque destination x0
        &0xffc1_2507u32.to_le_bytes(),     // flw fa0, -4(sp): memory operation
        &0xb842u16.to_le_bytes(),          // cm.push {ra}, -16: Zcmp, not a base operation
        &[0xff; 4],
        &[0x13, 0, 0],
        &[],
    ] {
        assert!(!riscv().is_base(bytes), "{bytes:02x?}");
    }
}

#[test]
fn semantic_register_queries_do_not_describe_all_machine_reads() {
    let branch = 0x00b5_0463u32.to_le_bytes(); // beq a0, a1, +8
    let op = riscv().lift(&branch).operation();
    assert_eq!(op, SemanticOp::None);
    assert!(!op.reads_register(x(10)));
    assert_eq!(
        riscv().branch(&branch),
        Some((
            Comparison::Equal,
            Operand::Register(x(10)),
            Operand::Register(x(11))
        ))
    );

    let indirect = 0x0005_00e7u32.to_le_bytes(); // jalr ra, 0(a0)
    let op = riscv().lift(&indirect).operation();
    assert_eq!(op.destination_register(), Some(x(1)));
    assert!(!op.reads_register(x(10)));
    assert_eq!(
        riscv().decode(&indirect).unwrap().flow.through_register(),
        Some((Reg::A0, 0, true))
    );

    // csrw mscratch, sp and fmv.w.x fa0, zero read integer operands
    // omitted by Opaque/None. The provenance base-instruction gate excludes both.
    for (word, source) in [(0x3401_1073u32, 2), (0xf000_0553, 0)] {
        let bytes = word.to_le_bytes();
        assert!(!riscv().lift(&bytes).operation().reads_register(x(source)));
        assert!(!riscv().is_base(&bytes));
    }
}

#[test]
fn compressed_and_full_instructions_lift_without_display_parsing() {
    assert_eq!(
        riscv().lift(&[0x05, 0x05]).operation(),
        SemanticOp::Integer {
            op: IntegerOp::Add,
            dest: x(10),
            left: Operand::Register(x(10)),
            right: Operand::Immediate(1)
        }
    );
    assert!(matches!(
        riscv().lift(&[0x02, 0x45]).operation(),
        SemanticOp::Memory {
            kind: MemoryKind::Load,
            base: Reg::SP,
            dest: Some(Reg::A0),
            width: Width::Word,
            displacement: 0,
            ..
        }
    ));
    assert!(matches!(
        riscv().lift(&0x60000537u32.to_le_bytes()).operation(),
        SemanticOp::Upper {
            dest: Reg::A0,
            value: 0x60000000,
            pc_relative: false
        }
    ));
    assert_eq!(
        riscv().lift(&[0xff; 4]).operation(),
        SemanticOp::Unsupported
    );
    assert_eq!(
        riscv().lift(&[0x73, 0, 0, 0]).operation(),
        SemanticOp::Unsupported
    );
}

#[test]
fn csr_accesses_write_only_their_destination() {
    // csrr a3, mhartid; csrw mscratch, sp; csrrw sp, mscratch, sp (LLVM).
    for (word, dest) in [(0xf140_26f3u32, 13), (0x3401_1073, 0), (0x3401_1173, 2)] {
        assert_eq!(
            riscv().lift(&word.to_le_bytes()).operation(),
            SemanticOp::Opaque { dest: x(dest) },
            "{word:#010x}"
        );
    }
    // A trap return and `wfi` write no register of the model: no effect on
    // values. `wfi` goes on at the next instruction and is no base
    // operation.
    assert_eq!(
        riscv().lift(&0x3020_0073u32.to_le_bytes()).operation(),
        SemanticOp::None
    );
    let wfi = 0x1050_0073u32.to_le_bytes();
    assert_eq!(riscv().lift(&wfi).operation(), SemanticOp::None);
    assert_eq!(riscv().decode(&wfi).unwrap().flow, InstructionFlow::Next);
    assert_eq!(riscv().unfollowed_reads(&wfi), 0);
    assert!(!riscv().is_base(&wfi));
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
        let decoded = riscv().decode(&half.to_le_bytes()).unwrap();
        assert_eq!(decoded.text, *text);
        assert_eq!(decoded.length, 2);
        let returns = text.starts_with("cm.popret");
        assert_eq!(
            decoded.flow == InstructionFlow::Return { base: Reg::RA },
            returns,
            "{text}"
        );
        // A reader of one operation takes no form of several steps.
        assert_eq!(
            riscv().lift(&half.to_le_bytes()).operation(),
            SemanticOp::Unsupported
        );
    }
    // The frame stores s11 at the top and ra at the bottom.
    assert_eq!(
        oer_tools_analysis_riscv_decode::list_registers(
            oer_tools_analysis_riscv_decode::RegisterList::S4
        )
        .map(oer_tools_analysis_riscv_decode::Reg::number)
        .collect::<Vec<_>>(),
        [20, 19, 18, 9, 8, 1]
    );
    // Zcmt table jumps and a register list below {ra} are not decoded.
    assert!(riscv().decode(&0xa002u16.to_le_bytes()).is_none());
    assert!(riscv().decode(&0xb832u16.to_le_bytes()).is_none());
}

/// A word of the frame at `displacement` from `sp`, loaded into or stored
/// from `register`.
fn word(kind: MemoryKind, displacement: i32, register: u8) -> SemanticOp {
    SemanticOp::Memory {
        kind,
        base: x(2),
        displacement,
        width: Width::Word,
        dest: (kind == MemoryKind::Load).then_some(x(register)),
        source: (kind == MemoryKind::Store).then_some(x(register)),
        swap: false,
        signed: false,
    }
}

/// `dest = left + right`.
fn add(dest: u8, left: u8, right: u32) -> SemanticOp {
    SemanticOp::Integer {
        op: IntegerOp::Add,
        dest: x(dest),
        left: Operand::Register(x(left)),
        right: Operand::Immediate(right),
    }
}

/// The registers of `{ra, s0-s11}` from the top of the frame down.
const LONGEST: [u8; 13] = [27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 9, 8, 1];

#[test]
fn every_zcmp_form_lifts_to_its_steps_in_the_specification_s_order() {
    use MemoryKind::{Load, Store};
    let steps = |half: u16| riscv().lift(&half.to_le_bytes()).steps().to_vec();
    let ret = SemanticOp::Link { dest: x(0) };
    // cm.push {ra}, -16 to -64: the shortest list, every adjustment.
    for (half, adjustment) in [(0xb842, 16), (0xb846, 32), (0xb84a, 48), (0xb84e, 64)] {
        assert_eq!(
            steps(half),
            [word(Store, -4, 1), add(2, 2, (-adjustment) as u32)],
            "{half:#06x}"
        );
    }
    // cm.push {ra, s0-s4}, -32.
    assert_eq!(
        steps(0xb892),
        [
            word(Store, -4, 20),
            word(Store, -8, 19),
            word(Store, -12, 18),
            word(Store, -16, 9),
            word(Store, -20, 8),
            word(Store, -24, 1),
            add(2, 2, -32i32 as u32),
        ]
    );
    // cm.push {ra, s0-s11}, -112: the longest list, the largest adjustment.
    let pushed: Vec<_> = LONGEST
        .iter()
        .zip(1..)
        .map(|(&r, k)| word(Store, -4 * k, r))
        .chain([add(2, 2, -112i32 as u32)])
        .collect();
    assert_eq!(steps(0xb8fe), pushed);
    // cm.pop {ra, s0}, 16: loaded from the top of the frame down, then sp.
    assert_eq!(
        steps(0xba52),
        [word(Load, 12, 8), word(Load, 8, 1), add(2, 2, 16)]
    );
    // cm.popret {ra, s0-s1}, 32: the return after sp.
    assert_eq!(
        steps(0xbe66),
        [
            word(Load, 28, 9),
            word(Load, 24, 8),
            word(Load, 20, 1),
            add(2, 2, 32),
            ret,
        ]
    );
    // cm.popretz {ra, s0-s2}, 16: a0 zeroed after the loads, before sp.
    assert_eq!(
        steps(0xbc72),
        [
            word(Load, 12, 18),
            word(Load, 8, 9),
            word(Load, 4, 8),
            word(Load, 0, 1),
            add(10, 0, 0),
            add(2, 2, 16),
            ret,
        ]
    );
    // cm.popretz {ra, s0-s11}, 112: the longest form, every step it holds.
    let popped: Vec<_> = LONGEST
        .iter()
        .zip(1..)
        .map(|(&r, k)| word(Load, 112 - 4 * k, r))
        .chain([add(10, 0, 0), add(2, 2, 112), ret])
        .collect();
    assert_eq!(popped.len(), MAX_STEPS);
    assert_eq!(steps(0xbcfe), popped);
    // cm.mvsa01 s1, s0: the saved registers take a0 and a1.
    assert_eq!(steps(0xaca2), [add(9, 10, 0), add(8, 11, 0)]);
    // cm.mva01s s2, s7: a0 and a1 take the saved registers.
    assert_eq!(steps(0xad7e), [add(10, 18, 0), add(11, 23, 0)]);
}

#[test]
fn an_instruction_of_one_operation_is_one_step() {
    let lifted = riscv().lift(&0x0015_0513u32.to_le_bytes()); // addi a0, a0, 1
    assert_eq!(lifted.steps(), [add(10, 10, 1)]);
    assert_eq!(lifted.operation(), add(10, 10, 1));
}

#[test]
fn integer_forms_lift_to_their_operations() {
    use IntegerOp::*;
    use Operand::Immediate as I;
    // A register operand of the table, by its number.
    let r = |number| Operand::Register(x(number));
    // (LLVM encoding, operation, destination, left, right)
    let words: &[(u32, IntegerOp, u8, u8, Operand)] = &[
        (
            0x20c5a533,
            ShiftAdd(oer_tools_analysis_riscv_decode::ShiftAddScale::One),
            10,
            11,
            r(12),
        ),
        (
            0x20c5c533,
            ShiftAdd(oer_tools_analysis_riscv_decode::ShiftAddScale::Two),
            10,
            11,
            r(12),
        ),
        (
            0x20f4e2b3,
            ShiftAdd(oer_tools_analysis_riscv_decode::ShiftAddScale::Three),
            5,
            9,
            r(15),
        ),
        (0x40c5f533, AndNot, 10, 11, r(12)),
        (0x40c5e533, OrNot, 10, 11, r(12)),
        (0x40c5c533, XorNot, 10, 11, r(12)),
        (0x0ac5c533, Min, 10, 11, r(12)),
        (0x0ac5d533, Minu, 10, 11, r(12)),
        (0x0ac5e533, Max, 10, 11, r(12)),
        (0x0ac5f533, Maxu, 10, 11, r(12)),
        (0x60c59533, RotateLeft, 10, 11, r(12)),
        (0x60c5d533, RotateRight, 10, 11, r(12)),
        (0x6075d513, RotateRight, 10, 11, I(7)),
        (0x60059513, CountLeadingZeros, 10, 11, I(0)),
        (0x60159513, CountTrailingZeros, 10, 11, I(0)),
        (0x60259513, PopCount, 10, 11, I(0)),
        (0x60459513, SignExtendByte, 10, 11, I(0)),
        (0x60559513, SignExtendHalf, 10, 11, I(0)),
        (0x0805c533, And, 10, 11, I(0xffff)),
        (0x2875d513, OrCombineBytes, 10, 11, I(0)),
        (0x6985d513, ByteReverse, 10, 11, I(0)),
        (0x28c59533, BitSet, 10, 11, r(12)),
        (0x29f59513, BitSet, 10, 11, I(31)),
        (0x48c59533, BitClear, 10, 11, r(12)),
        (0x48359513, BitClear, 10, 11, I(3)),
        (0x68c59533, BitInvert, 10, 11, r(12)),
        (0x68459513, BitInvert, 10, 11, I(4)),
        (0x48c5d533, BitExtract, 10, 11, r(12)),
        (0x4855d513, BitExtract, 10, 11, I(5)),
    ];
    for (word, op, dest, left, right) in words {
        assert_eq!(
            riscv().lift(&word.to_le_bytes()).operation(),
            SemanticOp::Integer {
                op: *op,
                dest: x(*dest),
                left: Operand::Register(x(*left)),
                right: *right,
            },
            "{word:#010x}"
        );
        assert_eq!(riscv().decode(&word.to_le_bytes()).unwrap().length, 4);
    }
    let halves: &[(u16, IntegerOp, u8, Operand)] = &[
        (0x9c61, And, 8, I(0xff)),
        (0x9ce5, SignExtendByte, 9, I(0)),
        (0x9d69, And, 10, I(0xffff)),
        (0x9ded, SignExtendHalf, 11, I(0)),
        (0x9e75, Xor, 12, I(u32::MAX)),
        (0x9ed9, Mul, 13, r(14)),
    ];
    for (half, op, dest, right) in halves {
        assert_eq!(
            riscv().lift(&half.to_le_bytes()).operation(),
            SemanticOp::Integer {
                op: *op,
                dest: x(*dest),
                left: Operand::Register(x(*dest)),
                right: *right,
            },
            "{half:#06x}"
        );
    }
}

#[test]
fn zcb_memory_forms_lift_to_loads_and_stores() {
    // (LLVM encoding, load, register, base, offset, width, signed)
    let forms: &[(u16, bool, u8, u8, i32, Width, bool)] = &[
        (0x81e8, true, 10, 11, 3, Width::Byte, false),
        (0x8430, true, 12, 8, 2, Width::Half, false),
        (0x87d4, true, 13, 15, 0, Width::Half, true),
        (0x88d8, false, 14, 9, 1, Width::Byte, false),
        (0x8d3c, false, 15, 10, 2, Width::Half, false),
    ];
    for (half, load, register, base, offset, width, signed) in forms {
        let SemanticOp::Memory {
            kind,
            base: b,
            displacement,
            width: w,
            dest,
            source,
            signed: s,
            ..
        } = riscv().lift(&half.to_le_bytes()).operation()
        else {
            panic!("{half:#06x} is not a memory operation");
        };
        assert_eq!(kind == MemoryKind::Load, *load);
        assert_eq!(
            (b, displacement, w, s),
            (x(*base), *offset, *width, *signed)
        );
        assert_eq!(if *load { dest } else { source }, Some(x(*register)));
    }
}

#[test]
fn operations_follow_the_extension_definitions() {
    use IntegerOp::*;
    for (op, a, b, expected) in [
        (
            ShiftAdd(oer_tools_analysis_riscv_decode::ShiftAddScale::Three),
            1,
            2,
            10,
        ),
        (XorNot, 0xf0, 0x0f, 0xffff_ff00),
        (Min, u32::MAX, 1, u32::MAX),
        (Maxu, u32::MAX, 1, u32::MAX),
        (RotateRight, 1, 33, 0x8000_0000),
        (CountLeadingZeros, 0, 0, 32),
        (CountTrailingZeros, 0, 0, 32),
        (SignExtendHalf, 0x8000, 0, 0xffff_8000),
        (OrCombineBytes, 0x0100_8000, 0, 0xff00_ff00),
        (BitClear, u32::MAX, 32, 0xffff_fffe),
        (BitExtract, 0x8000_0000, 31, 1),
    ] {
        assert_eq!(op.evaluate(a, b), expected, "{op:?}");
    }
}

#[test]
fn loads_and_stores_lift_to_float_memory_without_integer_registers() {
    assert_eq!(
        riscv().lift(&[0x07, 0x25, 0xc1, 0xff]).operation(),
        SemanticOp::Memory {
            kind: MemoryKind::FloatLoad,
            base: x(2),
            displacement: -4,
            width: Width::Word,
            dest: None,
            source: None,
            swap: false,
            signed: false,
        }
    );
    assert_eq!(
        riscv().lift(&[0xbe, 0xe0]).operation(),
        SemanticOp::Memory {
            kind: MemoryKind::FloatStore,
            base: x(2),
            displacement: 64,
            width: Width::Word,
            dest: None,
            source: None,
            swap: false,
            signed: false,
        }
    );
}

#[test]
fn only_an_integer_destination_is_an_integer_effect() {
    // fmv.x.w a0, fa0 and fcvt.w.s a0, fa0 write a0; fadd.s and fmv.w.x do not.
    assert_eq!(
        riscv().lift(&[0x53, 0x05, 0x05, 0xe0]).operation(),
        SemanticOp::Opaque { dest: x(10) }
    );
    assert_eq!(
        riscv().lift(&[0x53, 0x15, 0x05, 0xc0]).operation(),
        SemanticOp::Opaque { dest: x(10) }
    );
    assert_eq!(
        riscv().lift(&[0x53, 0xf0, 0x20, 0x00]).operation(),
        SemanticOp::None
    );
    assert_eq!(
        riscv().lift(&[0x53, 0x05, 0x00, 0xf0]).operation(),
        SemanticOp::None
    );
}

#[test]
fn every_immediate_shift_lifts_its_own_amount() {
    // a1 = a2 op amount, and a compressed a0 = a0 op amount (`c.srli` and
    // `c.srai` name a0 as x8 + 2), for every amount RV32 admits.
    for amount in 0..32u32 {
        for (op, funct7, funct3, compressed) in [
            (IntegerOp::Shl, 0x00, 1, 0x0002 | (10 << 7)),
            (IntegerOp::Shr, 0x00, 5, 0x8001 | (2 << 7)),
            (IntegerOp::Sar, 0x20, 5, 0x8401 | (2 << 7)),
        ] {
            let word =
                (funct7 << 25) | (amount << 20) | (12 << 15) | (funct3 << 12) | (11 << 7) | 0x13;
            assert_eq!(
                riscv().lift(&word.to_le_bytes()).operation(),
                SemanticOp::Integer {
                    op,
                    dest: x(11),
                    left: Operand::Register(x(12)),
                    right: Operand::Immediate(amount),
                },
                "{word:#010x}"
            );
            if amount == 0 {
                // A compressed shift by zero is a hint, not this shift.
                continue;
            }
            let half = u16::try_from(compressed | ((amount & 0x1f) << 2)).unwrap();
            assert_eq!(
                riscv().lift(&half.to_le_bytes()).operation(),
                SemanticOp::Integer {
                    op,
                    dest: x(10),
                    left: Operand::Register(x(10)),
                    right: Operand::Immediate(amount),
                },
                "{half:#06x}"
            );
        }
    }
}

#[test]
fn unfollowed_reads_are_a_csr_source_and_an_f_operation_s_integer_operands() {
    let mask = |word: u32| riscv().unfollowed_reads(&word.to_le_bytes());
    // `fcvt.s.w fa0, a0` reads `a0`.
    assert_eq!(mask(0xd005_7553), 1 << 10);
    // `flw fa0, 0(a0)`: its base is an address the model reads, no
    // unfollowed read.
    assert_eq!(mask(0x0005_2507), 0);
    // `csrrw a0, mstatus, a1` reads `a1`; `addi a0, a0, 1` nothing unfollowed.
    assert_eq!(mask(0x3005_9573), 1 << 11);
    assert_eq!(mask(0x0015_0513), 0);
}

#[test]
fn an_f_operation_outside_the_file_s_set_reads_every_register() {
    // `fcvt.s.w fa0, a0` in a file read as rv32imc is no instruction.
    let Ok(oer_tools_analysis_riscv_decode::FileSet::Declared(declared)) =
        oer_tools_analysis_riscv_decode::FileSet::read(Some("rv32imc"))
    else {
        panic!("rv32imc declares a set");
    };
    let imc = RiscvDecoder::new(declared.set);
    assert_eq!(imc.unfollowed_reads(&0xd005_7553u32.to_le_bytes()), !1);
    assert_eq!(
        imc.lift(&0xd005_7553u32.to_le_bytes()).operation(),
        SemanticOp::Unsupported
    );
}

#[test]
fn wfi_alone_is_an_interrupt_wait() {
    assert!(riscv().interrupt_wait(&0x1050_0073u32.to_le_bytes()));
    for word in [
        0x3020_0073u32, // mret
        0x0000_100f,    // fence.i
        0x3405_9573,    // csrrw a0, mscratch, a1
        0x0015_0513,    // addi a0, a0, 1
        0x0000_0073,    // ecall
        0x1050_00f3,    // wfi with a nonzero rd: no instruction
    ] {
        assert!(!riscv().interrupt_wait(&word.to_le_bytes()), "{word:#010x}");
    }
}
