//! The decoder's two descriptions of an instruction checked against each
//! other on the machine: its effects (`flow`, `memory`, `value`), which the
//! machine runs, and the registers it says the instruction reads and writes
//! (`reads`, `writes`). For each encoding the machine runs: on three states
//! of the registers, a step changes no register outside `writes`; on the
//! first, each register outside `reads`, changed before the step, changes
//! nothing the step does (the registers of `writes`, the program counter,
//! the bus's accesses).

use super::extensions::IMAGE;
use super::{
    Bus, CODE, Called, Contents, End, Loaded, Machine, Memory, Reg, Registers, Repeat, SENTINEL,
    Segment, Stop, Stored, Width,
};
use oer_analysis_riscv_decode::{Register, decode};
use oer_portable_values_address_space::{Address, Image};

/// What a step asked of the bus: each load's and store's address, width and
/// value, and each transfer's target.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Recording(Vec<(u8, u32, u32)>);

impl Bus for Recording {
    /// A load answers a value its address gives, so that an address made
    /// from another register reads another value.
    fn load(
        &mut self,
        address: Address<Image>,
        width: Width,
        _: Address<Image>,
        _: Repeat,
    ) -> Loaded {
        let address = address.get();
        let value = address.rotate_left(7) ^ 0x9e37_79b9;
        self.0.push((0, address, u32::from(width.bytes())));
        Loaded::Value(value)
    }
    fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
        _: Address<Image>,
    ) -> Stored {
        self.0
            .push((1, address.get(), value ^ u32::from(width.bytes())));
        Stored::Done
    }
    fn call(&mut self, target: Address<Image>, _: &mut Registers) -> Called {
        self.0.push((2, target.get(), 0));
        Called::NotTaken
    }
}

/// The value state `state` gives register `x<n>`.
fn value(state: u32, n: usize) -> u32 {
    let seed = state.wrapping_mul(0x85eb_ca6b) ^ (n as u32).wrapping_mul(0xc2b2_ae35);
    seed.rotate_left(13).wrapping_mul(0x27d4_eb2f) ^ 0x1656_67b1
}

/// One step of `bytes` from `registers`: the registers after it, its
/// program counter, the bus's record; none where the machine does not run
/// the encoding.
fn step(
    bytes: &[u8],
    registers: &[u32; 32],
) -> Option<([Option<u32>; 32], Option<u32>, Recording)> {
    let memory = Memory::new(vec![Segment::new(
        Address::new(CODE),
        Contents::Code(bytes.to_vec()),
    )])
    .expect("one segment");
    let mut machine = Machine::new(memory, Address::new(CODE), Address::new(SENTINEL), IMAGE)
        .expect("the sentinel apart");
    for (n, &value) in registers.iter().enumerate().skip(1) {
        machine.registers_mut().set(Reg::every()[n], value);
    }
    let mut bus = Recording::default();
    let end = machine.run(&mut bus, 1);
    let pc = match end {
        End::Stopped {
            stop: Stop::Undecoded { .. },
            steps: 0,
            ..
        } => return None,
        End::Stopped {
            stop: Stop::Budget,
            pc,
            ..
        } => Some(pc.get()),
        // A stop (a trap, a misaligned access) leaves the program counter.
        End::Stopped { .. } | End::Returned { .. } => None,
    };
    let after = Reg::every().map(|register| machine.registers_mut().get(register));
    Some((after, pc, bus))
}

/// The states every encoding is stepped from.
const STATES: u32 = 3;

/// Check one encoding; how many steps it took, none where the machine does
/// not run it.
fn check(bytes: &[u8]) -> Option<u32> {
    let decoded = decode(bytes, IMAGE.extensions()).ok()?;
    let instruction = decoded.instruction();
    let (reads, writes) = (instruction.reads(), instruction.writes());
    let mut steps = 0;
    for state in 0..STATES {
        let before: [u32; 32] = core::array::from_fn(|n| if n == 0 { 0 } else { value(state, n) });
        let (after, pc, bus) = step(bytes, &before)?;
        steps += 1;
        for (n, register) in Reg::every().into_iter().enumerate().skip(1) {
            assert!(
                after[n] == Some(before[n]) || writes.contains(Register::Integer(register)),
                "{instruction:?} ({bytes:02x?}) changed x{n}, which `writes` does not name"
            );
        }
        // Each register outside `reads`, changed, from the first state.
        if state > 0 {
            continue;
        }
        let written: Vec<usize> = writes.integers().map(Reg::get).collect();
        for n in 1..32 {
            if reads.contains(Register::Integer(Reg::every()[n])) {
                continue;
            }
            let mut other = before;
            other[n] = !before[n];
            let (other_after, other_pc, other_bus) = step(bytes, &other)?;
            steps += 1;
            for &w in &written {
                if w == n {
                    continue;
                }
                assert_eq!(
                    other_after[w], after[w],
                    "{instruction:?} ({bytes:02x?}): x{n}, which `reads` does not name, changed x{w}"
                );
            }
            assert_eq!(
                (other_pc, &other_bus),
                (pc, &bus),
                "{instruction:?} ({bytes:02x?}): x{n}, which `reads` does not name, changed the step"
            );
        }
    }
    Some(steps)
}

/// The register fields of a 32-bit encoding: `rd`, `rs1`, `rs2`, with
/// `x0`, the link registers and one register in two fields among them.
const FIELDS: [(u32, u32, u32); 5] = [
    (10, 11, 12),
    (11, 11, 11),
    (0, 11, 12),
    (10, 0, 0),
    (1, 5, 2),
];

#[test]
fn a_step_changes_what_writes_names_and_depends_on_what_reads_names() {
    let mut encodings = 0_u32;
    // Every 16-bit parcel.
    for parcel in 0_u16..=u16::MAX {
        if parcel & 0b11 == 0b11 {
            continue;
        }
        if check(&parcel.to_le_bytes()).is_some() {
            encodings += 1;
        }
    }
    let compressed = encodings;
    // Every opcode, `funct3` and `funct7` of a 32-bit encoding, with the
    // register fields above; an immediate takes its bits from those fields.
    for opcode in (0_u32..0x80).filter(|opcode| opcode & 0b11 == 0b11) {
        for funct3 in 0..8 {
            for funct7 in 0..0x80 {
                for (rd, rs1, rs2) in FIELDS {
                    let word =
                        funct7 << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode;
                    if check(&word.to_le_bytes()).is_some() {
                        encodings += 1;
                    }
                }
            }
        }
    }
    // Both lengths run: the 16-bit forms and the others.
    assert!(
        compressed > 0 && encodings > compressed,
        "{compressed} {encodings}"
    );
}
