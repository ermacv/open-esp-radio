use super::*;
use crate::{Extensions, Instruction, Register::Float as F, Register::Integer as X, decode};

fn instruction(bytes: &[u8]) -> Instruction {
    match decode(bytes, Extensions::ALL) {
        Some((instruction, _)) => instruction,
        None => panic!("{bytes:02x?} does not decode"),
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
        (0xb892_u16, &[X(2)][..]),           // cm.push {ra, s0-s4}, -32
        (0xb8fe, &[X(2)]),                   // cm.push {ra, s0-s11}, -112
        (0xba52, &[X(1), X(8), X(2)]),       // cm.pop {ra, s0}, 16
        (0xbe66, &[X(1), X(8), X(9), X(2)]), // cm.popret {ra, s0-s1}, 32
        (0xbc72, &[X(1), X(8), X(9), X(18), X(2), X(10)]), // cm.popretz {ra, s0-s2}, 16
        (0xaca2, &[X(9), X(8)]),             // cm.mvsa01 s1, s0
        (0xad7e, &[X(10), X(11)]),           // cm.mva01s s2, s7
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
        (0x00b5_0533_u32, &[X(10)][..]), // add a0, a0, a1
        (0x0000_0013, &[]),              // addi zero, zero, 0
        (0x00b5_2023, &[]),              // sw a1, 0(a0)
        (0x0000_0063, &[]),              // beq zero, zero, 0
        (0x1005_252f, &[X(10)]),         // lr.w a0, (a0)
        (0x0005_2507, &[F(10)]),         // flw fa0, 0(a0)
        (0x00a5_2027, &[]),              // fsw fa0, 0(a0)
        (0xa0b5_2553, &[X(10)]),         // feq.s a0, fa0, fa1
        (0x3000_2573, &[X(10)]),         // csrr a0, mstatus
        (0x3405_1073, &[]),              // csrw mscratch, a0
        (0xc000_1073, &[]),              // unimp
    ] {
        let instruction = instruction(&word.to_le_bytes());
        assert_eq!(instruction.writes(), set(written), "{instruction}");
    }
    assert!(!Registers::integer(0).contains(X(0)));
    assert!(Registers::integer(0).is_empty());
    assert!(!set(&[X(10)]).contains(F(10)));
    assert_eq!(
        set(&[X(9), X(2), X(31)]).integers().collect::<Vec<_>>(),
        [2, 9, 31]
    );
}

#[test]
fn an_access_names_its_base_displacement_and_the_register_it_moves() {
    let access = |word: u32| instruction(&word.to_le_bytes()).memory();
    let at = |base, displacement, kind| {
        Memory::Access(Access {
            base,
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
                into: X(10),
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
                from: X(11),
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
                from: X(10),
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
                into: F(10),
                width: LoadWidth::Word,
            }
        )
    );
    // lr.w a0, (a0)
    assert_eq!(
        access(0x1005_252f),
        at(10, 0, AccessKind::LoadReserved { into: 10 })
    );
    // amoadd.w a0, a1, (a2)
    assert_eq!(
        access(0x00b6_252f),
        at(12, 0, AccessKind::Atomic { from: 11, into: 10 })
    );
    // add a0, a0, a1; fence; csrr a0, mstatus
    for word in [0x00b5_0533, 0x0ff0_000f, 0x3000_2573] {
        assert_eq!(access(word), Memory::None, "{word:#010x}");
    }
}
