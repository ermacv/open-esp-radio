//! Calls and out-of-function jumps of one function by a linear sweep over its
//! whole extent, independent of which code its control-flow graph reaches.
use crate::image::{Function, function_bytes};
use oer_portable_riscv::{clic, machine::float};
use oer_tools_analysis_riscv_decode::{
    Atomic, Base, Csr, CsrOp, Extensions, Float, Instruction, Integer, Multiply, Operand, Reg,
    Register, Stack, decode, length,
};
use oer_tools_analysis_riscv_model::Ledger;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum TransferKind {
    /// A linking call: the callee runs below the caller's frame.
    Call,
    /// A jump or taken conditional branch out of the function: a tail call,
    /// or an indirect jump whose target is unknown.
    Tail,
}

/// Where an unresolved indirect transfer's target register came from: the
/// last instruction of the linear sweep that wrote it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum TargetSource {
    /// A load from an `sp`-relative slot: a function pointer spilled by
    /// `core::hint::black_box`, which stack-slot value tracking resolves.
    StackSlot,
    /// A load through another register: a vtable entry or a stored function
    /// pointer.
    Memory,
    /// Any other register value.
    Register,
}

/// Where an indexed dispatch's table starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableBase {
    /// A constant the sweep computed.
    Address(u32),
    /// A register unchanged from the indexing `add` to the transfer, whose
    /// value the value analysis knows at the transfer.
    Register(u8),
}

/// One call or out-of-function jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transfer {
    pub site: u32,
    /// The target address; `None` for an indirect transfer the sweep and the
    /// value analysis cannot resolve.
    pub target: Option<u32>,
    pub kind: TransferKind,
    /// For an unresolved target, where its register came from.
    pub source: Option<TargetSource>,
    /// For an unresolved target loaded as `table[index]`, the table.
    pub table: Option<TableBase>,
    /// For an unresolved target a word load put in its register, that load.
    pub load: Option<Load>,
}

/// The word load an unresolved target comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Load {
    /// The instruction that defined the target register. It remains a
    /// producer only while no control-flow merge or register write loses it.
    pub site: u32,
    /// The complete value-analysis graph proves this load is the call's
    /// sole predecessor. This is separate from tracking its address base.
    pub exclusive_producer: bool,
    /// The register the load's address is based on, unchanged from the load
    /// to the transfer.
    pub base: u8,
    /// The load's offset from its base register: a vtable slot for a call
    /// through a trait object.
    pub offset: i32,
    /// The address loaded from, when the base register holds a constant.
    pub address: Option<u32>,
}

/// What an instruction writes to an integer register, for [`TargetSource`].
#[derive(Clone, Copy)]
enum Write {
    Load { from_sp: bool },
    Other,
}

/// The integer register `instruction` writes, and how.
fn write(instruction: &Instruction) -> Option<(u8, Write)> {
    let other = |dest: u8| Some((dest, Write::Other));
    match *instruction {
        Instruction::I(inst) => match inst {
            Base::Lb { dest, base, .. }
            | Base::Lbu { dest, base, .. }
            | Base::Lh { dest, base, .. }
            | Base::Lhu { dest, base, .. }
            | Base::Lw { dest, base, .. } => Some((
                dest.0,
                Write::Load {
                    from_sp: base.0 == 2,
                },
            )),
            Base::Lui { dest, .. }
            | Base::Auipc { dest, .. }
            | Base::Jal { dest, .. }
            | Base::Jalr { dest, .. }
            | Base::Addi { dest, .. }
            | Base::Slti { dest, .. }
            | Base::Sltiu { dest, .. }
            | Base::Xori { dest, .. }
            | Base::Ori { dest, .. }
            | Base::Andi { dest, .. }
            | Base::Slli { dest, .. }
            | Base::Srli { dest, .. }
            | Base::Srai { dest, .. }
            | Base::Add { dest, .. }
            | Base::Sub { dest, .. }
            | Base::Sll { dest, .. }
            | Base::Slt { dest, .. }
            | Base::Sltu { dest, .. }
            | Base::Xor { dest, .. }
            | Base::Srl { dest, .. }
            | Base::Sra { dest, .. }
            | Base::Or { dest, .. }
            | Base::And { dest, .. } => other(dest.0),
            Base::Beq { .. }
            | Base::Bne { .. }
            | Base::Blt { .. }
            | Base::Bge { .. }
            | Base::Bltu { .. }
            | Base::Bgeu { .. }
            | Base::Sb { .. }
            | Base::Sh { .. }
            | Base::Sw { .. }
            | Base::Fence { .. }
            | Base::Ecall
            | Base::Ebreak => None,
        },
        Instruction::M(
            Multiply::Mul { dest, .. }
            | Multiply::Mulh { dest, .. }
            | Multiply::Mulhsu { dest, .. }
            | Multiply::Mulhu { dest, .. }
            | Multiply::Div { dest, .. }
            | Multiply::Divu { dest, .. }
            | Multiply::Rem { dest, .. }
            | Multiply::Remu { dest, .. },
        )
        | Instruction::A(
            Atomic::LrW { dest, .. } | Atomic::ScW { dest, .. } | Atomic::AmoW { dest, .. },
        ) => other(dest.0),
        Instruction::Zicsr(Csr { dest, .. })
        | Instruction::Zba(Integer { dest, .. })
        | Instruction::Zbb(Integer { dest, .. })
        | Instruction::Zbs(Integer { dest, .. }) => other(dest),
        Instruction::F(Float::Operation {
            operands: [Some(Register::Integer(dest)), ..],
            ..
        }) => other(dest),
        // The Zcmp forms write several registers; none is a dispatch's
        // target source.
        Instruction::F(_) | Instruction::Zcmp(_) | Instruction::Unimp => None,
    }
}

/// The integer register `instruction` writes.
pub(crate) fn destination(instruction: &Instruction) -> Option<u8> {
    write(instruction).map(|(register, _)| register)
}

/// Table lengths beyond this are not taken from a bound.
const MAX_ENTRIES: u32 = 4096;

/// What a register holds on the way to a table dispatch. `entries` is the
/// exact number of table words the index can select, when a bounds check or
/// mask on the index states it.
#[derive(Clone, Copy)]
enum Fact {
    Constant(u32),
    /// An index below `entries`.
    Bounded {
        entries: u32,
    },
    /// An index shifted left by two: a word offset.
    Scaled {
        entries: Option<u32>,
    },
    /// A table base plus a word offset.
    TableAddress {
        base: TableBase,
        entries: Option<u32>,
    },
    /// A word loaded from a table.
    TableEntry {
        base: TableBase,
        entries: Option<u32>,
    },
}

fn bounded(entries: u32) -> Option<Fact> {
    (1..=MAX_ENTRIES)
        .contains(&entries)
        .then_some(Fact::Bounded { entries })
}

/// How `instruction` changes the dispatch facts of the register it writes.
fn fact(
    instruction: &Instruction,
    pc: u32,
    facts: &[Option<Fact>; 32],
    image: &ImageFacts<'_>,
) -> Option<Fact> {
    let get = |r: u8| {
        if r == 0 {
            Some(Fact::Constant(0))
        } else {
            facts[r as usize]
        }
    };
    match *instruction {
        Instruction::I(Base::Lui { uimm, .. }) => Some(Fact::Constant(uimm.as_u32())),
        Instruction::I(Base::Auipc { uimm, .. }) => {
            Some(Fact::Constant(pc.wrapping_add(uimm.as_u32())))
        }
        Instruction::I(Base::Addi { imm, src1, .. }) => match get(src1.0) {
            Some(Fact::Constant(value)) => Some(Fact::Constant(value.wrapping_add(imm.as_u32()))),
            _ => None,
        },
        Instruction::I(Base::Andi { imm, .. }) if imm.as_i32() >= 0 => bounded(imm.as_u32() + 1),
        Instruction::I(Base::Slli { shamt, src1, .. }) if shamt.get() == 2 => Some(Fact::Scaled {
            entries: match get(src1.0) {
                Some(Fact::Bounded { entries }) => Some(entries),
                _ => None,
            },
        }),
        Instruction::I(Base::Add { src1, src2, .. }) => {
            let base = |r: u8| match get(r) {
                Some(Fact::Constant(address)) => Some(TableBase::Address(address)),
                Some(Fact::Scaled { .. }) => None,
                _ => Some(TableBase::Register(r)),
            };
            let (base, entries) = match (get(src1.0), get(src2.0)) {
                (Some(Fact::Scaled { entries }), _) => (base(src2.0)?, entries),
                (_, Some(Fact::Scaled { entries })) => (base(src1.0)?, entries),
                // A compiler jump table indexed however the code likes.
                (Some(Fact::Constant(table)), _) | (_, Some(Fact::Constant(table)))
                    if image.is_jump_table(table) =>
                {
                    (TableBase::Address(table), None)
                }
                _ => return None,
            };
            Some(Fact::TableAddress { base, entries })
        }
        Instruction::I(Base::Lw { offset, base, .. }) => match get(base.0) {
            // An index offset by a constant still selects an entry of the
            // compiler's table.
            Some(Fact::TableAddress {
                base: TableBase::Address(table),
                entries,
            }) if image.is_jump_table(table) => Some(Fact::TableEntry {
                base: TableBase::Address(table),
                entries,
            }),
            Some(Fact::TableAddress {
                base: TableBase::Address(address),
                entries,
            }) => Some(Fact::TableEntry {
                base: TableBase::Address(address.wrapping_add(offset.as_u32())),
                entries,
            }),
            Some(Fact::TableAddress { base, entries }) if offset.as_i32() == 0 => {
                Some(Fact::TableEntry { base, entries })
            }
            _ => None,
        },
        _ => None,
    }
}

/// The direct branch and jump targets inside the function: where paths merge,
/// so no register fact survives. The set is admitted in `ledger`.
fn merges(
    bytes: &[u8],
    start: u32,
    end: u32,
    ledger: &mut Ledger<'_>,
    control: &mut dyn RunControl,
) -> Result<BTreeSet<u32>> {
    let mut targets = BTreeSet::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let pc = start + offset as u32;
        let Some((instruction, length)) = decode(&bytes[offset..], Extensions::ALL) else {
            // An encoding outside the decoder's set has its length in its
            // low bits; past one longer than 32 bits nothing is read, and
            // the sweep records a hole there.
            let Ok(length) = length(bytes[offset]) else {
                break;
            };
            offset += length.bytes();
            continue;
        };
        let displacement = match instruction {
            Instruction::I(
                Base::Jal { offset, .. }
                | Base::Beq { offset, .. }
                | Base::Bne { offset, .. }
                | Base::Blt { offset, .. }
                | Base::Bge { offset, .. }
                | Base::Bltu { offset, .. }
                | Base::Bgeu { offset, .. },
            ) => Some(offset.as_u32()),
            _ => None,
        };
        if let Some(target) = displacement.map(|d| pc.wrapping_add(d))
            && target >= start
            && target < end
        {
            ledger.add(&mut targets, target, control)?;
        }
        offset += length;
    }
    Ok(targets)
}

/// The fact an index takes on the fall-through path of a bounds check:
/// `bltu limit, index` falls through when `index <= limit`, `bgeu index,
/// limit` when `index < limit`.
fn fall_through(instruction: &Instruction, facts: &[Option<Fact>; 32]) -> Option<(u8, Fact)> {
    let constant = |r: u8| match (r, facts[r as usize]) {
        (0, _) => Some(0),
        (_, Some(Fact::Constant(value))) => Some(value),
        _ => None,
    };
    let (index, entries) = match *instruction {
        Instruction::I(Base::Bltu { src1, src2, .. }) => {
            (src2.0, constant(src1.0)?.checked_add(1)?)
        }
        Instruction::I(Base::Bgeu { src1, src2, .. }) => (src1.0, constant(src2.0)?),
        _ => return None,
    };
    (index != 0).then_some((index, bounded(entries)?))
}

/// The upper-immediate value `auipc`/`lui` gave a register, as the target base
/// of the immediately following `jalr`.
fn upper(instruction: &Instruction, pc: u32) -> Option<(u8, u32)> {
    match instruction {
        Instruction::I(Base::Lui { uimm, dest }) => Some((dest.0, uimm.as_u32())),
        Instruction::I(Base::Auipc { uimm, dest }) => {
            Some((dest.0, pc.wrapping_add(uimm.as_u32())))
        }
        _ => None,
    }
}

/// An instruction that can lower the hart's interrupt level (CLIC
/// `mintstatus.mil`) while it runs: the only way an interrupt of a level
/// can preempt a handler of the same level. Raising or lowering the
/// threshold or setting `mstatus.MIE` cannot: an interrupt preempts only
/// above both the threshold and `mil`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum LevelDrop {
    /// `mret`, `sret` or `dret`: restores `mil` from `mcause.mpil`.
    Return,
    /// A write of `mnxti`: takes the next pending interrupt and sets
    /// `mil` to its level.
    NextInterrupt,
    /// A write of `mintstatus`.
    Status,
}

impl LevelDrop {
    /// The drop an undecoded 32-bit word is.
    fn of_word(word: u32) -> Option<Self> {
        matches!(word, 0x3020_0073 | 0x1020_0073 | 0x7b20_0073).then_some(Self::Return)
    }

    /// The drop a CSR access is: a write of `mnxti` or `mintstatus` (a read,
    /// `csrrs`/`csrrc` of `x0` or 0, has no effect on either).
    pub(crate) fn of_csr(csr: u16, op: CsrOp, source: Operand) -> Option<Self> {
        let writes = match (op, source) {
            (CsrOp::Write, _) => true,
            (_, Operand::Register(register)) => register != 0,
            (_, Operand::Immediate(value)) => value != 0,
        };
        match csr {
            clic::MNXTI if writes => Some(Self::NextInterrupt),
            clic::MINTSTATUS if writes => Some(Self::Status),
            _ => None,
        }
    }
}

impl std::fmt::Display for LevelDrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Return => "a trap return",
            Self::NextInterrupt => "a write of mnxti",
            Self::Status => "a write of mintstatus",
        })
    }
}

/// The words outside the decoder's set that transfer no control: `wfi`
/// (`0x10500073`, privileged ISA, its own encoding with every other field
/// zero), which waits and continues at the next instruction, and `fence.i`
/// (`0x0000100f`, Zifencei, with its reserved fields zero). The trap returns
/// are [`LevelDrop::Return`].
const NO_TRANSFER: [u32; 2] = [0x1050_0073, 0x0000_100f];

/// Every call and out-of-function jump of `function` in `elf`.
/// What a sweep finds in one function.
pub(crate) struct Swept {
    pub transfers: Vec<Transfer>,
    /// Indirect jumps through a table of known entries, with every entry.
    pub jumps: Vec<(u32, Vec<u32>)>,
    /// Indirect calls and jumps whose targets a table of known entries gives.
    pub tables: Vec<u32>,
    /// Instructions that can lower the interrupt level, by site.
    pub level_drops: Vec<(u32, LevelDrop)>,
    /// Floating-point instructions and accesses of the floating-point CSRs
    /// (`fflags`, `frm`, `fcsr`): each traps while `mstatus.FS` is off.
    pub float_sites: Vec<u32>,
    /// Encodings the decoder refuses that are not known to carry no
    /// transfer, by site: each may hide a callee.
    pub undecoded: Vec<u32>,
    /// Calls that link `t0` (x5), the alternate link register of millicode
    /// such as `__riscv_save_N`, by site in ascending order.
    pub alternate_links: Vec<u32>,
    /// The bytes an `andi sp, sp, -N` (`N` a power of two above 16) may
    /// lower `sp` beyond a 16-byte aligned value, `N - 16`, for the largest
    /// such `N`; zero without one.
    pub realignment: u64,
}

/// `sp`'s alignment at a function's entry, which a realignment's slack is
/// counted from. SOURCE: RISC-V ELF psABI, RISC-V Calling Conventions,
/// Integer Calling Convention: "the stack pointer shall be aligned to a
/// 128-bit boundary upon procedure entry" (the ILP32F ABI of our targets).
const ENTRY_ALIGNMENT: u64 = 16;

/// The slack of `andi sp, sp, imm` beyond [`ENTRY_ALIGNMENT`], when the
/// mask is `-N` for a power of two `N` above it.
fn realignment(instruction: &Instruction) -> Option<u64> {
    let Instruction::I(Base::Andi {
        dest: Reg(2),
        src1: Reg(2),
        imm,
    }) = *instruction
    else {
        return None;
    };
    let alignment = u64::from(imm.as_i32().unsigned_abs());
    (imm.as_i32() < 0 && alignment.is_power_of_two() && alignment > ENTRY_ALIGNMENT)
        .then(|| alignment - ENTRY_ALIGNMENT)
}

pub(crate) fn transfers(
    image: &ImageFacts<'_>,
    function: &Function,
    ledger: &mut Ledger<'_>,
    control: &mut dyn RunControl,
) -> Result<Swept> {
    let bytes = function_bytes(image.file(), function)?;
    let (start, end) = (function.address, function.address + function.size);
    let outside = |target: u32| target < start || target >= end;
    let mut transfers = Vec::new();
    let mut jumps = Vec::new();
    let mut tables = Vec::new();
    let mut offset = 0usize;
    let mut previous: Option<(u8, u32)> = None;
    let mut writes = [None::<Write>; 32];
    let merges = merges(bytes, start, end, ledger, control)?;
    let mut facts = [None::<Fact>; 32];
    let mut loads = [None::<Load>; 32];
    let mut level_drops = Vec::new();
    let mut float_sites = Vec::new();
    let mut undecoded = Vec::new();
    let mut alternate_links = Vec::new();
    let mut realigned = 0;
    while offset < bytes.len() {
        let pc = start + offset as u32;
        if merges.contains(&pc) {
            facts = [None; 32];
            loads = [None; 32];
        }
        let Some((instruction, length)) = decode(&bytes[offset..], Extensions::ALL) else {
            // An encoding outside the decoder's set has its length in its low
            // bits. A trap return, `wfi` or `fence.i` carries no direct
            // transfer; any other may be a call or jump the sweep cannot
            // see, such as a Zcmt `cm.jalt`, and is recorded as undecoded.
            let word = bytes
                .get(offset..offset + 4)
                .map(|word| u32::from_le_bytes(word.try_into().expect("4 bytes")));
            match word.and_then(LevelDrop::of_word) {
                Some(drop) => ledger.push(&mut level_drops, (pc, drop), control)?,
                None if word.is_some_and(|word| NO_TRANSFER.contains(&word)) => {}
                None => ledger.push(&mut undecoded, pc, control)?,
            }
            // Past an instruction longer than 32 bits nothing is read: its
            // hole, recorded above, stands for the rest of the function.
            let Ok(length) = length(bytes[offset]) else {
                break;
            };
            offset += length.bytes();
            previous = None;
            facts = [None; 32];
            loads = [None; 32];
            continue;
        };
        if let Instruction::Zicsr(Csr {
            op, source, csr, ..
        }) = instruction
            && let Some(drop) = LevelDrop::of_csr(csr, op, source)
        {
            ledger.push(&mut level_drops, (pc, drop), control)?;
        }
        if matches!(
            instruction,
            Instruction::F(_)
                | Instruction::Zicsr(Csr {
                    csr: float::FFLAGS..=float::FCSR,
                    ..
                })
        ) {
            ledger.push(&mut float_sites, pc, control)?;
        }
        if let Some(slack) = realignment(&instruction) {
            realigned = realigned.max(slack);
        }
        if let Instruction::I(Base::Jal { dest: Reg(5), .. } | Base::Jalr { dest: Reg(5), .. }) =
            instruction
        {
            ledger.push(&mut alternate_links, pc, control)?;
        }
        let resolved = |target: u32, kind| Transfer {
            site: pc,
            target: Some(target),
            kind,
            source: None,
            table: None,
            load: None,
        };
        match instruction {
            Instruction::I(
                Base::Beq { offset, .. }
                | Base::Bne { offset, .. }
                | Base::Blt { offset, .. }
                | Base::Bge { offset, .. }
                | Base::Bltu { offset, .. }
                | Base::Bgeu { offset, .. },
            ) => {
                let target = pc.wrapping_add(offset.as_u32());
                if outside(target) {
                    ledger.push(
                        &mut transfers,
                        resolved(target, TransferKind::Tail),
                        control,
                    )?;
                }
            }
            Instruction::I(Base::Jal {
                offset: displacement,
                dest,
            }) => {
                let target = pc.wrapping_add(displacement.as_u32());
                if matches!(dest.0, 1 | 5) {
                    ledger.push(
                        &mut transfers,
                        resolved(target, TransferKind::Call),
                        control,
                    )?;
                } else if outside(target) {
                    ledger.push(
                        &mut transfers,
                        resolved(target, TransferKind::Tail),
                        control,
                    )?;
                }
            }
            Instruction::I(Base::Jalr {
                offset: displacement,
                base,
                dest,
            }) => {
                let link = matches!(dest.0, 1 | 5);
                // The link's relocations name a compiler table exactly; a
                // bounds check or mask only bounds the index.
                let dispatched = match facts[base.0 as usize] {
                    Some(Fact::TableEntry {
                        base: TableBase::Address(table),
                        entries,
                    }) if displacement.as_i32() == 0 => {
                        match crate::image::jump_table(image, table, ledger, control)? {
                            Some(entries) => Some(entries),
                            None => match entries {
                                Some(entries) => crate::image::words(
                                    image,
                                    table,
                                    u64::from(entries),
                                    ledger,
                                    control,
                                )?,
                                None => None,
                            },
                        }
                    }
                    _ => None,
                };
                let kind = if link {
                    TransferKind::Call
                } else {
                    TransferKind::Tail
                };
                match previous {
                    Some((register, value)) if register == base.0 => {
                        let target = value.wrapping_add(displacement.as_u32()) & !1;
                        if link || outside(target) {
                            ledger.push(&mut transfers, resolved(target, kind), control)?;
                        }
                    }
                    // `ret`: a return, not a transfer.
                    _ if dest.0 == 0 && matches!(base.0, 1 | 5) && displacement.as_i32() == 0 => {}
                    // A table of exactly known length: each entry is a
                    // call, or a jump out of the function; the sweep
                    // already covers jumps inside it.
                    _ if dispatched.is_some() => {
                        ledger.push(&mut tables, pc, control)?;
                        if !link {
                            let mut entries = Vec::new();
                            for &entry in dispatched.iter().flatten() {
                                ledger.push(&mut entries, entry, control)?;
                            }
                            ledger.push(&mut jumps, (pc, entries), control)?;
                        }
                        let mut targets = Vec::new();
                        // A Rust function pointer is never null: a zero
                        // entry is an empty `Option<fn>` slot.
                        for &word in dispatched.iter().flatten() {
                            let target = word & !1;
                            if word != 0 && (link || outside(target)) {
                                ledger.push(&mut targets, target, control)?;
                            }
                        }
                        targets.sort_unstable();
                        targets.dedup();
                        for target in targets {
                            ledger.push(&mut transfers, resolved(target, kind), control)?;
                        }
                    }
                    _ => ledger.push(
                        &mut transfers,
                        Transfer {
                            site: pc,
                            target: None,
                            kind,
                            source: Some(match writes[base.0 as usize] {
                                Some(Write::Load { from_sp: true }) => TargetSource::StackSlot,
                                Some(Write::Load { from_sp: false }) => TargetSource::Memory,
                                _ => TargetSource::Register,
                            }),
                            table: match facts[base.0 as usize] {
                                Some(Fact::TableEntry { base, .. }) => Some(base),
                                _ => None,
                            },
                            load: (displacement.as_i32() == 0)
                                .then_some(loads[base.0 as usize])
                                .flatten(),
                        },
                        control,
                    )?,
                }
            }
            // cm.popret and cm.popretz return through ra.
            Instruction::Zcmp(Stack::Pop { ret: Some(_), .. }) => {}
            _ => {}
        }
        previous = upper(&instruction, pc);
        let next = fact(&instruction, pc, &facts, image);
        let load = match instruction {
            Instruction::I(Base::Lw { offset, base, .. }) => Some(Load {
                site: pc,
                exclusive_producer: false,
                base: base.0,
                offset: offset.as_i32(),
                address: match facts[base.0 as usize] {
                    Some(Fact::Constant(value)) => Some(value.wrapping_add(offset.as_u32())),
                    _ => None,
                },
            }),
            _ => None,
        };
        if let Some((register, how)) = write(&instruction) {
            writes[register as usize] = Some(how);
            // A load based on this register no longer names its address,
            // unless the address was known when it loaded.
            for entry in &mut loads {
                if entry.is_some_and(|load| load.base == register && load.address.is_none()) {
                    *entry = None;
                }
            }
            loads[register as usize] = load;
            // A fact indexed off this register no longer holds.
            for fact in &mut facts {
                if let Some(
                    Fact::TableAddress {
                        base: TableBase::Register(r),
                        ..
                    }
                    | Fact::TableEntry {
                        base: TableBase::Register(r),
                        ..
                    },
                ) = *fact
                    && r == register
                {
                    *fact = None;
                }
            }
            facts[register as usize] = next;
        }
        if let Some((index, fact)) = fall_through(&instruction, &facts) {
            facts[index as usize] = Some(fact);
        }
        // Code after a trap or unconditional transfer needs independent facts.
        if matches!(
            instruction,
            Instruction::Unimp | Instruction::I(Base::Jal { dest: Reg(0), .. } | Base::Jalr { .. })
        ) {
            facts = [None; 32];
            loads = [None; 32];
        }
        offset += length;
    }
    Ok(Swept {
        transfers,
        jumps,
        tables,
        level_drops,
        float_sites,
        undecoded,
        alternate_links,
        realignment: realigned,
    })
}
