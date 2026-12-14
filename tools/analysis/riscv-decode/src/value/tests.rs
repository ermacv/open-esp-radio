use super::*;
use crate::{EVERY_FORM, Extension, Instruction, ShiftAddScale, decode};

fn instruction(bytes: &[u8]) -> Instruction {
    decode(bytes, EVERY_FORM).unwrap().instruction()
}

fn word(word: u32) -> Instruction {
    instruction(&word.to_le_bytes())
}

fn half(half: u16) -> Instruction {
    instruction(&half.to_le_bytes())
}

fn one(op: IntegerOp, dest: u8, left: Input, right: Input) -> Value {
    Value::One(Computation {
        op,
        dest: Reg::x(dest),
        left,
        right,
    })
}

fn r(number: u8) -> Input {
    Input::Register(Reg::x(number))
}

#[test]
fn a_constant_is_a_computation_of_no_register_and_auipc_reads_the_pc() {
    // lui a0, 0x12345; auipc a1, 0x1
    assert_eq!(
        word(0x1234_5537).value(),
        one(
            IntegerOp::Add,
            10,
            Input::Immediate(0x1234_5000),
            Input::Immediate(0)
        )
    );
    assert_eq!(
        word(0x0000_1597).value(),
        one(IntegerOp::Add, 11, Input::Pc, Input::Immediate(0x1000))
    );
    // c.li a0, -1: the `addi a0, zero, -1` it encodes.
    assert_eq!(
        half(0x557d).value(),
        one(IntegerOp::Add, 10, r(0), Input::Immediate(u32::MAX))
    );
}

#[test]
fn each_extension_answers_its_computation() {
    // sub a0, a1, a2; mul a0, a1, a2; sh1add a0, a1, a2; bseti a0, a1, 31
    assert_eq!(
        word(0x40c5_8533).value(),
        one(IntegerOp::Sub, 10, r(11), r(12))
    );
    assert_eq!(
        word(0x02c5_8533).value(),
        one(IntegerOp::Mul, 10, r(11), r(12))
    );
    assert_eq!(
        word(0x20c5_a533).value(),
        one(IntegerOp::ShiftAdd(ShiftAddScale::One), 10, r(11), r(12))
    );
    assert_eq!(
        word(0x29f5_9513).value(),
        one(IntegerOp::BitSet, 10, r(11), Input::Immediate(31))
    );
    // zext.h a0, a1: an `and` with the half's mask.
    assert_eq!(
        word(0x0805_c533).value(),
        one(IntegerOp::And, 10, r(11), Input::Immediate(0xffff))
    );
}

#[test]
fn a_link_an_access_a_fence_and_a_csr_compute_nothing() {
    // jal ra, 0; lw a0, 0(a1); sw a0, 0(a1); amoadd.w a0, a1, (a2);
    // fence; csrr a0, mstatus; beq a0, a1, 0
    for w in [
        0x0000_00ef,
        0x0005_a503,
        0x00a5_a023,
        0x00b6_252f,
        0x0ff0_000f,
        0x3000_2573,
        0x00b5_0063,
    ] {
        assert_eq!(word(w).value(), Value::None, "{w:#010x}");
    }
}

#[test]
fn zcmp_forms_answer_their_destinations_in_order() {
    let sp = |by: u32| Computation {
        op: IntegerOp::Add,
        dest: Reg::SP,
        left: Input::Register(Reg::SP),
        right: Input::Immediate(by),
    };
    let copy = |dest: u8, source: u8| Computation {
        op: IntegerOp::Add,
        dest: Reg::x(dest),
        left: r(source),
        right: Input::Immediate(0),
    };
    // cm.push {ra}, -16; cm.pop {ra, s0}, 16; cm.popretz {ra, s0-s2}, 16
    assert_eq!(half(0xb842).value(), Value::One(sp(16_u32.wrapping_neg())));
    assert_eq!(half(0xba52).value(), Value::One(sp(16)));
    let popretz = half(0xbc72).value();
    assert_eq!(popretz, Value::Two(copy(10, 0), sp(16)));
    assert_eq!(
        popretz.computations().collect::<Vec<_>>(),
        [copy(10, 0), sp(16)]
    );
    // cm.mvsa01 s1, s0: s1 takes a0, s0 a1; cm.mva01s s2, s7: a0 takes
    // s2, a1 s7.
    assert_eq!(half(0xaca2).value(), Value::Two(copy(9, 10), copy(8, 11)));
    assert_eq!(half(0xad7e).value(), Value::Two(copy(10, 18), copy(11, 23)));
    assert_eq!(Value::None.computations().count(), 0);
}

#[test]
fn only_a_fence_answers_its_fence() {
    // fence rw, w
    let Some(fence) = word(0x0310_000f).fence() else {
        panic!("a fence answers its fields");
    };
    assert!(fence.pred.memory_read && fence.pred.memory_write);
    assert!(!fence.succ.memory_read && fence.succ.memory_write);
    // fence.i; addi a0, a0, 1
    for w in [0x0000_100f, 0x0015_0513] {
        assert_eq!(word(w).fence(), None, "{w:#010x}");
    }
}

#[test]
fn each_form_names_its_extension_and_the_base_none() {
    let rows: &[(u32, Option<Extension>)] = &[
        (0x0015_0513, None),                      // addi
        (0x0000_0073, None),                      // ecall
        (0x02c5_8533, Some(Extension::M)),        // mul
        (0x00b6_252f, Some(Extension::A)),        // amoadd.w
        (0x0005_2507, Some(Extension::F)),        // flw
        (0x3000_2573, Some(Extension::Zicsr)),    // csrr
        (0x20c5_a533, Some(Extension::Zba)),      // sh1add
        (0x0805_c533, Some(Extension::Zbb)),      // zext.h
        (0x29f5_9513, Some(Extension::Zbs)),      // bseti
        (0x0000_100f, Some(Extension::Zifencei)), // fence.i
        (0x3020_0073, None),                      // mret
    ];
    for &(w, extension) in rows {
        assert_eq!(word(w).extension(), extension, "{w:#010x}");
    }
    // c.addi a0, 1 is the base's `addi`; cm.push is Zcmp's; unimp none.
    assert_eq!(half(0x0505).extension(), None);
    assert_eq!(half(0xb842).extension(), Some(Extension::Zcmp));
    assert_eq!(half(0x0000).extension(), None);
}

#[test]
fn a_computation_of_no_register_has_its_constant() {
    // lui a0, 0x12345; auipc a1, 0x1 at 0x4000_0010; addi a0, a0, 1
    let single = |w| word(w).value().single().unwrap();
    assert_eq!(
        single(0x1234_5537).constant(Address::new(0x10)),
        Some(0x1234_5000)
    );
    assert_eq!(
        single(0x0000_1597).constant(Address::new(0x4000_0010)),
        Some(0x4000_1010)
    );
    assert_eq!(single(0x0015_0513).constant(Address::new(0)), None);
    // cm.mvsa01 has two destinations; a branch none.
    assert_eq!(half(0xaca2).value().single(), None);
    assert_eq!(word(0x00b5_0063).value().single(), None);
}
