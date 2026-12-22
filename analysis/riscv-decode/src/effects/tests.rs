use super::*;
use crate::EVERY_FORM;
use crate::{FReg, Instruction, Reg, Register, decode};

/// Integer register `n`.
fn x(n: u8) -> Register {
    Register::Integer(Reg::x(n))
}

/// Floating-point register `n`.
fn f(n: u8) -> Register {
    Register::Float(FReg::f(n))
}

fn instruction(bytes: &[u8]) -> Instruction {
    match decode(bytes, EVERY_FORM) {
        Ok(decoded) => decoded.instruction(),
        Err(undecoded) => panic!("{bytes:02x?} does not decode: {undecoded:?}"),
    }
}

fn set(registers: &[crate::Register]) -> Registers {
    registers
        .iter()
        .map(|&register| Registers::of(register))
        .fold(Registers::NONE, Registers::union)
}

#[test]
fn every_zcmp_form_writes_its_list_its_moved_registers_and_sp() {
    // Encodings from LLVM's assembler; registers by the ABI's numbers:
    // ra x1, sp x2, s0 x8, s1 x9, s2 x18, s7 x23, a0 x10, a1 x11.
    for (half, written) in [
        (0xb892_u16, &[x(2)][..]),           // cm.push {ra, s0-s4}, -32
        (0xb8fe, &[x(2)]),                   // cm.push {ra, s0-s11}, -112
        (0xba52, &[x(1), x(8), x(2)]),       // cm.pop {ra, s0}, 16
        (0xbe66, &[x(1), x(8), x(9), x(2)]), // cm.popret {ra, s0-s1}, 32
        (0xbc72, &[x(1), x(8), x(9), x(18), x(2), x(10)]), // cm.popretz {ra, s0-s2}, 16
        (0xaca2, &[x(9), x(8)]),             // cm.mvsa01 s1, s0
        (0xad7e, &[x(10), x(11)]),           // cm.mva01s s2, s7
    ] {
        let instruction = instruction(&half.to_le_bytes());
        assert_eq!(instruction.writes(), set(written), "{instruction}");
    }
}

#[test]
fn the_zcmp_stack_forms_access_their_list_and_the_moves_none() {
    let access = |half: u16| instruction(&half.to_le_bytes()).memory();
    assert_eq!(
        access(0xb892),
        Memory::Stack(StackAccess {
            list: RegisterList::S4,
            adjustment: 32,
            direction: Direction::Push,
        })
    );
    assert_eq!(
        access(0xbe66),
        Memory::Stack(StackAccess {
            list: RegisterList::S1,
            adjustment: 32,
            direction: Direction::Pop,
        })
    );
    assert_eq!(access(0xaca2), Memory::None);
    assert_eq!(access(0xad7e), Memory::None);
}

#[test]
fn writes_nothing_is_the_empty_set_and_x0_is_never_written() {
    for (word, written) in [
        (0x00b5_0533_u32, &[x(10)][..]), // add a0, a0, a1
        (0x0000_0013, &[]),              // addi zero, zero, 0
        (0x00b5_2023, &[]),              // sw a1, 0(a0)
        (0x0000_0063, &[]),              // beq zero, zero, 0
        (0x1005_252f, &[x(10)]),         // lr.w a0, (a0)
        (0x0005_2507, &[f(10)]),         // flw fa0, 0(a0)
        (0x00a5_2027, &[]),              // fsw fa0, 0(a0)
        (0xa0b5_2553, &[x(10)]),         // feq.s a0, fa0, fa1
        (0x3000_2573, &[x(10)]),         // csrr a0, mstatus
        (0x3405_1073, &[]),              // csrw mscratch, a0
        (0xc000_1073, &[]),              // unimp
    ] {
        let instruction = instruction(&word.to_le_bytes());
        assert_eq!(instruction.writes(), set(written), "{instruction}");
    }
    assert!(!Registers::integer(Reg::x(0)).contains(x(0)));
    assert!(Registers::integer(Reg::x(0)).is_empty());
    assert!(!set(&[x(10)]).contains(f(10)));
    assert_eq!(
        set(&[x(9), x(2), x(31)])
            .integers()
            .map(Reg::number)
            .collect::<Vec<_>>(),
        [2, 9, 31]
    );
}

#[test]
fn an_access_names_its_base_displacement_and_the_register_it_moves() {
    let access = |word: u32| instruction(&word.to_le_bytes()).memory();
    let at = |base, displacement, kind| {
        Memory::Access(Access {
            base: Reg::x(base),
            displacement,
            kind,
        })
    };
    // lbu a0, 1(a1)
    assert_eq!(
        access(0x0015_c503),
        at(
            11,
            1,
            AccessKind::Load {
                into: x(10),
                width: LoadWidth::Byte(Extend::Zero),
            }
        )
    );
    // sw a1, 0(a0): the stored register is named.
    assert_eq!(
        access(0x00b5_2023),
        at(
            10,
            0,
            AccessKind::Store {
                from: x(11),
                width: Width::Word,
            }
        )
    );
    // sw a0, 0(a0): one register both base and stored.
    assert_eq!(
        access(0x00a5_2023),
        at(
            10,
            0,
            AccessKind::Store {
                from: x(10),
                width: Width::Word,
            }
        )
    );
    // flw fa0, 0(a0)
    assert_eq!(
        access(0x0005_2507),
        at(
            10,
            0,
            AccessKind::Load {
                into: f(10),
                width: LoadWidth::Word,
            }
        )
    );
    // lr.w a0, (a0)
    assert_eq!(
        access(0x1005_252f),
        at(10, 0, AccessKind::LoadReserved { into: Reg::x(10) })
    );
    // amoadd.w a0, a1, (a2)
    assert_eq!(
        access(0x00b6_252f),
        at(
            12,
            0,
            AccessKind::Atomic {
                op: AmoOp::Add,
                from: Reg::x(11),
                into: Reg::x(10)
            }
        )
    );
    // add a0, a0, a1; fence; csrr a0, mstatus
    for word in [0x00b5_0533, 0x0ff0_000f, 0x3000_2573] {
        assert_eq!(access(word), Memory::None, "{word:#010x}");
    }
}

/// An R-type word: `funct7 rs2 rs1 funct3 rd opcode`.
const fn r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    funct7 << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

/// An I-type word: a twelve-bit immediate in place of `funct7 rs2`.
const fn i(immediate: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    immediate << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

/// The destination of every form below, apart from its sources `x10`
/// and `x11`.
const DEST: u32 = 12;

/// Every form of the base, M, A, Zba, Zbb and Zbs that writes a register,
/// with `x12` as its destination, `x10` and `x11` as its sources.
fn forms_writing_x12() -> Vec<u32> {
    let (d, a, b) = (DEST, 10, 11);
    let mut words = vec![
        0x1234_5000 | d << 7 | 0x37, // lui
        0x1234_5000 | d << 7 | 0x17, // auipc
        0x0080_0000 | d << 7 | 0x6f, // jal x12, 8
        i(4, a, 0, d, 0x67),         // jalr x12, 4(x10)
        i(3, a, 1, d, 0x13),         // slli
        i(3, a, 5, d, 0x13),         // srli
        i(0x403, a, 5, d, 0x13),     // srai
    ];
    // lb, lh, lw, lbu, lhu
    words.extend([0, 1, 2, 4, 5].map(|f3| i(4, a, f3, d, 0x03)));
    // addi, slti, sltiu, xori, ori, andi
    words.extend([0, 2, 3, 4, 6, 7].map(|f3| i(5, a, f3, d, 0x13)));
    // add, sub, sll, slt, sltu, xor, srl, sra, or, and
    words.extend(
        [
            (0, 0),
            (0x20, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (0, 4),
            (0, 5),
            (0x20, 5),
            (0, 6),
            (0, 7),
        ]
        .map(|(f7, f3)| r(f7, b, a, f3, d, 0x33)),
    );
    // mul, mulh, mulhsu, mulhu, div, divu, rem, remu
    words.extend((0..8).map(|f3| r(1, b, a, f3, d, 0x33)));
    // lr.w x12, (x10); sc.w x12, x11, (x10); amoadd.w x12, x11, (x10)
    words.extend([
        r(0x08, 0, a, 2, d, 0x2f),
        r(0x0c, b, a, 2, d, 0x2f),
        r(0, b, a, 2, d, 0x2f),
    ]);
    // sh1add, sh2add, sh3add
    words.extend([2, 4, 6].map(|f3| r(0x10, b, a, f3, d, 0x33)));
    // andn, orn, xnor, min, minu, max, maxu, rol, ror, zext.h
    words.extend(
        [
            (0x20, b, 7),
            (0x20, b, 6),
            (0x20, b, 4),
            (0x05, b, 4),
            (0x05, b, 5),
            (0x05, b, 6),
            (0x05, b, 7),
            (0x30, b, 1),
            (0x30, b, 5),
            (0x04, 0, 4),
        ]
        .map(|(f7, rs2, f3)| r(f7, rs2, a, f3, d, 0x33)),
    );
    // rori, clz, ctz, cpop, sext.b, sext.h, orc.b, rev8
    words.extend(
        [
            (0x603, 5),
            (0x600, 1),
            (0x601, 1),
            (0x602, 1),
            (0x604, 1),
            (0x605, 1),
            (0x287, 5),
            (0x698, 5),
        ]
        .map(|(immediate, f3)| i(immediate, a, f3, d, 0x13)),
    );
    // bset, bclr, binv, bext; bseti, bclri, binvi, bexti
    words.extend(
        [(0x14, 1), (0x24, 1), (0x34, 1), (0x24, 5)].map(|(f7, f3)| r(f7, b, a, f3, d, 0x33)),
    );
    words.extend(
        [(0x283, 1), (0x483, 1), (0x683, 1), (0x483, 5)]
            .map(|(immediate, f3)| i(immediate, a, f3, d, 0x13)),
    );
    words
}

#[test]
fn every_form_of_the_base_m_a_and_zb_writes_its_destination_and_no_other_register() {
    use core::mem::discriminant;
    use std::collections::BTreeSet;
    // A form is told by its discriminant, which has no order: its printed
    // form has one.
    fn kind<T>(discriminant: core::mem::Discriminant<T>) -> String {
        format!("{discriminant:?}")
    }
    let mut base = BTreeSet::new();
    let mut multiply = BTreeSet::new();
    let mut atomic = BTreeSet::new();
    let mut address = BTreeSet::new();
    let mut basic = BTreeSet::new();
    let mut bit = BTreeSet::new();
    for word in forms_writing_x12() {
        let instruction = instruction(&word.to_le_bytes());
        assert_eq!(
            instruction.writes(),
            Registers::integer(Reg::x(12)),
            "{instruction} ({word:#010x})"
        );
        match instruction {
            Instruction::I(form) => base.insert(kind(discriminant(&form))),
            Instruction::M(form) => multiply.insert(kind(discriminant(&form))),
            Instruction::A(form) => atomic.insert(kind(discriminant(&form))),
            Instruction::Zba(form) => address.insert(kind(discriminant(&form.op))),
            Instruction::Zbb(form) => basic.insert(kind(discriminant(&form.op))),
            Instruction::Zbs(form) => bit.insert(kind(discriminant(&form.op))),
            other => panic!("{other} is not a form of this test"),
        };
    }
    // Every form that has a destination: the base's 40 forms but the six
    // branches, three stores, fence, ecall and ebreak; M's 8; A's 3;
    // Zba's 3; Zbb's 17; Zbs's 4.
    assert_eq!(
        [
            base.len(),
            multiply.len(),
            atomic.len(),
            address.len(),
            basic.len(),
            bit.len()
        ],
        [28, 8, 3, 3, 17, 4]
    );
    // The forms without one write nothing: beq, bne, blt, bge, bltu,
    // bgeu, sb, sh, sw, fence, ecall, ebreak.
    let mut none: Vec<u32> = [0, 1, 4, 5, 6, 7]
        .map(|f3| r(0, 11, 10, f3, 4 << 1, 0x63))
        .to_vec();
    none.extend([0, 1, 2].map(|f3| r(0, 11, 10, f3, 4, 0x23)));
    none.extend([0x0ff0_000f, 0x0000_0073, 0x0010_0073]);
    for word in none {
        let instruction = instruction(&word.to_le_bytes());
        assert_eq!(instruction.writes(), Registers::NONE, "{instruction}");
    }
}

#[test]
fn every_store_has_its_width_and_every_load_its_width_and_extension() {
    let access = |word: u32| match instruction(&word.to_le_bytes()).memory() {
        Memory::Access(access) => access.kind,
        other => panic!("{word:#010x}: {other:?}"),
    };
    // sb, sh, sw x11, 4(x10)
    for (f3, width) in [(0, Width::Byte), (1, Width::Half), (2, Width::Word)] {
        assert_eq!(
            access(r(0, 11, 10, f3, 4, 0x23)),
            AccessKind::Store { from: x(11), width }
        );
    }
    // lb, lh, lw, lbu, lhu x12, 4(x10)
    for (f3, width) in [
        (0, LoadWidth::Byte(Extend::Sign)),
        (1, LoadWidth::Half(Extend::Sign)),
        (2, LoadWidth::Word),
        (4, LoadWidth::Byte(Extend::Zero)),
        (5, LoadWidth::Half(Extend::Zero)),
    ] {
        assert_eq!(
            access(i(4, 10, f3, DEST, 0x03)),
            AccessKind::Load { into: x(12), width }
        );
    }
    // sc.w x12, x11, (x10): the result register is not the stored one.
    assert_eq!(
        access(r(0x0c, 11, 10, 2, DEST, 0x2f)),
        AccessKind::StoreConditional {
            from: Reg::x(11),
            result: Reg::x(12),
        }
    );
}
