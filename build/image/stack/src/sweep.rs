//! Calls and out-of-function jumps of one function by a linear sweep over its
//! whole extent, independent of which code its control-flow graph reaches.
use crate::image::{Function, Walk, code_end, function_bytes};
use oer_analysis_riscv_decode::{
    Access, AccessKind, Comparison, Computation, Csr, Direction, Extensions, Flow, Input,
    Instruction, IntegerOp, Link, LoadWidth, Memory, Reg, Register, ShiftAddScale, StackAccess,
    TableJump, Target, Trap, Undecoded, decode, list_registers,
};
use oer_analysis_riscv_model::*;
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_portable_machine_riscv::{clic, machine::float};
use oer_portable_values_address_space::{Address, Displacement, Image, Offset};
use std::collections::{BTreeMap, BTreeSet};

/// The refusal of a Zcmt table jump at `pc` in a function's code: no
/// image sets up `jvt`, and the analysis does not read its table.
fn table_jump(pc: Address<Image>, jump: TableJump) -> Error {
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
    Address(Address<Image>),
    /// A register unchanged from the indexing `add` to the transfer, whose
    /// value the value analysis knows at the transfer.
    Register(u8),
}

/// One call or out-of-function jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transfer {
    pub site: Address<Image>,
    /// The target address; `None` for an indirect transfer the sweep and the
    /// value analysis cannot resolve.
    pub target: Option<Address<Image>>,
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
    pub site: Address<Image>,
    /// The register the load's address is based on, unchanged from the load
    /// to the transfer.
    pub base: Reg,
    /// The load's offset from its base register: a vtable slot for a call
    /// through a trait object.
    pub offset: Displacement,
    /// The address loaded from, when the base register holds a constant.
    pub address: Option<Address<Image>>,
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
    pc: Address<Image>,
    facts: &[Option<Fact>; 32],
    image: &ImageFacts<'_>,
) -> Option<Fact> {
    let get = |r: Reg| {
        if r == Reg::ZERO {
            Some(Fact::Constant(0))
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
            }) if image.is_jump_table(table) => Some(Fact::TableEntry {
                base: TableBase::Address(table),
                entries,
            }),
            Some(Fact::TableAddress {
                base: TableBase::Address(address),
                entries,
            }) => Some(Fact::TableEntry {
                // The base's word and the displacement, wrapping as RV32
                // does: the address loaded from.
                base: TableBase::Address(Address::new(
                    address
                        .get()
                        .wrapping_add(load.displacement.cast_unsigned()),
                )),
                entries,
            }),
            Some(Fact::TableAddress { base, entries }) if load.displacement == 0 => {
                Some(Fact::TableEntry { base, entries })
            }
            _ => None,
        };
    }
    let computation = instruction.value().single()?;
    if let Some(value) = computation.constant(pc) {
        return Some(Fact::Constant(value));
    }
    match (computation.op, computation.left, computation.right) {
        (IntegerOp::Add, Input::Register(src1), Input::Immediate(imm)) => match get(src1) {
            Some(Fact::Constant(value)) => Some(Fact::Constant(value.wrapping_add(imm))),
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
                Some(Fact::Constant(address)) => Some(TableBase::Address(Address::new(address))),
                Some(Fact::Scaled { .. }) => None,
                _ => Some(TableBase::Register(r.number())),
            };
            let (base, entries) = match (get(src1), get(src2)) {
                (Some(Fact::Scaled { entries }), _) => (base(src2)?, entries),
                (_, Some(Fact::Scaled { entries })) => (base(src1)?, entries),
                // A compiler jump table indexed however the code likes.
                (Some(Fact::Constant(table)), _) | (_, Some(Fact::Constant(table)))
                    if image.is_jump_table(Address::new(table)) =>
                {
                    (TableBase::Address(Address::new(table)), None)
                }
                _ => return None,
            };
            Some(Fact::TableAddress { base, entries })
        }
        // Zba `sh2add`: the index, rs1, scaled by a word, plus the base, rs2.
        // Only the shifted operand is an index; the compiler-table case of
        // `add`, with the table in either operand, is not admitted.
        (
            IntegerOp::ShiftAdd(ShiftAddScale::Two),
            Input::Register(left),
            Input::Register(right),
        ) => {
            let entries = match get(left) {
                Some(Fact::Bounded { entries }) => Some(entries),
                _ => None,
            };
            let base = match get(right) {
                Some(Fact::Constant(address)) => TableBase::Address(Address::new(address)),
                Some(Fact::Scaled { .. }) => return None,
                _ => TableBase::Register(right.number()),
            };
            Some(Fact::TableAddress { base, entries })
        }
        _ => None,
    }
}

/// The constants that a straight stretch of code gives its registers: from a label, a
/// call or the end of another path on, with the address of the first instruction that
/// each rests on. It knows nothing of what came before the stretch, and so holds whatever
/// the value analysis did of the rest of the function.
#[derive(Clone, Copy)]
struct Stretch([Option<(Address<Image>, u32)>; 32]);

impl Stretch {
    const EMPTY: Self = Self([None; 32]);

    /// Past `instruction` at `pc`.
    fn step(&mut self, instruction: &Instruction, pc: Address<Image>) {
        let made = instruction.value().single().and_then(|computation| {
            let whole = computation.constant(pc).or_else(|| {
                match (computation.op, computation.left, computation.right) {
                    // `li` adds to the register that is always zero.
                    (IntegerOp::Add, Input::Register(Reg::ZERO), Input::Immediate(value)) => {
                        Some(value)
                    }
                    _ => None,
                }
            });
            whole.map(|value| (pc, value)).or_else(|| {
                match (computation.op, computation.left, computation.right) {
                    (IntegerOp::Add, Input::Register(from), Input::Immediate(more)) => self
                        .0
                        .get(from.get())
                        .copied()
                        .flatten()
                        .map(|(first, value)| (first, value.wrapping_add(more))),
                    _ => None,
                }
            })
        });
        for register in instruction.writes().integers() {
            if let Some(slot) = self.0.get_mut(register.get()) {
                *slot = made;
            }
        }
        if !matches!(instruction.flow(), Flow::Next | Flow::Branch { .. }) {
            // A callee keeps its own registers alone, and what follows another
            // transfer is reached some other way.
            *self = Self::EMPTY;
        }
    }

    /// The argument registers `a0..a7`.
    fn arguments(&self) -> [Option<(Address<Image>, u32)>; 8] {
        core::array::from_fn(|argument| self.0.get(10 + argument).copied().flatten())
    }
}

/// The direct branch and jump targets inside the function: where paths merge,
/// so no register fact survives.
fn merges(
    bytes: &[u8],
    function: &Function,
    end: Address<Image>,
    set: Extensions,
) -> BTreeSet<Address<Image>> {
    let mut targets = BTreeSet::new();
    let mut walk = Walk::of(function);
    let start = function.address;
    while walk.index < bytes.len() {
        let pc = walk.pc;
        let (instruction, length) = match decode(&bytes[walk.index..], set) {
            Ok(decoded) => (decoded.instruction(), decoded.length()),
            // An encoding outside the decoder's set has its length in its
            // low bits; past one longer than 32 bits nothing is read, and
            // the sweep records a hole there.
            Err(undecoded) => {
                let Some(length) = undecoded.length() else {
                    break;
                };
                if !walk.step(length) {
                    break;
                }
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
        // The target is the machine's word, wrapping as RV32 does.
        if let Some(target) = displacement.map(|d| Address::new(pc.get().wrapping_add(d)))
            && target >= start
            && target < end
        {
            targets.insert(target);
        }
        if !walk.step(length) {
            break;
        }
    }
    targets
}

/// The fact an index takes on the fall-through path of a bounds check:
/// `bltu limit, index` falls through when `index <= limit`, `bgeu index,
/// limit` when `index < limit`.
fn fall_through(instruction: &Instruction, facts: &[Option<Fact>; 32]) -> Option<(Reg, Fact)> {
    let constant = |r: Reg| match (r, facts[r.get()]) {
        (Reg::ZERO, _) => Some(0),
        (_, Some(Fact::Constant(value))) => Some(value),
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
fn upper(instruction: &Instruction, pc: Address<Image>) -> Option<(Reg, u32)> {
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
    pub jumps: Vec<(Address<Image>, Vec<Address<Image>>)>,
    /// Indirect calls and jumps whose targets a table of known entries gives.
    pub tables: Vec<Address<Image>>,
    /// Instructions that can lower the interrupt level, by site.
    pub level_drops: Vec<(Address<Image>, LevelDrop)>,
    /// Writes of the state a trap return restores the level from, or of
    /// the level's threshold: `mcause` (its `mpil` under the CLIC) and
    /// `mintthresh`, by site and CSR.
    pub trap_state_writes: Vec<(Address<Image>, u16)>,
    /// Floating-point instructions and accesses of the floating-point CSRs
    /// (`fflags`, `frm`, `fcsr`): each traps while `mstatus.FS` is off.
    pub float_sites: Vec<Address<Image>>,
    /// `ecall` and `ebreak`, by site: the two exceptions that enter a handler again which an
    /// exception entered.
    pub calls_to_trap: Vec<Address<Image>>,
    /// Encodings the decoder refuses that are not known to carry no
    /// transfer, by site: each may hide a callee.
    pub undecoded: Vec<Address<Image>>,
    /// Encodings the decoder knows whose extensions (`needs`) the image
    /// does not declare, by site: each may hide a callee, and none belongs
    /// in the image.
    pub outside_set: Vec<(Address<Image>, Extensions)>,
    /// Calls that link `t0` (x5), the alternate link register of millicode
    /// such as `__riscv_save_N`, by site in ascending order.
    pub alternate_links: Vec<Address<Image>>,
    /// Its returns (`ret`, `jr t0`, `cm.popret`), by site with the register
    /// each returns through.
    pub returns: Vec<(Address<Image>, u8)>,
    /// The constants that the straight stretch of code before a direct transfer
    /// gives the argument registers `a0..a7`, by site ([`Stretch`]).
    pub stretch_arguments: BTreeMap<Address<Image>, [Option<u32>; 8]>,
    /// Whether any of its instructions writes `t0`.
    pub writes_t0: bool,
    /// The bytes an `andi sp, sp, -N` (`N` a power of two above 16) may
    /// lower `sp` beyond a 16-byte aligned value, `N - 16`, for the largest
    /// such `N`; zero without one.
    pub realignment: Offset,
}

/// `sp`'s alignment at a function's entry, which a realignment's slack is
/// counted from. SOURCE: RISC-V ELF psABI, RISC-V Calling Conventions,
/// Integer Calling Convention: "the stack pointer shall be aligned to a
/// 128-bit boundary upon procedure entry" (the ILP32F ABI of our targets).
const ENTRY_ALIGNMENT: Offset = Offset::new(16);

/// The slack of `andi sp, sp, imm` beyond [`ENTRY_ALIGNMENT`], when the
/// mask is `-N` for a power of two `N` above it.
fn realignment(instruction: &Instruction) -> Option<Offset> {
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
    let alignment = Offset::new(imm.unsigned_abs());
    if imm < 0 && alignment.get().is_power_of_two() {
        alignment
            .checked_sub(ENTRY_ALIGNMENT)
            .filter(|slack| *slack != Offset::new(0))
    } else {
        None
    }
}

/// Rule 3: a jump through `t0`, the alternate link register,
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
    let start = function.address;
    let end = code_end(function).ok_or_else(|| {
        Error::new(
            ErrorCode::Integrity,
            format!("{} ends past RV32", function.label()),
        )
    })?;
    let outside = |target: Address<Image>| target < start || target >= end;
    let mut transfers = Vec::new();
    let mut jumps = Vec::new();
    let mut tables = Vec::new();
    let mut walk = Walk::of(function);
    let mut previous: Option<(Reg, u32)> = None;
    let mut writes = [None::<Write>; 32];
    let merges = merges(bytes, function, end, set);
    let mut facts = [None::<Fact>; 32];
    let mut loads = [None::<Load>; 32];
    let mut stretch = Stretch::EMPTY;
    let mut stretched = Vec::new();
    let mut level_drops = Vec::new();
    let mut trap_state_writes = Vec::new();
    let mut float_sites = Vec::new();
    let mut calls_to_trap = Vec::new();
    let mut undecoded = Vec::new();
    let mut outside_set = Vec::new();
    let mut alternate_links = Vec::new();
    let mut returns = Vec::new();
    let mut writes_t0 = false;
    let mut realigned = Offset::new(0);
    while walk.index < bytes.len() {
        let pc = walk.pc;
        if merges.contains(&pc) {
            facts = [None; 32];
            loads = [None; 32];
            stretch = Stretch::EMPTY;
        }
        let (instruction, length) = match decode(&bytes[walk.index..], set) {
            Ok(decoded) => (decoded.instruction(), decoded.length()),
            Err(Undecoded::TableJump(jump)) => return Err(table_jump(pc, jump)),
            // An encoding the decoder knows of extensions the image does
            // not declare: assembly, or code built with other flags. Its own
            // finding, beside the undecoded; the sweep cannot see it either.
            Err(Undecoded::NotSelected { length, needs }) => {
                outside_set.push((pc, needs));
                if !walk.step(length) {
                    break;
                }
                previous = None;
                facts = [None; 32];
                loads = [None; 32];
                stretch = Stretch::EMPTY;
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
                if !walk.step(length) {
                    break;
                }
                previous = None;
                facts = [None; 32];
                loads = [None; 32];
                stretch = Stretch::EMPTY;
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
                oer_portable_machine_riscv::machine::MCAUSE | clic::MINTTHRESH
            )
        {
            trap_state_writes.push((pc, access.csr));
        }
        // A trap return restores `mil` from `mcause.mpil`.
        if let Flow::TrapReturn(_) = instruction.flow() {
            level_drops.push((pc, LevelDrop::Return));
        }
        if let Flow::Trap(Trap::EnvironmentCall | Trap::Breakpoint) = instruction.flow() {
            calls_to_trap.push(pc);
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
        let resolved = |target: Address<Image>, kind| Transfer {
            site: pc,
            target: Some(target),
            kind,
            source: None,
            table: None,
            load: None,
        };
        match flow {
            Flow::Branch { offset, .. } => {
                let target = Address::new(pc.get().wrapping_add(offset.as_u32()));
                if outside(target) {
                    transfers.push(resolved(target, TransferKind::Tail));
                }
            }
            Flow::Jump {
                target: Target::Direct { offset },
                link,
            } => {
                let target = Address::new(pc.get().wrapping_add(offset.as_u32()));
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
                    let target = Address::new(value & !1);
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
                    }) if displacement.as_i32() == 0 => {
                        match crate::image::jump_table(image, table, control)? {
                            Some(entries) => Some(entries),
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
                        let target = Address::new(value.wrapping_add(displacement.as_u32()) & !1);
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
                                entries.push(Address::new(entry));
                            }
                            jumps.push((pc, entries));
                        }
                        let mut targets = Vec::new();
                        // A Rust function pointer is never null: a zero
                        // entry is an empty `Option<fn>` slot.
                        for &word in dispatched.iter().flatten() {
                            let target = Address::new(word & !1);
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
        if transfers
            .last()
            .is_some_and(|transfer| transfer.site == pc && transfer.target.is_some())
        {
            stretched.push((pc, stretch.arguments()));
        }
        stretch.step(&instruction, pc);
        previous = upper(&instruction, pc);
        let next = fact(&instruction, pc, &facts, image);
        let load = word_load(&instruction).map(|access| Load {
            site: pc,
            base: access.base,
            offset: Displacement::new(access.displacement),
            address: match facts[access.base.get()] {
                Some(Fact::Constant(value)) => {
                    Address::new(value).checked_offset_by(Displacement::new(access.displacement))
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
                if entry.is_some_and(|load| load.base == register && load.address.is_none()) {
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
        if !walk.step(length) {
            break;
        }
    }
    // An entry of a jump table is a label too, which the pass above did not know: a
    // constant made before it does not hold behind it.
    let labels: BTreeSet<Address<Image>> = jumps
        .iter()
        .flat_map(|(_, entries)| entries.iter().copied())
        .collect();
    let stretch_arguments = stretched
        .into_iter()
        .map(|(site, arguments)| {
            let arguments = arguments.map(|made| {
                made.filter(|&(first, _)| labels.range(first..=site).all(|&label| label == first))
                    .map(|(_, value)| value)
            });
            (site, arguments)
        })
        .collect();
    Ok(Swept {
        stretch_arguments,
        transfers,
        jumps,
        tables,
        level_drops,
        trap_state_writes,
        float_sites,
        calls_to_trap,
        undecoded,
        outside_set,
        alternate_links,
        returns,
        writes_t0,
        realignment: realigned,
    })
}
