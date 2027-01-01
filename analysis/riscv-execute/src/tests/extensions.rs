//! The extensions an image is built with beside M and C, and what an owner of
//! the privileged state does between two instructions.

use super::{
    A0, A1, A2, CODE, DATA, NoBus, RET, RUNS, Reg, S0, SENTINEL, STACK, STACK_BYTES, at, encode,
    half, memory, returned, run_under, stopped,
};
use crate::{
    A, Attempt, Bus, Called, Contents, End, Loaded, Machine, Memory, Registers, Repeat, Runs,
    Segment, Stop, Stored, Watch, Width, Zcmp, Zicsr, Zifencei,
};
use oer_analysis_riscv_decode::{AmoOp, AmoOrdering, Atomic, Instruction};
use oer_portable_values_address_space::{Address, Image, Offset};

/// What an image of ours is built with, the float file apart.
pub(super) const IMAGE: Runs = RUNS
    .with(A)
    .with(crate::Zba)
    .with(crate::Zbb)
    .with(crate::Zbs)
    .with(crate::Zcb)
    .with(Zcmp)
    .with(Zicsr)
    .with(Zifencei);

const S1: Reg = Reg::constant::<9>();
const MINUS_ONE: u32 = u32::MAX;

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// `code` as an image has it, over one word of data: how it ended and the word.
fn over_a_word(code: Vec<u8>, word: u32, set: &[(Reg, u32)], bus: &mut impl Bus) -> (End, u32) {
    let mut machine = Machine::new(
        memory(code, words(&[word, 0])),
        at(CODE),
        at(SENTINEL),
        IMAGE,
    )
    .expect("no segment holds the sentinel");
    for &(register, value) in set {
        machine.registers_mut().set(register, value);
    }
    let end = machine.run(bus, 100);
    let left = machine.memory().read(at(DATA), Offset::new(4)).unwrap();
    (end, u32::from_le_bytes(left.try_into().unwrap()))
}

#[test]
fn an_atomic_gives_the_old_word_and_leaves_the_operation_s() {
    for (op, old, with, left) in [
        (AmoOp::Swap, 7, 9, 9),
        (AmoOp::Add, MINUS_ONE, 2, 1),
        (AmoOp::Xor, 0b1100, 0b1010, 0b0110),
        (AmoOp::And, 0b1100, 0b1010, 0b1000),
        (AmoOp::Or, 0b1100, 0b1010, 0b1110),
        (AmoOp::Min, MINUS_ONE, 1, MINUS_ONE),
        (AmoOp::Max, MINUS_ONE, 1, 1),
        (AmoOp::Minu, MINUS_ONE, 1, 1),
        (AmoOp::Maxu, MINUS_ONE, 1, MINUS_ONE),
    ] {
        let amo = Instruction::A(Atomic::AmoW {
            op,
            dest: A2,
            addr: A0,
            src: A1,
            order: AmoOrdering::SeqCst,
        });
        let (end, word) = over_a_word(
            encode(&[amo, RET]),
            old,
            &[(A0, DATA), (A1, with)],
            &mut NoBus,
        );
        assert_eq!(returned(end).get(A2), Some(old), "{op:?}");
        assert_eq!(word, left, "{op:?}");
    }
}

const fn reserve(dest: Reg, addr: Reg) -> Instruction {
    Instruction::A(Atomic::LrW {
        dest,
        addr,
        order: AmoOrdering::Relaxed,
    })
}

const fn conditional(dest: Reg, addr: Reg, src: Reg) -> Instruction {
    Instruction::A(Atomic::ScW {
        dest,
        addr,
        src,
        order: AmoOrdering::Relaxed,
    })
}

#[test]
fn a_conditional_store_writes_once_and_only_the_reserved_word() {
    // The second finds no reservation, and says so.
    let program = [
        reserve(S0, A0),
        conditional(A1, A0, A2),
        conditional(S1, A0, S0),
        RET,
    ];
    let (end, word) = over_a_word(encode(&program), 5, &[(A0, DATA), (A2, 6)], &mut NoBus);
    let registers = returned(end);
    assert_eq!(registers.get(S0), Some(5));
    assert_eq!(registers.get(A1), Some(0));
    assert_eq!(registers.get(S1), Some(1));
    assert_eq!(word, 6);
    // Another word than the reserved one.
    let program = [reserve(S0, A0), conditional(A2, A1, A0), RET];
    let (end, _) = over_a_word(
        encode(&program),
        5,
        &[(A0, DATA), (A1, DATA + 4)],
        &mut NoBus,
    );
    assert_eq!(returned(end).get(A2), Some(1));
}

#[test]
fn an_atomic_on_the_bus_and_a_word_off_its_alignment_stop() {
    let amo = [reserve(S0, A0), RET];
    let stop = |address| {
        let (end, _) = over_a_word(encode(&amo), 0, &[(A0, address)], &mut NoBus);
        stopped(end)
    };
    let device = 0x6000_0000;
    assert_eq!(
        stop(device),
        (
            CODE,
            Stop::AtomicOnBus {
                address: at(device)
            },
            0
        )
    );
    assert_eq!(
        stop(DATA + 2),
        (
            CODE,
            Stop::Misaligned {
                address: at(DATA + 2),
                attempt: Attempt::Load
            },
            0
        )
    );
}

/// `cm.push {ra, s0-s1}, -16` and `cm.popretz {ra, s0-s1}, 16`, by the bits of the
/// Zcmp table: `rlist` 6, no further adjustment.
const PUSH: u16 = 0b1011_1000_0110_0010;
const POPRETZ: u16 = 0b1011_1100_0110_0010;

#[test]
fn a_stack_form_stores_its_list_below_the_frame_s_top_and_returns_with_it() {
    /// The stores and loads, in their order.
    #[derive(Default)]
    struct Touched(Vec<(Attempt, u32)>, u32);
    impl Watch for Touched {
        fn runs(&mut self, _: Address<Image>, _: u32) {
            self.1 += 1;
        }
        fn touches(&mut self, attempt: Attempt, address: Address<Image>, _: u32) {
            self.0.push((attempt, address.get()));
        }
    }
    let top = STACK + STACK_BYTES;
    let code = [half(PUSH), half(POPRETZ)].concat();
    let mut machine =
        Machine::new(memory(code, words(&[0])), at(CODE), at(SENTINEL), IMAGE).unwrap();
    for (register, value) in [(Reg::SP, top), (S0, 0x50), (S1, 0x51), (A0, 1)] {
        machine.registers_mut().set(register, value);
    }
    let mut touched = Touched::default();
    let registers = returned(machine.run_watched(&mut NoBus, &mut touched, 10));
    assert_eq!(registers.get(Reg::SP), Some(top));
    assert_eq!(registers.get(A0), Some(0));
    let frame = [top - 4, top - 8, top - 12];
    let both = |attempt| frame.map(|address| (attempt, address));
    assert_eq!(
        touched.0,
        [both(Attempt::Store), both(Attempt::Load)].concat()
    );
    assert_eq!(touched.1, 2);
    let kept = machine
        .memory()
        .read(at(top - 12), Offset::new(12))
        .unwrap();
    assert_eq!(kept, words(&[SENTINEL, 0x50, 0x51]));
}

/// A bus with one control register.
struct OneCsr(u32);

const CSR: u16 = 0x340;

impl Bus for OneCsr {
    fn load(&mut self, _: Address<Image>, _: Width, _: Address<Image>, _: Repeat) -> Loaded {
        Loaded::NotMine
    }
    fn store(&mut self, _: Address<Image>, _: Width, _: u32, _: Address<Image>) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, _: Address<Image>, _: &mut Registers) -> Called {
        Called::NotTaken
    }
    fn read_csr(&mut self, csr: u16, _: Address<Image>) -> Option<u32> {
        (csr == CSR).then_some(self.0)
    }
    fn write_csr(&mut self, _: u16, value: u32) {
        self.0 = value;
    }
}

/// The word of a control register's access: `funct3`, `rd` and `rs1` or the immediate.
fn control(csr: u16, funct3: u32, dest: Reg, source: u32) -> Vec<u8> {
    let dest = u32::from(dest.number());
    (u32::from(csr) << 20 | source << 15 | funct3 << 12 | dest << 7 | 0x73)
        .to_le_bytes()
        .to_vec()
}

#[test]
fn a_control_register_s_access_gives_the_old_value_and_writes_its_form_s() {
    let a1 = u32::from(A1.number());
    // `csrrw`, `csrrs`, `csrrc` by a register, and `csrrsi` of nothing, which reads alone.
    for (funct3, source, left) in [
        (1, a1, 0b0110),
        (2, a1, 0b1110),
        (3, a1, 0b1000),
        (6, 0, 12),
    ] {
        let mut bus = OneCsr(0b1100);
        let code = [control(CSR, funct3, A2, source), encode(&[RET])].concat();
        let end = run_under(IMAGE, code, words(&[0]), &[(A1, 0b0110)], &mut bus);
        assert_eq!(returned(end).get(A2), Some(0b1100), "funct3 {funct3}");
        assert_eq!(bus.0, left, "funct3 {funct3}");
    }
    let end = run_under(
        IMAGE,
        control(CSR + 1, 2, A2, 0),
        words(&[0]),
        &[],
        &mut OneCsr(0),
    );
    assert_eq!(stopped(end), (CODE, Stop::NoCsr { csr: CSR + 1 }, 0));
}

#[test]
fn a_run_goes_on_where_its_owner_says_after_a_wait() {
    /// `wfi`, by the privileged ISA.
    const WFI: u32 = 0x1050_0073;
    let code = [words(&[WFI]), encode(&[RET])].concat();
    let mut machine =
        Machine::new(memory(code, words(&[0])), at(CODE), at(SENTINEL), IMAGE).unwrap();
    assert_eq!(stopped(machine.run(&mut NoBus, 10)), (CODE, Stop::Wfi, 0));
    assert_eq!(machine.pc(), at(CODE));
    machine.go_on_at(at(CODE + 4));
    returned(machine.run(&mut NoBus, 10));
}

#[test]
fn an_image_s_memory_is_fetched_read_and_written() {
    // The program writes its own second instruction: `ret` in place of `unimp`.
    let store = Instruction::I(oer_analysis_riscv_decode::Base::Sw {
        base: A0,
        src: A1,
        offset: oer_analysis_riscv_decode::Imm::new_i32(4),
    });
    let code = [encode(&[store]), words(&[0])].concat();
    let memory = Memory::new(vec![Segment::new(at(CODE), Contents::Image(code))]).unwrap();
    let mut machine = Machine::new(memory, at(CODE), at(SENTINEL), IMAGE).unwrap();
    let ret = RET.encode().unwrap();
    machine.registers_mut().set(A0, CODE);
    machine.registers_mut().set(A1, ret);
    returned(machine.run(&mut NoBus, 10));
}

/// An instruction is kept as it was decoded, and is another one behind a store over any of its octets, the last alone too.
#[test]
fn an_instruction_that_ran_is_read_anew_where_the_program_wrote_over_it() {
    use oer_analysis_riscv_decode::{Base, Imm};

    const A3: Reg = Reg::constant::<13>();
    let add = |register, more| {
        Instruction::I(Base::Addi {
            dest: register,
            src1: register,
            imm: Imm::new_i32(more),
        })
    };
    let to = |offset| Imm::new_i32(offset);
    let (seven, seventeen) = (add(A2, 7), add(A2, 17));
    let (base, src) = (A0, A1);
    for (store, written, more) in [
        (
            Base::Sw {
                base,
                src,
                offset: to(0),
            },
            seven.encode().unwrap(),
            7,
        ),
        (
            Base::Sh {
                base,
                src,
                offset: to(2),
            },
            seven.encode().unwrap() >> 16,
            7,
        ),
        (
            Base::Sb {
                base,
                src,
                offset: to(3),
            },
            seventeen.encode().unwrap() >> 24,
            17,
        ),
    ] {
        // Twice: the first instruction, and behind the first time the store over it.
        let program = [
            add(A2, 1),
            Instruction::I(Base::Bne {
                offset: to(16),
                src1: A3,
                src2: Reg::ZERO,
            }),
            add(A3, 1),
            Instruction::I(store),
            Instruction::I(Base::Jal {
                dest: Reg::ZERO,
                offset: to(-16),
            }),
            RET,
        ];
        let image = Contents::Image(encode(&program));
        let memory = Memory::new(vec![Segment::new(at(CODE), image)]).unwrap();
        let mut machine = Machine::new(memory, at(CODE), at(SENTINEL), IMAGE).unwrap();
        for (register, value) in [(A0, CODE), (A1, written), (A2, 0), (A3, 0)] {
            machine.registers_mut().set(register, value);
        }
        let end = returned(machine.run(&mut NoBus, 20));
        assert_eq!(end.get(A2), Some(1 + more), "{store:?}");
    }
}
