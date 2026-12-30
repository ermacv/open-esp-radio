//! The machine on programs written in this file: four-byte forms encoded by
//! the decoder's encoder (`test-support`), two-byte forms as the C
//! extension's table gives them, each run over a bus held in memory.

use super::{
    Attempt, Bus, C as Compressed, Called, Contents, End, Layout, Loaded, M, Machine, Memory, Reg,
    Registers, Repeat, Runs, Segment, SentinelHeld, Stop, Stored, Trap, Width,
};
use oer_analysis_riscv_decode::Extension;
use oer_analysis_riscv_decode::{
    AmoOp, AmoOrdering, Atomic, Base, Fence, FenceSet, Imm, Instruction, Multiply, ShiftAmount,
};
use oer_portable_values_address_space::{Address, Image, Offset};

const CODE: u32 = 0x1000;
const DATA: u32 = 0x2000;
const READ_ONLY: u32 = 0x3000;
const STACK: u32 = 0x8000;
const STACK_BYTES: u32 = 0x100;
const SENTINEL: u32 = 0xdead_0000;
/// An address the bus owns in the bus tests.
const DEVICE: u32 = 0x6000_0000;
/// A function the bus takes in the bus tests.
const HOOK: u32 = 0x7777_0000;
const BUDGET: u64 = 1000;

/// The image address of a test's word.
const fn at(address: u32) -> Address<Image> {
    Address::new(address)
}
/// The set the tests run, but where a test names its own.
const RUNS: Runs = Runs::base().with(M).with(Compressed);

const A0: Reg = Reg::constant::<10>();
const A1: Reg = Reg::constant::<11>();
const A2: Reg = Reg::constant::<12>();
const A3: Reg = Reg::constant::<13>();
const T0: Reg = Reg::constant::<5>();
const T1: Reg = Reg::constant::<6>();
const T2: Reg = Reg::constant::<7>();
const S0: Reg = Reg::constant::<8>();

mod description;
mod extensions;
mod float;

const fn imm(value: i32) -> Imm {
    Imm::new_i32(value)
}

/// The shift amount `amount` holds: the tests shift by 0 to 31.
fn shamt(amount: Imm) -> ShiftAmount {
    ShiftAmount::new(amount.as_u32()).expect("an RV32 shift amount")
}

/// `ret`.
const RET: Instruction = Instruction::I(Base::Jalr {
    offset: imm(0),
    base: Reg::RA,
    dest: Reg::ZERO,
});

/// `jalr x0, 0(t0)`: a return through `t0`.
const RET_T0: Instruction = Instruction::I(Base::Jalr {
    offset: imm(0),
    base: T0,
    dest: Reg::ZERO,
});

fn encode(program: &[Instruction]) -> Vec<u8> {
    program
        .iter()
        .flat_map(|inst| inst.encode().expect("a base, M or A form").to_le_bytes())
        .collect()
}

fn half(parcel: u16) -> Vec<u8> {
    parcel.to_le_bytes().to_vec()
}

fn memory(code: Vec<u8>, data: Vec<u8>) -> Memory {
    Memory::new(vec![
        Segment::new(at(CODE), Contents::Code(code)),
        Segment::new(at(DATA), Contents::Data(data)),
        Segment::new(at(READ_ONLY), Contents::ReadOnly(vec![0x11; 16])),
        Segment::stack(at(STACK), Offset::new(STACK_BYTES)),
    ])
    .expect("the test's segments are apart")
}

/// A bus that owns nothing and takes no call.
struct NoBus;

impl Bus for NoBus {
    fn load(&mut self, _: Address<Image>, _: Width, _: Address<Image>, _: Repeat) -> Loaded {
        Loaded::NotMine
    }
    fn store(&mut self, _: Address<Image>, _: Width, _: u32, _: Address<Image>) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, _: Address<Image>, _: &mut Registers) -> Called {
        Called::NotTaken
    }
}

/// `code` over `data`, from `CODE`, with `sp` at the stack's top and
/// `set` given.
fn run_bytes(code: Vec<u8>, data: Vec<u8>, set: &[(Reg, u32)], bus: &mut impl Bus) -> End {
    run_under(RUNS, code, data, set, bus)
}

/// `run_bytes` with the extensions of `runs`.
fn run_under(
    runs: Runs,
    code: Vec<u8>,
    data: Vec<u8>,
    set: &[(Reg, u32)],
    bus: &mut impl Bus,
) -> End {
    let mut machine = Machine::new(memory(code, data), at(CODE), at(SENTINEL), runs)
        .expect("no segment holds the sentinel");
    machine.registers_mut().set(Reg::SP, STACK + STACK_BYTES);
    for &(register, value) in set {
        machine.registers_mut().set(register, value);
    }
    machine.run(bus, BUDGET)
}

fn run(program: &[Instruction], set: &[(Reg, u32)]) -> End {
    run_bytes(encode(program), vec![0; 16], set, &mut NoBus)
}

fn returned(end: End) -> Registers {
    match end {
        End::Returned { registers, .. } => *registers,
        End::Stopped { pc, stop, steps } => panic!("stopped at {pc:#x} after {steps}: {stop:?}"),
    }
}

fn stopped(end: End) -> (u32, Stop, u64) {
    match end {
        End::Stopped { pc, stop, steps } => (pc.get(), stop, steps),
        End::Returned { registers, .. } => panic!("returned: {registers:?}"),
    }
}

type Op = fn(Reg, Reg, Reg) -> Instruction;
type OpImm = fn(Reg, Reg, Imm) -> Instruction;

/// `a2 = op(a0, a1)`.
fn op(make: Op, a: u32, b: u32) -> u32 {
    let registers = returned(run(&[make(A2, A0, A1), RET], &[(A0, a), (A1, b)]));
    registers.get(A2).expect("the result is written")
}

/// `a2 = op(a0, immediate)`.
fn op_imm(make: OpImm, a: u32, immediate: i32) -> u32 {
    let registers = returned(run(&[make(A2, A0, imm(immediate)), RET], &[(A0, a)]));
    registers.get(A2).expect("the result is written")
}

const MIN: u32 = 0x8000_0000;
const MAX: u32 = u32::MAX;
const fn neg(value: i32) -> u32 {
    value.cast_unsigned()
}

#[test]
fn each_register_operation_gives_the_isa_s_result_at_its_edges() {
    let rows: &[(&str, Op, u32, u32, u32)] = &[
        (
            "add",
            |d, a, b| {
                Instruction::I(Base::Add {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            1,
            2,
            3,
        ),
        (
            "add wraps",
            |d, a, b| {
                Instruction::I(Base::Add {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            1,
            0,
        ),
        (
            "sub wraps",
            |d, a, b| {
                Instruction::I(Base::Sub {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0,
            1,
            MAX,
        ),
        (
            "sub",
            |d, a, b| {
                Instruction::I(Base::Sub {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            2,
            5,
        ),
        (
            "sll 31",
            |d, a, b| {
                Instruction::I(Base::Sll {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            1,
            31,
            MIN,
        ),
        (
            "sll by 32 is by 0",
            |d, a, b| {
                Instruction::I(Base::Sll {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            1,
            32,
            1,
        ),
        (
            "sll by 33 is by 1",
            |d, a, b| {
                Instruction::I(Base::Sll {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            1,
            33,
            2,
        ),
        (
            "srl 31",
            |d, a, b| {
                Instruction::I(Base::Srl {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            31,
            1,
        ),
        (
            "srl by 32 is by 0",
            |d, a, b| {
                Instruction::I(Base::Srl {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            32,
            MIN,
        ),
        (
            "sra 31",
            |d, a, b| {
                Instruction::I(Base::Sra {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            31,
            MAX,
        ),
        (
            "sra by 33 is by 1",
            |d, a, b| {
                Instruction::I(Base::Sra {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            33,
            0xc000_0000,
        ),
        (
            "sra positive",
            |d, a, b| {
                Instruction::I(Base::Sra {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0x4000_0000,
            1,
            0x2000_0000,
        ),
        (
            "slt -1 < 0",
            |d, a, b| {
                Instruction::I(Base::Slt {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            1,
        ),
        (
            "slt 0 < -1",
            |d, a, b| {
                Instruction::I(Base::Slt {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            0,
        ),
        (
            "slt equal",
            |d, a, b| {
                Instruction::I(Base::Slt {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            5,
            5,
            0,
        ),
        (
            "sltu 0 < MAX",
            |d, a, b| {
                Instruction::I(Base::Sltu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            1,
        ),
        (
            "sltu MAX < 0",
            |d, a, b| {
                Instruction::I(Base::Sltu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            0,
        ),
        (
            "sltu equal",
            |d, a, b| {
                Instruction::I(Base::Sltu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            5,
            5,
            0,
        ),
        (
            "xor",
            |d, a, b| {
                Instruction::I(Base::Xor {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0b1100,
            0b1010,
            0b0110,
        ),
        (
            "or",
            |d, a, b| {
                Instruction::I(Base::Or {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0b1100,
            0b1010,
            0b1110,
        ),
        (
            "and",
            |d, a, b| {
                Instruction::I(Base::And {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0b1100,
            0b1010,
            0b1000,
        ),
        (
            "mul",
            |d, a, b| {
                Instruction::M(Multiply::Mul {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            6,
            7,
            42,
        ),
        (
            "mul wraps",
            |d, a, b| {
                Instruction::M(Multiply::Mul {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            2,
            0,
        ),
        (
            "mul -1 by -1",
            |d, a, b| {
                Instruction::M(Multiply::Mul {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            MAX,
            1,
        ),
        (
            "mulh MIN by MIN",
            |d, a, b| {
                Instruction::M(Multiply::Mulh {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            MIN,
            0x4000_0000,
        ),
        (
            "mulh -1 by -1",
            |d, a, b| {
                Instruction::M(Multiply::Mulh {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            MAX,
            0,
        ),
        (
            "mulh -1 by 1",
            |d, a, b| {
                Instruction::M(Multiply::Mulh {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            1,
            MAX,
        ),
        (
            "mulh large",
            |d, a, b| {
                Instruction::M(Multiply::Mulh {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            0x4000_0000,
            8,
            2,
        ),
        (
            "mulhsu -1 by MAX",
            |d, a, b| {
                Instruction::M(Multiply::Mulhsu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            MAX,
            MAX,
        ),
        (
            "mulhsu MIN by MAX",
            |d, a, b| {
                Instruction::M(Multiply::Mulhsu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            MAX,
            MIN,
        ),
        (
            "mulhsu 2 by MAX",
            |d, a, b| {
                Instruction::M(Multiply::Mulhsu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            2,
            MAX,
            1,
        ),
        (
            "mulhu MAX by MAX",
            |d, a, b| {
                Instruction::M(Multiply::Mulhu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            MAX,
            0xffff_fffe,
        ),
        (
            "mulhu MIN by 2",
            |d, a, b| {
                Instruction::M(Multiply::Mulhu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            2,
            1,
        ),
        (
            "div",
            |d, a, b| {
                Instruction::M(Multiply::Div {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            2,
            3,
        ),
        (
            "div negative",
            |d, a, b| {
                Instruction::M(Multiply::Div {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            neg(-7),
            2,
            neg(-3),
        ),
        (
            "div by zero",
            |d, a, b| {
                Instruction::M(Multiply::Div {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            0,
            MAX,
        ),
        (
            "div MIN by -1",
            |d, a, b| {
                Instruction::M(Multiply::Div {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            MAX,
            MIN,
        ),
        (
            "divu",
            |d, a, b| {
                Instruction::M(Multiply::Divu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            2,
            0x7fff_ffff,
        ),
        (
            "divu by zero",
            |d, a, b| {
                Instruction::M(Multiply::Divu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            0,
            MAX,
        ),
        (
            "rem",
            |d, a, b| {
                Instruction::M(Multiply::Rem {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            2,
            1,
        ),
        (
            "rem negative",
            |d, a, b| {
                Instruction::M(Multiply::Rem {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            neg(-7),
            2,
            neg(-1),
        ),
        (
            "rem by zero",
            |d, a, b| {
                Instruction::M(Multiply::Rem {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            neg(-7),
            0,
            neg(-7),
        ),
        (
            "rem MIN by -1",
            |d, a, b| {
                Instruction::M(Multiply::Rem {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MIN,
            MAX,
            0,
        ),
        (
            "remu",
            |d, a, b| {
                Instruction::M(Multiply::Remu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            2,
            1,
        ),
        (
            "remu by zero",
            |d, a, b| {
                Instruction::M(Multiply::Remu {
                    dest: d,
                    src1: a,
                    src2: b,
                })
            },
            7,
            0,
            7,
        ),
    ];
    for &(name, make, a, b, expected) in rows {
        assert_eq!(op(make, a, b), expected, "{name}: {a:#x}, {b:#x}");
    }
}

#[test]
fn each_immediate_operation_gives_the_isa_s_result_at_its_edges() {
    let rows: &[(&str, OpImm, u32, i32, u32)] = &[
        (
            "addi -1",
            |d, a, i| {
                Instruction::I(Base::Addi {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            5,
            -1,
            4,
        ),
        (
            "addi wraps",
            |d, a, i| {
                Instruction::I(Base::Addi {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            MAX,
            1,
            0,
        ),
        (
            "slti -1 < 0",
            |d, a, i| {
                Instruction::I(Base::Slti {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            MAX,
            0,
            1,
        ),
        (
            "slti 0 < -1",
            |d, a, i| {
                Instruction::I(Base::Slti {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            0,
            -1,
            0,
        ),
        (
            "slti equal",
            |d, a, i| {
                Instruction::I(Base::Slti {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            3,
            3,
            0,
        ),
        (
            "sltiu against MAX",
            |d, a, i| {
                Instruction::I(Base::Sltiu {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            5,
            -1,
            1,
        ),
        (
            "sltiu MAX",
            |d, a, i| {
                Instruction::I(Base::Sltiu {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            MAX,
            5,
            0,
        ),
        (
            "sltiu equal",
            |d, a, i| {
                Instruction::I(Base::Sltiu {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            5,
            5,
            0,
        ),
        (
            "xori -1",
            |d, a, i| {
                Instruction::I(Base::Xori {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            0x0f0f,
            -1,
            !0x0f0f,
        ),
        (
            "ori",
            |d, a, i| {
                Instruction::I(Base::Ori {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            0b1100,
            0b1010,
            0b1110,
        ),
        (
            "andi",
            |d, a, i| {
                Instruction::I(Base::Andi {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            0b1100,
            0b1010,
            0b1000,
        ),
        (
            "andi -16",
            |d, a, i| {
                Instruction::I(Base::Andi {
                    imm: i,
                    dest: d,
                    src1: a,
                })
            },
            MAX,
            -16,
            0xffff_fff0,
        ),
        (
            "slli 0",
            |d, a, i| {
                Instruction::I(Base::Slli {
                    shamt: shamt(i),
                    dest: d,
                    src1: a,
                })
            },
            0x1234,
            0,
            0x1234,
        ),
        (
            "slli 31",
            |d, a, i| {
                Instruction::I(Base::Slli {
                    shamt: shamt(i),
                    dest: d,
                    src1: a,
                })
            },
            3,
            31,
            MIN,
        ),
        (
            "srli 31",
            |d, a, i| {
                Instruction::I(Base::Srli {
                    shamt: shamt(i),
                    dest: d,
                    src1: a,
                })
            },
            MAX,
            31,
            1,
        ),
        (
            "srai 31",
            |d, a, i| {
                Instruction::I(Base::Srai {
                    shamt: shamt(i),
                    dest: d,
                    src1: a,
                })
            },
            MIN,
            31,
            MAX,
        ),
        (
            "srai 4 positive",
            |d, a, i| {
                Instruction::I(Base::Srai {
                    shamt: shamt(i),
                    dest: d,
                    src1: a,
                })
            },
            0x7000_0000,
            4,
            0x0700_0000,
        ),
    ];
    for &(name, make, a, immediate, expected) in rows {
        assert_eq!(
            op_imm(make, a, immediate),
            expected,
            "{name}: {a:#x}, {immediate}"
        );
    }
}

#[test]
fn an_immediate_shift_past_31_is_a_parcel_outside_rv32() {
    // `slli a0, a0, 32` is RV64's form: the decoder gives no RV32 one.
    let parcel = 0x0205_1513;
    assert_eq!(
        stopped(run_bytes(
            u32::to_le_bytes(parcel).to_vec(),
            vec![0; 4],
            &[(A0, 1)],
            &mut NoBus
        )),
        (CODE, Stop::Undecoded { parcel }, 0)
    );
}

#[test]
fn upper_immediates_are_the_value_and_the_pc_plus_it() {
    let registers = returned(run(
        &[
            Instruction::I(Base::Lui {
                uimm: Imm::new_u32(0x1234_5000),
                dest: A0,
            }),
            Instruction::I(Base::Auipc {
                uimm: Imm::new_u32(0x0000_2000),
                dest: A1,
            }),
            RET,
        ],
        &[],
    ));
    assert_eq!(registers.get(A0), Some(0x1234_5000));
    assert_eq!(registers.get(A1), Some(CODE + 4 + 0x2000));
}

#[test]
fn each_load_extends_by_its_width_and_its_sign() {
    let data = vec![0x7f, 0x80, 0xff, 0x7f, 0x00, 0x80, 0x34, 0x12];
    type Load = fn(Reg, Reg, Imm) -> Instruction;
    let rows: &[(&str, Load, i32, u32)] = &[
        (
            "lb 0x7f",
            |d, b, o| {
                Instruction::I(Base::Lb {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            0,
            0x7f,
        ),
        (
            "lb 0x80",
            |d, b, o| {
                Instruction::I(Base::Lb {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            1,
            0xffff_ff80,
        ),
        (
            "lbu 0x80",
            |d, b, o| {
                Instruction::I(Base::Lbu {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            1,
            0x80,
        ),
        (
            "lbu 0xff",
            |d, b, o| {
                Instruction::I(Base::Lbu {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            2,
            0xff,
        ),
        (
            "lh 0x807f",
            |d, b, o| {
                Instruction::I(Base::Lh {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            0,
            0xffff_807f,
        ),
        (
            "lh 0x7fff",
            |d, b, o| {
                Instruction::I(Base::Lh {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            2,
            0x7fff,
        ),
        (
            "lh 0x8000",
            |d, b, o| {
                Instruction::I(Base::Lh {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            4,
            0xffff_8000,
        ),
        (
            "lhu 0x807f",
            |d, b, o| {
                Instruction::I(Base::Lhu {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            0,
            0x807f,
        ),
        (
            "lhu 0x8000",
            |d, b, o| {
                Instruction::I(Base::Lhu {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            4,
            0x8000,
        ),
        (
            "lw",
            |d, b, o| {
                Instruction::I(Base::Lw {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            4,
            0x1234_8000,
        ),
        (
            "lw negative offset",
            |d, b, o| {
                Instruction::I(Base::Lw {
                    offset: o,
                    dest: d,
                    base: b,
                })
            },
            0,
            0x7fff_807f,
        ),
    ];
    for &(name, make, offset, expected) in rows {
        // The base is one word past the data for the negative offset.
        let (base, offset) = if name.contains("negative") {
            (DATA + 4, offset - 4)
        } else {
            (DATA, offset)
        };
        let registers = returned(run_bytes(
            encode(&[make(A0, A1, imm(offset)), RET]),
            data.clone(),
            &[(A1, base)],
            &mut NoBus,
        ));
        assert_eq!(registers.get(A0), Some(expected), "{name}");
    }
}

#[test]
fn each_store_writes_its_width_s_low_bytes() {
    let mut machine = Machine::new(
        memory(
            encode(&[
                Instruction::I(Base::Sw {
                    offset: imm(0),
                    src: A0,
                    base: A1,
                }),
                Instruction::I(Base::Sh {
                    offset: imm(4),
                    src: A0,
                    base: A1,
                }),
                Instruction::I(Base::Sb {
                    offset: imm(7),
                    src: A0,
                    base: A1,
                }),
                RET,
            ]),
            vec![0xee; 8],
        ),
        at(CODE),
        at(SENTINEL),
        RUNS,
    )
    .expect("no segment holds the sentinel");
    machine.registers_mut().set(A0, 0x1234_5678);
    machine.registers_mut().set(A1, DATA);
    assert!(matches!(
        machine.run(&mut NoBus, BUDGET),
        End::Returned { steps: 4, .. }
    ));
    assert_eq!(
        machine.memory().read(at(DATA), Offset::new(8)),
        Some(vec![0x78, 0x56, 0x34, 0x12, 0x78, 0x56, 0xee, 0x78])
    );
}

#[test]
fn a_stack_byte_is_read_after_it_is_written_and_stops_the_run_before() {
    let registers = returned(run(
        &[
            Instruction::I(Base::Sw {
                offset: imm(-4),
                src: A0,
                base: Reg::SP,
            }),
            Instruction::I(Base::Lw {
                offset: imm(-4),
                dest: A1,
                base: Reg::SP,
            }),
            RET,
        ],
        &[(A0, 0xcafe_f00d)],
    ));
    assert_eq!(registers.get(A1), Some(0xcafe_f00d));
    // One byte written of a word: the next is the first unwritten.
    let (pc, stop, steps) = stopped(run(
        &[
            Instruction::I(Base::Sb {
                offset: imm(-4),
                src: A0,
                base: Reg::SP,
            }),
            Instruction::I(Base::Lw {
                offset: imm(-4),
                dest: A1,
                base: Reg::SP,
            }),
            RET,
        ],
        &[(A0, 1)],
    ));
    let top = STACK + STACK_BYTES;
    assert_eq!(
        (pc, stop, steps),
        (
            CODE + 4,
            Stop::UnwrittenStack {
                address: at(top - 3)
            },
            1
        )
    );
}

/// What the user says of an unwritten stack byte is loaded beside the written
/// ones, which it does not touch.
#[test]
fn an_unwritten_stack_byte_holds_what_the_user_said() {
    let stack = |octet| {
        Memory::new(vec![Segment::new(
            at(STACK),
            Contents::Stack(vec![Some(0x11), None, None, Some(0x44)]),
        )])
        .expect("one segment")
        .with_unwritten(octet)
        .read(at(STACK), Offset::new(4))
    };
    assert_eq!(stack(0), Some(vec![0x11, 0, 0, 0x44]));
    assert_eq!(stack(0xff), Some(vec![0x11, 0xff, 0xff, 0x44]));
}

#[test]
fn the_links_are_the_next_instruction_s_and_jalr_clears_the_low_bit() {
    // jal t0, +8: t0 is the next pc; the skipped addi leaves a0 unset.
    let registers = returned(run(
        &[
            Instruction::I(Base::Jal {
                offset: imm(8),
                dest: T0,
            }),
            Instruction::I(Base::Addi {
                imm: imm(1),
                dest: A0,
                src1: Reg::ZERO,
            }),
            RET,
        ],
        &[],
    ));
    assert_eq!(registers.get(T0), Some(CODE + 4));
    assert_eq!(registers.get(A0), None);
    // jalr t2, 0(t1) with t1 odd lands on the even address below it.
    let registers = returned(run(
        &[
            Instruction::I(Base::Jalr {
                offset: imm(0),
                base: T1,
                dest: T2,
            }),
            Instruction::I(Base::Addi {
                imm: imm(1),
                dest: A0,
                src1: Reg::ZERO,
            }),
            RET,
        ],
        &[(T1, CODE + 9)],
    ));
    assert_eq!(registers.get(T2), Some(CODE + 4));
    assert_eq!(registers.get(A0), None);
    // jalr whose base is its link: the target is read before the link.
    let registers = returned(run(
        &[
            Instruction::I(Base::Jalr {
                offset: imm(8),
                base: T1,
                dest: T1,
            }),
            Instruction::I(Base::Addi {
                imm: imm(1),
                dest: A0,
                src1: Reg::ZERO,
            }),
            RET,
        ],
        &[(T1, CODE)],
    ));
    assert_eq!(registers.get(T1), Some(CODE + 4));
    assert_eq!(registers.get(A0), None);
}

#[test]
fn a_compressed_jump_links_two_bytes_on() {
    // c.jal +4 (RV32 C, quadrant 1, funct3 001: imm[3:1] = 010 in bits
    // 5:3), a c.nop it skips, then a return through t0.
    let mut code = half(0x2011);
    code.extend(half(0x0001));
    code.extend(encode(&[RET_T0]));
    let registers = returned(run_bytes(code, vec![0; 4], &[(T0, SENTINEL)], &mut NoBus));
    assert_eq!(registers.get(Reg::RA), Some(CODE + 2));
    // c.jalr t1 (quadrant 2, funct4 1001, rs1 = 6, rs2 = 0).
    let mut code = half(0x9002 | (6 << 7));
    code.extend(encode(&[RET_T0]));
    let registers = returned(run_bytes(
        code,
        vec![0; 4],
        &[(T0, SENTINEL), (T1, CODE + 2)],
        &mut NoBus,
    ));
    assert_eq!(registers.get(Reg::RA), Some(CODE + 2));
}

#[test]
fn x0_stays_zero() {
    let registers = returned(run(
        &[
            Instruction::I(Base::Addi {
                imm: imm(5),
                dest: Reg::ZERO,
                src1: Reg::ZERO,
            }),
            Instruction::I(Base::Add {
                dest: A0,
                src1: Reg::ZERO,
                src2: Reg::ZERO,
            }),
            RET,
        ],
        &[],
    ));
    assert_eq!(registers.get(Reg::ZERO), Some(0));
    assert_eq!(registers.get(A0), Some(0));
    let mut registers = Registers::default();
    registers.set(Reg::ZERO, 9);
    assert_eq!(registers, Registers::new());
}

type Branch = fn(Reg, Reg, Imm) -> Instruction;

#[test]
fn each_branch_is_taken_as_its_comparison_says() {
    let rows: &[(&str, Branch, u32, u32, bool)] = &[
        (
            "beq equal",
            |a, b, o| {
                Instruction::I(Base::Beq {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            3,
            3,
            true,
        ),
        (
            "beq apart",
            |a, b, o| {
                Instruction::I(Base::Beq {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            3,
            4,
            false,
        ),
        (
            "bne apart",
            |a, b, o| {
                Instruction::I(Base::Bne {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            3,
            4,
            true,
        ),
        (
            "bne equal",
            |a, b, o| {
                Instruction::I(Base::Bne {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            3,
            3,
            false,
        ),
        (
            "blt -1 < 0",
            |a, b, o| {
                Instruction::I(Base::Blt {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            true,
        ),
        (
            "blt 0 < -1",
            |a, b, o| {
                Instruction::I(Base::Blt {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            false,
        ),
        (
            "blt equal",
            |a, b, o| {
                Instruction::I(Base::Blt {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            2,
            2,
            false,
        ),
        (
            "bge equal",
            |a, b, o| {
                Instruction::I(Base::Bge {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            2,
            2,
            true,
        ),
        (
            "bge 0 >= -1",
            |a, b, o| {
                Instruction::I(Base::Bge {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            true,
        ),
        (
            "bge -1 >= 0",
            |a, b, o| {
                Instruction::I(Base::Bge {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            false,
        ),
        (
            "bltu 0 < MAX",
            |a, b, o| {
                Instruction::I(Base::Bltu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            true,
        ),
        (
            "bltu MAX < 0",
            |a, b, o| {
                Instruction::I(Base::Bltu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            false,
        ),
        (
            "bltu equal",
            |a, b, o| {
                Instruction::I(Base::Bltu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            2,
            2,
            false,
        ),
        (
            "bgeu equal",
            |a, b, o| {
                Instruction::I(Base::Bgeu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            2,
            2,
            true,
        ),
        (
            "bgeu MAX >= 0",
            |a, b, o| {
                Instruction::I(Base::Bgeu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            MAX,
            0,
            true,
        ),
        (
            "bgeu 0 >= MAX",
            |a, b, o| {
                Instruction::I(Base::Bgeu {
                    offset: o,
                    src1: a,
                    src2: b,
                })
            },
            0,
            MAX,
            false,
        ),
    ];
    for &(name, make, a, b, taken) in rows {
        // Taken, the branch skips the write of a2.
        let registers = returned(run(
            &[
                make(A0, A1, imm(8)),
                Instruction::I(Base::Addi {
                    imm: imm(1),
                    dest: A2,
                    src1: Reg::ZERO,
                }),
                RET,
            ],
            &[(A0, a), (A1, b)],
        ));
        assert_eq!(registers.get(A2).is_none(), taken, "{name}");
    }
}

#[test]
fn a_backward_branch_loops_until_its_condition_fails() {
    let registers = returned(run(
        &[
            Instruction::I(Base::Addi {
                imm: imm(-1),
                dest: A0,
                src1: A0,
            }),
            Instruction::I(Base::Addi {
                imm: imm(1),
                dest: A1,
                src1: A1,
            }),
            Instruction::I(Base::Bne {
                offset: imm(-8),
                src1: A0,
                src2: Reg::ZERO,
            }),
            RET,
        ],
        &[(A0, 5), (A1, 0)],
    ));
    assert_eq!(registers.get(A1), Some(5));
}

#[test]
fn a_fence_changes_nothing_and_a_return_counts_its_steps() {
    let fence = Instruction::I(Base::Fence {
        fence: Fence {
            fm: 0,
            pred: FenceSet {
                device_input: true,
                device_output: true,
                memory_read: true,
                memory_write: true,
            },
            succ: FenceSet {
                device_input: true,
                device_output: true,
                memory_read: true,
                memory_write: true,
            },
            dest: Reg::ZERO,
            src: Reg::ZERO,
        },
    });
    let end = run(&[fence, RET], &[(A0, 3)]);
    let End::Returned { registers, steps } = end else {
        panic!("{end:?}");
    };
    assert_eq!(steps, 2);
    assert_eq!(registers.get(A0), Some(3));
}

#[test]
fn each_stop_names_its_pc_and_what_was_attempted() {
    let lw = |offset, base| {
        Instruction::I(Base::Lw {
            offset: imm(offset),
            dest: A0,
            base,
        })
    };
    let sw = |offset, base| {
        Instruction::I(Base::Sw {
            offset: imm(offset),
            src: A0,
            base,
        })
    };
    let sh = |offset, base| {
        Instruction::I(Base::Sh {
            offset: imm(offset),
            src: A0,
            base,
        })
    };
    let jump = |base| {
        Instruction::I(Base::Jalr {
            offset: imm(0),
            base,
            dest: Reg::ZERO,
        })
    };
    type Row<'a> = (&'a str, Vec<u8>, &'a [(Reg, u32)], (u32, Stop, u64));
    let rows: &[Row<'_>] = &[
        (
            "a load nobody owns",
            encode(&[lw(0, A1)]),
            &[(A1, 0x5000)],
            (
                CODE,
                Stop::Unmapped {
                    address: at(0x5000),
                    attempt: Attempt::Load,
                },
                0,
            ),
        ),
        (
            "a store nobody owns",
            encode(&[sw(0, A1)]),
            &[(A0, 1), (A1, 0x5000)],
            (
                CODE,
                Stop::Unmapped {
                    address: at(0x5000),
                    attempt: Attempt::Store,
                },
                0,
            ),
        ),
        (
            "a fetch nobody owns",
            encode(&[jump(A1)]),
            &[(A1, 0x5000)],
            (
                0x5000,
                Stop::Unmapped {
                    address: at(0x5000),
                    attempt: Attempt::Fetch,
                },
                1,
            ),
        ),
        (
            "a four-byte parcel past the code's end",
            vec![0x13, 0x00],
            &[],
            (
                CODE,
                Stop::Unmapped {
                    address: at(CODE + 2),
                    attempt: Attempt::Fetch,
                },
                0,
            ),
        ),
        (
            "a load past the data's end",
            encode(&[lw(12, A1)]),
            &[(A1, DATA)],
            (
                CODE,
                Stop::Unmapped {
                    address: at(DATA + 14),
                    attempt: Attempt::Load,
                },
                0,
            ),
        ),
        (
            "a store past the data's end",
            encode(&[sw(12, A1)]),
            &[(A0, 1), (A1, DATA)],
            (
                CODE,
                Stop::Unmapped {
                    address: at(DATA + 14),
                    attempt: Attempt::Store,
                },
                0,
            ),
        ),
        (
            "a misaligned load",
            encode(&[lw(1, A1)]),
            &[(A1, DATA)],
            (
                CODE,
                Stop::Misaligned {
                    address: at(DATA + 1),
                    attempt: Attempt::Load,
                },
                0,
            ),
        ),
        (
            "a misaligned store",
            encode(&[sh(1, A1)]),
            &[(A0, 1), (A1, DATA)],
            (
                CODE,
                Stop::Misaligned {
                    address: at(DATA + 1),
                    attempt: Attempt::Store,
                },
                0,
            ),
        ),
        (
            "a store to constants",
            encode(&[sw(0, A1)]),
            &[(A0, 1), (A1, READ_ONLY)],
            (
                CODE,
                Stop::ReadOnly {
                    address: at(READ_ONLY),
                },
                0,
            ),
        ),
        (
            "a store to code",
            encode(&[sw(0, A1)]),
            &[(A0, 1), (A1, CODE)],
            (CODE, Stop::ReadOnly { address: at(CODE) }, 0),
        ),
        (
            "a fetch from data",
            encode(&[jump(A1)]),
            &[(A1, DATA)],
            (DATA, Stop::NotCode { address: at(DATA) }, 1),
        ),
        (
            "a fetch from the stack",
            encode(&[jump(A1)]),
            &[(A1, STACK)],
            (STACK, Stop::NotCode { address: at(STACK) }, 1),
        ),
        (
            "the illegal parcel",
            half(0x0000),
            &[],
            (CODE, Stop::Undecoded { parcel: 0 }, 0),
        ),
        (
            // Bits [4:0] = 11111 begin a 48-bit or longer instruction: the
            // first parcel stops, and the next is not read as its half.
            "a parcel longer than 32 bits",
            vec![0x1f, 0x00, 0x01, 0x00],
            &[],
            (CODE, Stop::Undecoded { parcel: 0x1f }, 0),
        ),
        (
            "a single-precision add",
            0x0000_0053_u32.to_le_bytes().to_vec(),
            &[],
            (CODE, Stop::Undecoded { parcel: 0x53 }, 0),
        ),
        (
            "a CSR read",
            0xc000_2573_u32.to_le_bytes().to_vec(),
            &[],
            (
                CODE,
                Stop::Undecoded {
                    parcel: 0xc000_2573,
                },
                0,
            ),
        ),
        (
            "ecall",
            encode(&[Instruction::I(Base::Ecall)]),
            &[],
            (CODE, Stop::Trap(Trap::Ecall), 0),
        ),
        (
            "ebreak",
            encode(&[Instruction::I(Base::Ebreak)]),
            &[],
            (CODE, Stop::Trap(Trap::Ebreak), 0),
        ),
        (
            "mret",
            0x3020_0073_u32.to_le_bytes().to_vec(),
            &[],
            (
                CODE,
                Stop::TrapReturn(oer_analysis_riscv_decode::TrapReturn::Machine),
                0,
            ),
        ),
        (
            // A wait stops by name: no interrupt comes on this machine.
            "wfi",
            0x1050_0073_u32.to_le_bytes().to_vec(),
            &[],
            (CODE, Stop::Wfi, 0),
        ),
        (
            "a register nobody set",
            encode(&[Instruction::I(Base::Add {
                dest: A0,
                src1: A1,
                src2: A2,
            })]),
            &[],
            (CODE, Stop::UnsetRegister { register: 11 }, 0),
        ),
        (
            "the second source unset",
            encode(&[Instruction::I(Base::Add {
                dest: A0,
                src1: A1,
                src2: A2,
            })]),
            &[(A1, 1)],
            (CODE, Stop::UnsetRegister { register: 12 }, 0),
        ),
        (
            "a store of an unset register",
            encode(&[sw(0, A1)]),
            &[(A1, DATA)],
            (CODE, Stop::UnsetRegister { register: 10 }, 0),
        ),
    ];
    // Data of 14 bytes: a word at its offset 12 runs two bytes past it.
    for (name, code, set, expected) in rows {
        assert_eq!(
            stopped(run_bytes(code.clone(), vec![0; 14], set, &mut NoBus)),
            *expected,
            "{name}"
        );
    }
}

#[test]
fn an_atomic_is_outside_every_set_the_machine_runs() {
    let code = encode(&[Instruction::A(Atomic::AmoW {
        order: AmoOrdering::Relaxed,
        op: AmoOp::Add,
        dest: A0,
        addr: A1,
        src: A2,
    })]);
    let parcel = u32::from_le_bytes(code.clone().try_into().expect("one word"));
    assert_eq!(
        stopped(run_bytes(
            code,
            vec![0; 4],
            &[(A1, DATA), (A2, 1)],
            &mut NoBus
        )),
        (CODE, Stop::Undecoded { parcel }, 0)
    );
}

#[test]
fn an_extension_left_out_of_the_set_is_not_run() {
    let mul = encode(&[Instruction::M(Multiply::Mul {
        dest: A0,
        src1: A1,
        src2: A2,
    })]);
    let parcel = u32::from_le_bytes(mul.clone().try_into().expect("one word"));
    let set = [(A1, 6), (A2, 7)];
    for runs in [Runs::base(), Runs::base().with(Compressed)] {
        assert_eq!(
            stopped(run_under(runs, mul.clone(), vec![0; 4], &set, &mut NoBus)),
            (CODE, Stop::Undecoded { parcel }, 0),
            "{runs:?}"
        );
    }
    let mut product = mul.clone();
    product.extend(encode(&[RET]));
    let registers = returned(run_under(
        Runs::base().with(M),
        product,
        vec![0; 4],
        &set,
        &mut NoBus,
    ));
    assert_eq!(registers.get(A0), Some(42));
    // c.li a0, 5 (CI: funct3 010, rd a0, imm 5): C's form of `addi`.
    let li = 0x4515_u16.to_le_bytes().to_vec();
    for runs in [Runs::base(), Runs::base().with(M)] {
        assert_eq!(
            stopped(run_under(runs, li.clone(), vec![0; 4], &[], &mut NoBus)),
            (CODE, Stop::Undecoded { parcel: 0x4515 }, 0),
            "{runs:?}"
        );
    }
    let mut five = li;
    five.extend(encode(&[RET]));
    let registers = returned(run_under(
        Runs::base().with(Compressed),
        five,
        vec![0; 4],
        &[],
        &mut NoBus,
    ));
    assert_eq!(registers.get(A0), Some(5));
}

#[test]
fn a_set_holds_what_it_was_built_with_and_nothing_else() {
    use oer_analysis_riscv_decode::Extensions;
    assert_eq!(Runs::base().extensions(), Extensions::EMPTY);
    assert_eq!(Runs::base().with(M).extensions(), Extension::M.set());
    assert_eq!(
        RUNS.extensions(),
        Extension::M.set().union(Extension::C.set()),
        "the order of `with` does not matter"
    );
    assert_eq!(Runs::base().with(Compressed).with(M), RUNS);
    assert_eq!(RUNS.with(M), RUNS);
}

#[test]
fn the_budget_ends_a_loop_that_never_returns() {
    let end = run(
        &[Instruction::I(Base::Jal {
            offset: imm(0),
            dest: Reg::ZERO,
        })],
        &[],
    );
    assert_eq!(stopped(end), (CODE, Stop::Budget, BUDGET));
}

/// A bus that owns `DEVICE` (each load answers `value`, each store is
/// recorded) and takes calls to `HOOK`, answering `a0 = 41`.
#[derive(Default)]
struct Device {
    value: u32,
    refuse: bool,
    stores: Vec<(u32, Width, u32, u32)>,
    loads: Vec<(u32, Width, u32)>,
    repeats: Vec<Repeat>,
    /// Answers taken from the end before `value`.
    answers: Vec<u32>,
    calls: Vec<(u32, Option<u32>)>,
}

impl Bus for Device {
    fn load(
        &mut self,
        address: Address<Image>,
        width: Width,
        pc: Address<Image>,
        repeat: Repeat,
    ) -> Loaded {
        let (address, pc) = (address.get(), pc.get());
        if address & 0xf000_0000 != DEVICE {
            return Loaded::NotMine;
        }
        if self.refuse {
            return Loaded::Refused;
        }
        self.loads.push((address, width, pc));
        self.repeats.push(repeat);
        if let Some(next) = self.answers.pop() {
            return Loaded::Value(next);
        }
        Loaded::Value(self.value)
    }
    fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
        pc: Address<Image>,
    ) -> Stored {
        let (address, pc) = (address.get(), pc.get());
        if address & 0xf000_0000 != DEVICE {
            return Stored::NotMine;
        }
        if self.refuse {
            return Stored::Refused;
        }
        self.stores.push((address, width, value, pc));
        Stored::Done
    }
    fn call(&mut self, target: Address<Image>, registers: &mut Registers) -> Called {
        let target = target.get();
        self.calls.push((target, registers.get(Reg::RA)));
        if target == HOOK {
            registers.set(A0, 41);
            Called::Taken
        } else {
            Called::NotTaken
        }
    }
}

#[test]
fn an_address_no_segment_holds_goes_to_the_bus_at_its_width() {
    let mut device = Device {
        value: 0xffff_ff80,
        ..Device::default()
    };
    let registers = returned(run_bytes(
        encode(&[
            Instruction::I(Base::Lbu {
                offset: imm(1),
                dest: A0,
                base: A1,
            }),
            Instruction::I(Base::Lb {
                offset: imm(2),
                dest: A2,
                base: A1,
            }),
            Instruction::I(Base::Sh {
                offset: imm(4),
                src: A3,
                base: A1,
            }),
            RET,
        ]),
        vec![0; 4],
        &[(A1, DEVICE), (A3, 0x1234_5678)],
        &mut device,
    ));
    assert_eq!(registers.get(A0), Some(0x80));
    assert_eq!(registers.get(A2), Some(0xffff_ff80));
    assert_eq!(
        device.loads,
        [
            (DEVICE + 1, Width::Byte, CODE),
            (DEVICE + 2, Width::Byte, CODE + 4)
        ]
    );
    assert_eq!(device.stores, [(DEVICE + 4, Width::Half, 0x5678, CODE + 8)]);
}

#[test]
fn a_width_the_bus_refuses_stops_the_run() {
    let mut device = Device {
        refuse: true,
        ..Device::default()
    };
    let lh = encode(&[Instruction::I(Base::Lh {
        offset: imm(2),
        dest: A0,
        base: A1,
    })]);
    assert_eq!(
        stopped(run_bytes(lh, vec![0; 4], &[(A1, DEVICE)], &mut device)),
        (
            CODE,
            Stop::BusRefused {
                address: at(DEVICE + 2),
                width: Width::Half
            },
            0
        )
    );
    let sb = encode(&[Instruction::I(Base::Sb {
        offset: imm(3),
        src: A0,
        base: A1,
    })]);
    assert_eq!(
        stopped(run_bytes(
            sb,
            vec![0; 4],
            &[(A0, 1), (A1, DEVICE)],
            &mut device
        )),
        (
            CODE,
            Stop::BusRefused {
                address: at(DEVICE + 3),
                width: Width::Byte
            },
            0
        )
    );
}

#[test]
fn a_call_the_bus_takes_returns_to_its_link() {
    let call = [
        Instruction::I(Base::Lui {
            uimm: Imm::new_u32(HOOK),
            dest: T0,
        }),
        Instruction::I(Base::Jalr {
            offset: imm(0),
            base: T0,
            dest: Reg::RA,
        }),
        Instruction::I(Base::Addi {
            imm: imm(1),
            dest: A1,
            src1: A0,
        }),
        Instruction::I(Base::Jalr {
            offset: imm(0),
            base: S0,
            dest: Reg::ZERO,
        }),
    ];
    let mut device = Device::default();
    let registers = returned(run_bytes(
        encode(&call),
        vec![0; 4],
        &[(S0, SENTINEL)],
        &mut device,
    ));
    assert_eq!(registers.get(A1), Some(42));
    // The bus saw the call with its link written.
    assert_eq!(device.calls, [(HOOK, Some(CODE + 8))]);
    // A tail jump the bus takes returns to the caller's caller.
    let tail = [
        Instruction::I(Base::Lui {
            uimm: Imm::new_u32(HOOK),
            dest: T0,
        }),
        RET_T0,
    ];
    let mut device = Device::default();
    let registers = returned(run_bytes(encode(&tail), vec![0; 4], &[], &mut device));
    assert_eq!(registers.get(A0), Some(41));
    assert_eq!(device.calls, [(HOOK, Some(SENTINEL))]);
}

#[test]
fn a_call_the_bus_leaves_runs_the_code_and_the_sentinel_never_reaches_the_bus() {
    let mut device = Device::default();
    let registers = returned(run_bytes(
        encode(&[
            Instruction::I(Base::Jal {
                offset: imm(8),
                dest: T1,
            }),
            RET,
            Instruction::I(Base::Addi {
                imm: imm(7),
                dest: A0,
                src1: Reg::ZERO,
            }),
            RET,
        ]),
        vec![0; 4],
        &[],
        &mut device,
    ));
    assert_eq!(registers.get(A0), Some(7));
    assert_eq!(device.calls, [(CODE + 8, Some(SENTINEL))]);
}

#[test]
fn segments_make_a_memory_only_apart_and_inside_the_address_space() {
    let data = |base, bytes| Segment::new(at(base), Contents::Data(vec![0; bytes]));
    assert_eq!(
        Memory::new(vec![data(0x100, 0)]),
        Err(Layout::Empty { base: at(0x100) })
    );
    assert_eq!(
        Memory::new(vec![data(0xffff_fffe, 4)]),
        Err(Layout::PastAddressSpace {
            base: at(0xffff_fffe)
        })
    );
    assert_eq!(
        Memory::new(vec![data(0x104, 4), data(0x100, 5)]),
        Err(Layout::Overlap {
            first: at(0x100),
            second: at(0x104)
        })
    );
    let memory = Memory::new(vec![data(0x104, 4), data(0x100, 4), data(0xffff_fffc, 4)])
        .expect("adjacent segments and one at the top are apart");
    assert_eq!(
        memory
            .segments()
            .iter()
            .map(Segment::base)
            .collect::<Vec<_>>(),
        [at(0x100), at(0x104), at(0xffff_fffc)]
    );
    assert!(memory.holds(at(0x107)) && memory.holds(at(0xffff_ffff)) && !memory.holds(at(0x108)));
    assert!(!memory.holds(at(0xff)));
}

#[test]
fn the_memory_reads_what_it_holds_and_nothing_else() {
    let memory = memory(vec![0x13, 0, 0, 0], vec![1, 2, 3, 4]);
    assert_eq!(
        memory.read(at(DATA + 1), Offset::new(3)),
        Some(vec![2, 3, 4])
    );
    assert_eq!(memory.read(at(DATA + 1), Offset::new(4)), None);
    assert_eq!(memory.read(at(CODE), Offset::new(1)), Some(vec![0x13]));
    assert_eq!(
        memory.read(at(READ_ONLY), Offset::new(2)),
        Some(vec![0x11, 0x11])
    );
    assert_eq!(memory.read(at(STACK), Offset::new(1)), None);
    assert_eq!(memory.read(at(u32::MAX), Offset::new(2)), None);
    assert!(matches!(
        memory.segments().first().map(Segment::contents),
        Some(Contents::Code(_))
    ));
}

#[test]
fn a_sentinel_a_segment_holds_is_refused() {
    let memory = memory(vec![0x13, 0, 0, 0], vec![0; 4]);
    assert_eq!(
        Machine::new(memory, at(CODE), at(DATA), RUNS).err(),
        Some(SentinelHeld { sentinel: at(DATA) })
    );
}

#[test]
fn the_widths_are_their_bytes() {
    assert_eq!(
        [Width::Byte, Width::Half, Width::Word].map(Width::bytes),
        [1, 2, 4]
    );
}

/// The repeats a program's bus loads were given, its device answering
/// `answers` in order and then `value`.
fn repeats(
    program: &[Instruction],
    set: &[(Reg, u32)],
    answers: &[u32],
    value: u32,
) -> Vec<Repeat> {
    let mut device = Device {
        value,
        answers: answers.iter().rev().copied().collect(),
        ..Device::default()
    };
    returned(run_bytes(
        encode(program),
        vec![0; 4],
        &[(A1, DEVICE), (S0, DATA)]
            .iter()
            .chain(set)
            .copied()
            .collect::<Vec<_>>(),
        &mut device,
    ));
    device.repeats
}

const C: Repeat = Repeat::Changed;
const V: Repeat = Repeat::Moved;
const U: Repeat = Repeat::Unchanged;

/// `lw a0, 0(a1)`: the device's status word.
const STATUS: Instruction = Instruction::I(Base::Lw {
    offset: imm(0),
    dest: A0,
    base: A1,
});

#[test]
fn a_wait_loop_s_reads_are_unchanged_from_their_second_arrival() {
    // 1: lw a0, 0(a1); bne a0, zero, 1b; ret: busy three reads, then idle.
    let wait = [
        STATUS,
        Instruction::I(Base::Bne {
            offset: imm(-4),
            src1: A0,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    // The first arrival has none before it; the second differs from it
    // only in a0, the read's own destination, which is left out.
    assert_eq!(repeats(&wait, &[], &[1, 1, 1], 0), [C, U, U, U]);
}

#[test]
fn a_counted_loop_s_reads_are_moved() {
    // 1: lw a0, 0(a1); addi a2, a2, -1; bne a2, zero, 1b: eight reads to
    // average, the counter moves between them.
    let counted = [
        STATUS,
        Instruction::I(Base::Addi {
            imm: imm(-1),
            dest: A2,
            src1: A2,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-8),
            src1: A2,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    assert_eq!(
        repeats(&counted, &[(A2, 8)], &[], 5),
        [C, V, V, V, V, V, V, V]
    );
}

#[test]
fn a_store_or_a_call_between_two_reads_makes_the_second_changed() {
    // 1: lw a0, 0(a1); sw a0, 0(s0); bne a0, zero, 1b: the store is to
    // memory, not to the device, and still breaks the repeat.
    let stored = [
        STATUS,
        Instruction::I(Base::Sw {
            offset: imm(0),
            src: A0,
            base: S0,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-8),
            src1: A0,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    assert_eq!(repeats(&stored, &[], &[1, 1, 1], 0), [C; 4]);
    // 1: lw a0, 0(a1); jal t1, 2f; 2: bne a0, zero, 1b: a jump that
    // links is a call, though it lands on the next instruction.
    let called = [
        STATUS,
        Instruction::I(Base::Jal {
            offset: imm(4),
            dest: T1,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-8),
            src1: A0,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    assert_eq!(repeats(&called, &[], &[1, 1, 1], 0), [C; 4]);
    // The same loop with a jump that links nothing: the reads repeat.
    let jumped = [
        STATUS,
        Instruction::I(Base::Jal {
            offset: imm(4),
            dest: Reg::ZERO,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-8),
            src1: A0,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    assert_eq!(repeats(&jumped, &[], &[1, 1, 1], 0), [C, U, U, U]);
}

#[test]
fn a_read_whose_address_moves_is_moved() {
    // 1: lw a1, 0(a1); bne a1, a2, 1b: the destination is the base, so the
    // registers but the destination agree; the address does not.
    let chase = [
        Instruction::I(Base::Lw {
            offset: imm(0),
            dest: A1,
            base: A1,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-4),
            src1: A1,
            src2: A2,
        }),
        RET,
    ];
    assert_eq!(
        repeats(
            &chase,
            &[(A2, DEVICE + 12)],
            &[DEVICE + 4, DEVICE + 8],
            DEVICE + 12
        ),
        [C, V, V]
    );
    // The same read of one address stays a repeat.
    assert_eq!(
        repeats(
            &chase,
            &[(A2, DEVICE + 4)],
            &[DEVICE, DEVICE, DEVICE],
            DEVICE + 4
        ),
        [C, U, U, U]
    );
}

#[test]
fn two_reads_of_one_loop_are_compared_each_with_its_own_last_arrival() {
    // 1: lw a0, 0(a1); lw a2, 4(a1); bne a0, zero, 1b.
    let two = [
        STATUS,
        Instruction::I(Base::Lw {
            offset: imm(4),
            dest: A2,
            base: A1,
        }),
        Instruction::I(Base::Bne {
            offset: imm(-8),
            src1: A0,
            src2: Reg::ZERO,
        }),
        RET,
    ];
    // Answers in order: status, other, status, other, then 0 for both. The
    // status read's second arrival differs in a2, which the other read
    // wrote; the last other read differs in a0, which went from 1 to 0.
    assert_eq!(
        repeats(&two, &[], &[1, 7, 1, 7, 1, 7], 0),
        [C, C, V, U, U, U, U, V]
    );
}

/// A hart that reaches misaligned words of its memory, beside one that does not; neither reaches
/// one of a device.
#[test]
fn a_misaligned_access_is_made_only_by_a_hart_that_does_so_and_only_in_its_memory() {
    let lw = |offset| {
        Instruction::I(Base::Lw {
            offset: imm(offset),
            dest: A0,
            base: A1,
        })
    };
    let store_half = Instruction::I(Base::Sh {
        offset: imm(3),
        src: A0,
        base: A1,
    });
    let program = [lw(1), store_half, lw(0), RET];
    let data = vec![1, 2, 3, 4, 5, 6, 7, 8];
    let does = RUNS.with_misaligned();
    let set = [(A1, DATA)];
    let registers = returned(run_under(
        does,
        encode(
            &program[..1]
                .iter()
                .copied()
                .chain([RET])
                .collect::<Vec<_>>(),
        ),
        data.clone(),
        &set,
        &mut NoBus,
    ));
    assert_eq!(registers.get(A0), Some(0x0504_0302));
    // The half at 3 is of the word that was loaded: 02, 03.
    let registers = returned(run_under(
        does,
        encode(&program),
        data.clone(),
        &set,
        &mut NoBus,
    ));
    assert_eq!(registers.get(A0), Some(0x0203_0201));
    let misaligned = |address| {
        (
            CODE,
            Stop::Misaligned {
                address: at(address),
                attempt: Attempt::Load,
            },
            0,
        )
    };
    assert_eq!(
        stopped(run_under(
            RUNS,
            encode(&program),
            data.clone(),
            &set,
            &mut NoBus
        )),
        misaligned(DATA + 1)
    );
    let device = 0x6000_0000;
    assert_eq!(
        stopped(run_under(
            does,
            encode(&program),
            data,
            &[(A1, device)],
            &mut NoBus
        )),
        misaligned(device + 1)
    );
}

/// A word of memory on the bus, where a misaligned value may be.
struct Behind([u8; 8]);
impl Behind {
    const AT: u32 = 0x6000_0000;

    fn value(&self, address: Address<Image>) -> Option<u32> {
        let from = usize::try_from(address.get().checked_sub(Self::AT)?).ok()?;
        Some(u32::from_le_bytes(*self.0.get(from..)?.first_chunk()?))
    }
}
impl Bus for Behind {
    fn load(&mut self, at: Address<Image>, _: Width, _: Address<Image>, _: Repeat) -> Loaded {
        self.value(at).map_or(Loaded::NotMine, Loaded::Value)
    }
    fn store(&mut self, _: Address<Image>, _: Width, _: u32, _: Address<Image>) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, _: Address<Image>, _: &mut Registers) -> Called {
        Called::NotTaken
    }
    fn is_memory(&self, at: Address<Image>) -> bool {
        self.value(at).is_some()
    }
}

/// Memory that lies on the bus is reached as the machine's own is, by a hart that makes misaligned accesses.
#[test]
fn a_misaligned_access_of_memory_on_the_bus_is_made() {
    let word = Instruction::I(Base::Lw {
        offset: imm(1),
        dest: A0,
        base: A1,
    });
    let run = |runs| {
        run_under(
            runs,
            encode(&[word, RET]),
            vec![0; 4],
            &[(A1, Behind::AT)],
            &mut Behind([1, 2, 3, 4, 5, 6, 7, 8]),
        )
    };
    let registers = returned(run(RUNS.with_misaligned()));
    assert_eq!(registers.get(A0), Some(0x0504_0302));
    let (_, stop, _) = stopped(run(RUNS));
    assert!(matches!(stop, Stop::Misaligned { .. }));
}
