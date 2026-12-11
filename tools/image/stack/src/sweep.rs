//! Calls and out-of-function jumps of one function by a linear sweep over its
//! whole extent, independent of which code its control-flow graph reaches.
use crate::image::{Function, function_bytes};
use oer_portable_riscv::{clic, machine::float};
use oer_tools_analysis_riscv_decode::{
    Access, AccessKind, Comparison, Computation, Csr, Direction, Extensions, Flow, Input,
    Instruction, IntegerOp, Link, LoadWidth, Memory, Reg, Register, StackAccess, TableJump, Target,
    Trap, Undecoded, decode, list_registers,
};
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::BTreeSet;

/// The refusal of a Zcmt table jump at `pc` in a function's code: no
/// image sets up `jvt`, and the analysis does not read its table.
fn table_jump(pc: u32, jump: TableJump) -> Error {
    let name = if jump.links() { "cm.jalt" } else { "cm.jt" };
    Error::new(
        ErrorCode::Incompatible,
        format!(
            "{name} {} at {pc:#010x}: a Zcmt table jump; images do not set up `jvt`, \
             and the analysis reads no jump-vector table",
            jump.index
        ),
    )
}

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

/// A dispatch through a compiler's jump table (a `.LJTI` label) whose
/// address the function's code made: what the jump-table check
/// ([`crate::jump_tables`]) reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableDispatch {
    /// The indirect jump or call.
    pub site: u32,
    /// The table's start.
    pub table: u32,
    /// The instruction that began the table's address (`lui`, `auipc`),
    /// with no merge of paths between it and the dispatch.
    pub made: u32,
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

/// How `instruction` writes the integer `register`, one of its writes: a
/// load from memory, from an `sp`-relative slot when its base is `sp` or
/// it is a Zcmp pop, or any other way.
fn write(instruction: Instruction, register: Reg) -> Write {
    match instruction.memory() {
        Memory::Access(Access {
            base,
            kind:
                AccessKind::Load {
                    into: Register::Integer(into),
                    ..
                },
            ..
        }) if into == register => Write::Load {
            from_sp: base == Reg::SP,
        },
        Memory::Stack(StackAccess {
            list,
            direction: Direction::Pop,
            ..
        }) if list_registers(list).any(|loaded| loaded == register) => {
            Write::Load { from_sp: true }
        }
        _ => Write::Other,
    }
}

/// Table lengths beyond this are not taken from a bound.
const MAX_ENTRIES: u32 = 4096;

/// What a register holds on the way to a table dispatch. `entries` is the
/// exact number of table words the index can select, when a bounds check or
/// mask on the index states it.
#[derive(Clone, Copy)]
enum Fact {
    /// A constant, with the site whose instruction began it (`lui`,
    /// `auipc`, `li`), where code made it: none for `zero`.
    Constant { value: u32, made: Option<u32> },
    /// An index below `entries`.
    Bounded { entries: u32 },
    /// An index shifted left by two: a word offset.
    Scaled { entries: Option<u32> },
    /// A table base plus a word offset. `made` is the site that began a
    /// constant base, where code made it.
    TableAddress {
        base: TableBase,
        entries: Option<u32>,
        made: Option<u32>,
    },
    /// A word loaded from a table.
    TableEntry {
        base: TableBase,
        entries: Option<u32>,
        made: Option<u32>,
    },
}

/// A word load into an integer register (`lw`, `c.lw`, `c.lwsp`): its
/// access.
fn word_load(instruction: &Instruction) -> Option<Access> {
    match instruction.memory() {
        Memory::Access(
            access @ Access {
                kind:
                    AccessKind::Load {
                        into: Register::Integer(_),
                        width: LoadWidth::Word,
                    },
                ..
            },
        ) => Some(access),
        _ => None,
    }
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
    let get = |r: Reg| {
        if r == Reg::ZERO {
            Some(Fact::Constant {
                value: 0,
                made: None,
            })
        } else {
            facts[r.get()]
        }
    };
    if let Some(load) = word_load(instruction) {
        return match get(load.base) {
            // An index offset by a constant still selects an entry of the
            // compiler's table.
            Some(Fact::TableAddress {
                base: TableBase::Address(table),
                entries,
                made,
            }) if image.is_jump_table(table) => Some(Fact::TableEntry {
                base: TableBase::Address(table),
                entries,
                made,
            }),
            Some(Fact::TableAddress {
                base: TableBase::Address(address),
                entries,
                made,
            }) => Some(Fact::TableEntry {
                base: TableBase::Address(address.wrapping_add(load.displacement.cast_unsigned())),
                entries,
                made,
            }),
            Some(Fact::TableAddress {
                base,
                entries,
                made,
            }) if load.displacement == 0 => Some(Fact::TableEntry {
                base,
                entries,
                made,
            }),
            _ => None,
        };
    }
    let computation = instruction.value().single()?;
    if let Some(value) = computation.constant(pc) {
        return Some(Fact::Constant {
            value,
            made: Some(pc),
        });
    }
    match (computation.op, computation.left, computation.right) {
        (IntegerOp::Add, Input::Register(src1), Input::Immediate(imm)) => match get(src1) {
            Some(Fact::Constant { value, made }) => Some(Fact::Constant {
                value: value.wrapping_add(imm),
                made,
            }),
            _ => None,
        },
        (IntegerOp::And, Input::Register(_), Input::Immediate(imm)) if imm.cast_signed() >= 0 => {
            bounded(imm + 1)
        }
        (IntegerOp::Shl, Input::Register(src1), Input::Immediate(2)) => Some(Fact::Scaled {
            entries: match get(src1) {
                Some(Fact::Bounded { entries }) => Some(entries),
                _ => None,
            },
        }),
        (IntegerOp::Add, Input::Register(src1), Input::Register(src2)) => {
            let base = |r: Reg| match get(r) {
                Some(Fact::Constant { value, made }) => Some((TableBase::Address(value), made)),
                Some(Fact::Scaled { .. }) => None,
                _ => Some((TableBase::Register(r.number()), None)),
            };
            let ((base, made), entries) = match (get(src1), get(src2)) {
                (Some(Fact::Scaled { entries }), _) => (base(src2)?, entries),
                (_, Some(Fact::Scaled { entries })) => (base(src1)?, entries),
                // A compiler jump table indexed however the code likes.
                (Some(Fact::Constant { value: table, made }), _)
                | (_, Some(Fact::Constant { value: table, made }))
                    if image.is_jump_table(table) =>
                {
                    ((TableBase::Address(table), made), None)
                }
                _ => return None,
            };
            Some(Fact::TableAddress {
                base,
                entries,
                made,
            })
        }
        // Zba `sh2add`: the index, rs1, scaled by a word, plus the base, rs2.
        // Only the shifted operand is an index; the compiler-table case of
        // `add`, with the table in either operand, is not admitted.
        (IntegerOp::ShiftAdd2, Input::Register(left), Input::Register(right)) => {
            let entries = match get(left) {
                Some(Fact::Bounded { entries }) => Some(entries),
                _ => None,
            };
            let (base, made) = match get(right) {
                Some(Fact::Constant { value, made }) => (TableBase::Address(value), made),
                Some(Fact::Scaled { .. }) => return None,
                _ => (TableBase::Register(right.number()), None),
            };
            Some(Fact::TableAddress {
                base,
                entries,
                made,
            })
        }
        _ => None,
    }
}

/// The direct branch and jump targets inside the function: where paths merge,
/// so no register fact survives.
fn merges(bytes: &[u8], start: u32, end: u32, set: Extensions) -> BTreeSet<u32> {
    let mut targets = BTreeSet::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let pc = start + offset as u32;
        let (instruction, length) = match decode(&bytes[offset..], set) {
            Ok(decoded) => (decoded.instruction(), decoded.length().bytes()),
            // An encoding outside the decoder's set has its length in its
            // low bits; past one longer than 32 bits nothing is read, and
            // the sweep records a hole there.
            Err(undecoded) => {
                let Some(length) = undecoded.length() else {
                    break;
                };
                offset += length.bytes();
                continue;
            }
        };
        let displacement = match instruction.flow() {
            Flow::Branch { offset, .. }
            | Flow::Jump {
                target: Target::Direct { offset },
                ..
            } => Some(offset.as_u32()),
            _ => None,
        };
        if let Some(target) = displacement.map(|d| pc.wrapping_add(d))
            && target >= start
            && target < end
        {
            targets.insert(target);
        }
        offset += length;
    }
    targets
}

/// The fact an index takes on the fall-through path of a bounds check:
/// `bltu limit, index` falls through when `index <= limit`, `bgeu index,
/// limit` when `index < limit`.
fn fall_through(instruction: &Instruction, facts: &[Option<Fact>; 32]) -> Option<(Reg, Fact)> {
    let constant = |r: Reg| match (r, facts[r.get()]) {
        (Reg::ZERO, _) => Some(0),
        (_, Some(Fact::Constant { value, .. })) => Some(value),
        _ => None,
    };
    let Flow::Branch {
        comparison,
        left,
        right,
        ..
    } = instruction.flow()
    else {
        return None;
    };
    let (index, entries) = match comparison {
        Comparison::LessUnsigned => (right, constant(left)?.checked_add(1)?),
        Comparison::GreaterOrEqualUnsigned => (left, constant(right)?),
        Comparison::Equal
        | Comparison::NotEqual
        | Comparison::Less
        | Comparison::GreaterOrEqual => {
            return None;
        }
    };
    (index != Reg::ZERO).then_some((index, bounded(entries)?))
}

/// The upper-immediate value `auipc`/`lui` gave a register, as the target base
/// of the immediately following `jalr`.
fn upper(instruction: &Instruction, pc: u32) -> Option<(Reg, u32)> {
    let computation = instruction.value().single()?;
    Some((computation.dest, computation.constant(pc)?))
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
    /// The drop a CSR access is: a write of `mnxti` or `mintstatus` (a read,
    /// `csrrs`/`csrrc` of `x0` or 0, has no effect on either).
    pub(crate) fn of_csr(access: Csr) -> Option<Self> {
        match access.csr {
            clic::MNXTI if access.writes_csr() => Some(Self::NextInterrupt),
            clic::MINTSTATUS if access.writes_csr() => Some(Self::Status),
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

/// Every call and out-of-function jump of `function` in `elf`.
/// What a sweep finds in one function.
pub(crate) struct Swept {
    pub transfers: Vec<Transfer>,
    /// Indirect jumps through a table of known entries, with every entry.
    pub jumps: Vec<(u32, Vec<u32>)>,
    /// Indirect calls and jumps whose targets a table of known entries gives.
    pub tables: Vec<u32>,
    /// Those whose table is a compiler's jump table at a constant address
    /// code made, by site.
    pub compiler_tables: Vec<TableDispatch>,
    /// Instructions that can lower the interrupt level, by site.
    pub level_drops: Vec<(u32, LevelDrop)>,
    /// Writes of the state a trap return restores the level from, or of
    /// the level's threshold: `mcause` (its `mpil` under the CLIC) and
    /// `mintthresh`, by site and CSR.
    pub trap_state_writes: Vec<(u32, u16)>,
    /// Floating-point instructions and accesses of the floating-point CSRs
    /// (`fflags`, `frm`, `fcsr`): each traps while `mstatus.FS` is off.
    pub float_sites: Vec<u32>,
    /// Encodings the decoder refuses that are not known to carry no
    /// transfer, by site: each may hide a callee.
    pub undecoded: Vec<u32>,
    /// Encodings the decoder knows whose extensions (`needs`) the image
    /// does not declare, by site: each may hide a callee, and none belongs
    /// in the image.
    pub outside_set: Vec<(u32, Extensions)>,
    /// Calls that link `t0` (x5), the alternate link register of millicode
    /// such as `__riscv_save_N`, by site in ascending order.
    pub alternate_links: Vec<u32>,
    /// Its returns (`ret`, `jr t0`, `cm.popret`), by site with the register
    /// each returns through.
    pub returns: Vec<(u32, u8)>,
    /// Whether any of its instructions writes `t0`.
    pub writes_t0: bool,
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
    let Some(Computation {
        op: IntegerOp::And,
        dest: Reg::SP,
        left: Input::Register(Reg::SP),
        right: Input::Immediate(imm),
    }) = instruction.value().single()
    else {
        return None;
    };
    let imm = imm.cast_signed();
    let alignment = u64::from(imm.unsigned_abs());
    (imm < 0 && alignment.is_power_of_two() && alignment > ENTRY_ALIGNMENT)
        .then(|| alignment - ENTRY_ALIGNMENT)
}

/// Rule 3 (`tasks/628`): a jump through `t0`, the alternate link register,
/// is a return of its function where every transfer into the function links
/// `t0` (`links`, the register each entry links in, at least one), the
/// function does not write `t0`, and the jump is its only way out (`exits`,
/// its returns, tail transfers and indirect jumps). Anywhere else it is an
/// indirect jump. The one definition for the archives' functions and the
/// image's.
pub fn alternate_return(
    links: impl IntoIterator<Item = u8>,
    writes_t0: bool,
    exits: usize,
) -> bool {
    let mut links = links.into_iter().peekable();
    links.peek().is_some() && links.all(|link| link == Reg::T0.number()) && !writes_t0 && exits == 1
}

pub(crate) fn transfers(
    image: &ImageFacts<'_>,
    function: &Function,
    control: &mut Work,
) -> Result<Swept> {
    let bytes = function_bytes(image.file(), function)?;
    // The image's declared set: a Zcmt table jump in it is named and
    // refused (`table_jump`).
    let set = crate::set::of_image(image)?;
    let (start, end) = (function.address, function.address + function.size);
    let outside = |target: u32| target < start || target >= end;
    let mut transfers = Vec::new();
    let mut jumps = Vec::new();
    let mut tables = Vec::new();
    let mut compiler_tables = Vec::new();
    let mut offset = 0usize;
    let mut previous: Option<(Reg, u32)> = None;
    let mut writes = [None::<Write>; 32];
    let merges = merges(bytes, start, end, set);
    let mut facts = [None::<Fact>; 32];
    let mut loads = [None::<Load>; 32];
    let mut level_drops = Vec::new();
    let mut trap_state_writes = Vec::new();
    let mut float_sites = Vec::new();
    let mut undecoded = Vec::new();
    let mut outside_set = Vec::new();
    let mut alternate_links = Vec::new();
    let mut returns = Vec::new();
    let mut writes_t0 = false;
    let mut realigned = 0;
    while offset < bytes.len() {
        let pc = start + offset as u32;
        if merges.contains(&pc) {
            facts = [None; 32];
            loads = [None; 32];
        }
        let (instruction, length) = match decode(&bytes[offset..], set) {
            Ok(decoded) => (decoded.instruction(), decoded.length().bytes()),
            Err(Undecoded::TableJump(jump)) => return Err(table_jump(pc, jump)),
            // An encoding the decoder knows of extensions the image does
            // not declare: assembly, or code built with other flags. Its own
            // finding, beside the undecoded; the sweep cannot see it either.
            Err(Undecoded::NotSelected { length, needs }) => {
                outside_set.push((pc, needs));
                offset += length.bytes();
                previous = None;
                facts = [None; 32];
                loads = [None; 32];
                continue;
            }
            Err(
                refusal @ (Undecoded::Empty
                | Undecoded::Truncated { .. }
                | Undecoded::LongerThan32Bits
                | Undecoded::Outside { .. }),
            ) => {
                // An encoding outside the decoder's set has its length in its low
                // bits. It may be a call or jump the sweep cannot see, such as
                // a custom opcode, and is recorded as undecoded.
                undecoded.push(pc);
                // Past an instruction longer than 32 bits nothing is read: its
                // hole, recorded above, stands for the rest of the function.
                let Some(length) = refusal.length() else {
                    break;
                };
                offset += length.bytes();
                previous = None;
                facts = [None; 32];
                loads = [None; 32];
                continue;
            }
        };
        let csr = instruction.csr();
        if let Some(access) = csr
            && let Some(drop) = LevelDrop::of_csr(access)
        {
            level_drops.push((pc, drop));
        }
        if let Some(access) = csr
            && access.writes_csr()
            && matches!(
                access.csr,
                oer_portable_riscv::machine::MCAUSE | clic::MINTTHRESH
            )
        {
            trap_state_writes.push((pc, access.csr));
        }
        // A trap return restores `mil` from `mcause.mpil`.
        if let Flow::TrapReturn(_) = instruction.flow() {
            level_drops.push((pc, LevelDrop::Return));
        }
        // A float register read or written, or a float CSR accessed.
        if instruction.reads().union(instruction.writes()).has_float()
            || csr.is_some_and(|access| (float::FFLAGS..=float::FCSR).contains(&access.csr))
        {
            float_sites.push(pc);
        }
        if let Some(slack) = realignment(&instruction) {
            realigned = realigned.max(slack);
        }
        let flow = instruction.flow();
        if let Flow::Jump {
            link: Link::Call(Reg::T0),
            ..
        } = flow
        {
            alternate_links.push(pc);
        }
        let resolved = |target: u32, kind| Transfer {
            site: pc,
            target: Some(target),
            kind,
            source: None,
            table: None,
            load: None,
        };
        match flow {
            Flow::Branch { offset, .. } => {
                let target = pc.wrapping_add(offset.as_u32());
                if outside(target) {
                    transfers.push(resolved(target, TransferKind::Tail));
                }
            }
            Flow::Jump {
                target: Target::Direct { offset },
                link,
            } => {
                let target = pc.wrapping_add(offset.as_u32());
                if matches!(link, Link::Call(_)) {
                    transfers.push(resolved(target, TransferKind::Call));
                } else if outside(target) {
                    transfers.push(resolved(target, TransferKind::Tail));
                }
            }
            // A return through a register an `auipc`/`lui` just set, which
            // the instruction itself does not write, goes where that value
            // says: a jump, not a return.
            Flow::Return { through } => match previous {
                Some((register, value))
                    if register == through
                        && !instruction.writes().contains(Register::Integer(through)) =>
                {
                    let target = value & !1;
                    if outside(target) {
                        transfers.push(resolved(target, TransferKind::Tail));
                    }
                }
                _ => returns.push((pc, through.number())),
            },
            Flow::Jump {
                target:
                    Target::Indirect {
                        base,
                        offset: displacement,
                    },
                link,
            } => {
                let link = matches!(link, Link::Call(_));
                // The link's relocations name a compiler table exactly; a
                // bounds check or mask only bounds the index.
                let dispatched = match facts[base.get()] {
                    Some(Fact::TableEntry {
                        base: TableBase::Address(table),
                        entries,
                        made,
                    }) if displacement.as_i32() == 0 => {
                        match crate::image::jump_table(image, table, control)? {
                            Some(entries) => {
                                if let Some(made) = made {
                                    compiler_tables.push(TableDispatch {
                                        site: pc,
                                        table,
                                        made,
                                    });
                                }
                                Some(entries)
                            }
                            None => match entries {
                                Some(entries) => {
                                    crate::image::words(image, table, u64::from(entries), control)?
                                }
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
                    Some((register, value)) if register == base => {
                        let target = value.wrapping_add(displacement.as_u32()) & !1;
                        if link || outside(target) {
                            transfers.push(resolved(target, kind));
                        }
                    }
                    // A table of exactly known length: each entry is a
                    // call, or a jump out of the function; the sweep
                    // already covers jumps inside it.
                    _ if dispatched.is_some() => {
                        tables.push(pc);
                        if !link {
                            let mut entries = Vec::new();
                            for &entry in dispatched.iter().flatten() {
                                entries.push(entry);
                            }
                            jumps.push((pc, entries));
                        }
                        let mut targets = Vec::new();
                        // A Rust function pointer is never null: a zero
                        // entry is an empty `Option<fn>` slot.
                        for &word in dispatched.iter().flatten() {
                            let target = word & !1;
                            if word != 0 && (link || outside(target)) {
                                targets.push(target);
                            }
                        }
                        targets.sort_unstable();
                        targets.dedup();
                        for target in targets {
                            transfers.push(resolved(target, kind));
                        }
                    }
                    _ => transfers.push(Transfer {
                        site: pc,
                        target: None,
                        kind,
                        source: Some(match writes[base.get()] {
                            Some(Write::Load { from_sp: true }) => TargetSource::StackSlot,
                            Some(Write::Load { from_sp: false }) => TargetSource::Memory,
                            _ => TargetSource::Register,
                        }),
                        table: match facts[base.get()] {
                            Some(Fact::TableEntry { base, .. }) => Some(base),
                            _ => None,
                        },
                        load: (displacement.as_i32() == 0)
                            .then_some(loads[base.get()])
                            .flatten(),
                    }),
                }
            }
            Flow::Next | Flow::TrapReturn(_) | Flow::Trap(_) => {}
        }
        previous = upper(&instruction, pc);
        let next = fact(&instruction, pc, &facts, image);
        let load = word_load(&instruction).map(|access| Load {
            site: pc,
            base: access.base.number(),
            offset: access.displacement,
            address: match facts[access.base.get()] {
                Some(Fact::Constant { value, .. }) => {
                    Some(value.wrapping_add(access.displacement.cast_unsigned()))
                }
                _ => None,
            },
        });
        for register in instruction.writes().integers() {
            writes_t0 |= register == Reg::T0;
            writes[register.get()] = Some(write(instruction, register));
            // A load based on this register no longer names its address,
            // unless the address was known when it loaded.
            for entry in &mut loads {
                if entry
                    .is_some_and(|load| load.base == register.number() && load.address.is_none())
                {
                    *entry = None;
                }
            }
            loads[register.get()] = load;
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
                    && r == register.number()
                {
                    *fact = None;
                }
            }
            facts[register.get()] = next;
        }
        if let Some((index, fact)) = fall_through(&instruction, &facts) {
            facts[index.get()] = Some(fact);
        }
        // Code after a trap or unconditional transfer needs independent facts.
        if matches!(
            flow,
            Flow::Trap(Trap::Illegal)
                | Flow::Return { .. }
                | Flow::Jump {
                    target: Target::Indirect { .. },
                    ..
                }
                | Flow::Jump {
                    target: Target::Direct { .. },
                    link: Link::Nothing,
                }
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
        compiler_tables,
        level_drops,
        trap_state_writes,
        float_sites,
        undecoded,
        outside_set,
        alternate_links,
        returns,
        writes_t0,
        realignment: realigned,
    })
}
