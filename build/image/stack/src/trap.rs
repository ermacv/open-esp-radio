//! The entries of the traps: each must move `sp` to the hart's interrupt
//! stack before its first memory access, and its frame below that stack's
//! position counts toward every bound of the trap. An interrupt's entry
//! must also return the hart to what it interrupted ([`interrupt_entry`]).
//!
//! A trap arrives with the interrupted context's `sp` and with `mscratch`
//! holding the other stack: the interrupt stack's top in thread mode, the
//! interrupted task's `sp` inside a trap. A hart's interrupt stack lies below
//! its task stack (the link asserts it, whatever region the chip's
//! `[memory] stacks` names), so the interrupt stack's position is the
//! lower of the two. The check executes the entry symbolically from its
//! first instruction to the call of its handler over every path: each memory
//! access must address the frame below that position, which the entry may
//! learn only from an unsigned comparison of the two values. Before an entry
//! admits nesting (sets `mstatus.MIE`) its frame must hold `mepc`, `mcause`
//! and `mstatus` as the trap left them; it changes `tcontrol` only once its
//! frame holds it, and it calls its handler with the FPU off. The reported
//! frame is the deepest `sp` of every path, exit included.
//!
//! An interrupt's exit is executed the same way from the handler's return
//! to `mret`, on every path: the handler leaves the frame and the
//! callee-saved registers as it found them and anything else unknown. At
//! `mret` every register and `mscratch` must hold its value at the trap,
//! `mepc`, `mcause` (whose `mpil` is the level `mret` returns to), the CLIC
//! threshold, `tcontrol` (whose MPTE is the trigger enable `mret` returns
//! to) and `mstatus` must hold theirs, restored from the frame, and
//! interrupts must be masked: `mepc`, `mcause`, `tcontrol` and the
//! threshold are restored only after `mstatus.MIE` is cleared, and nothing
//! sets it again. The exit keeps `sp` within the frame its entry reported.
//!
//! No trap saves the floating-point state, so neither part executes a
//! floating-point instruction, and neither writes a CSR other than
//! `mscratch`, `mstatus`, `mepc`, `mcause`, `tcontrol` and the threshold.
//!
//! The one memory access outside the frame is an interrupt entry's aligned
//! word store into [`ENTRY_RECORD`], when the image defines it, once `sp`
//! is on the interrupt stack: a trace build's record of the interrupted
//! `ra`. The entry never reads it, and the exception entry may not store
//! into it.
use crate::image::Function;
use oer_analysis_riscv_decode::{
    Access, AccessKind, Comparison, Csr, Extension, Flow, Input, Instruction, IntegerOp, Memory,
    Reg, Register, Target, Trap as DecodedTrap, TrapReturn, Width, decode,
};
use oer_analysis_riscv_model::{CallAbi, Error, ErrorCode, Result, Work};
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_analysis_riscv_program::rv32::{self, Role};
use oer_portable_machine_riscv::clic::MINTTHRESH;
use oer_portable_machine_riscv::machine::{MCAUSE, MEPC, MSCRATCH, MSTATUS, status};
use oer_portable_machine_riscv::trigger::TCONTROL;
use oer_portable_values_address_space::{Address, Image, Offset};
use std::collections::BTreeMap;

/// The image symbol whose words an interrupt entry may store into outside
/// its frame: the staged runtime's per-hart record of the interrupted `ra`
/// in a trace build.
pub const ENTRY_RECORD: &str = "_runtime_interrupted_ra";

/// Instructions one path of an entry may execute before its handler.
const MAX_STEPS: usize = 512;
/// Paths one entry may take before its handler.
const MAX_PATHS: usize = 64;

/// What a trap entry does before its handler runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrapEntry {
    pub entry: Address<Image>,
    /// Bytes the entry and exit keep below the interrupt stack's position:
    /// the deepest `sp` of every path, which the handler's frames start
    /// from.
    pub frame: Offset,
    /// The function the entry calls.
    pub handler: Address<Image>,
}

/// The entries of the vector table `symbol`: each word a relocation names,
/// by slot; an empty slot holds zero and no relocation.
pub fn vector_table(
    image: &ImageFacts<'_>,
    symbol: &str,
    control: &mut Work,
) -> Result<Vec<Option<Address<Image>>>> {
    let file = image.file();
    let table = file
        .symbols()
        .find(|s| s.name == symbol)
        .ok_or_else(|| invalid(format!("no vector table `{symbol}`")))?;
    let (start, size) = (table.address, table.size);
    if size == 0 || size % 4 != 0 {
        return Err(invalid(format!("vector table `{symbol}` has no word size")));
    }
    let section = table
        .section
        .and_then(|index| file.section(index).ok())
        .ok_or_else(|| invalid(format!("vector table `{symbol}` in no section")))?;
    let word = |address: u64| {
        section
            .word(address)
            .ok_or_else(|| invalid(format!("vector table `{symbol}` exceeds its section")))
    };
    control.checkpoint(size / 4)?;
    let mut slots = vec![None; (size / 4) as usize];
    let relocations = file
        .relocations(section.index)
        .map_err(|error| invalid(error.to_string()))?;
    for relocation in relocations {
        control.checkpoint(1)?;
        let offset = relocation.at;
        if offset < start || offset >= start + size {
            continue;
        }
        if rv32::kind(relocation.r_type).role != Role::Word {
            return Err(invalid(format!(
                "vector table `{symbol}` slot at {offset:#010x} is no address word"
            )));
        }
        let target = file
            .target_address(&relocation)
            .map_err(|error| invalid(error.to_string()))?;
        let target = Address::of_field("relocation target", target)
            .map_err(|wider| invalid(wider.to_string()))?;
        if word(offset)? != target.get() || offset % 4 != 0 {
            return Err(invalid(format!(
                "vector table `{symbol}` slot at {offset:#010x} differs from its relocation"
            )));
        }
        slots[((offset - start) / 4) as usize] = Some(target);
    }
    for (slot, entry) in slots.iter().enumerate() {
        let address = start + 4 * slot as u64;
        if entry.is_none() && word(address)? != 0 {
            return Err(invalid(format!(
                "vector table `{symbol}` slot {slot} holds an address without a relocation"
            )));
        }
    }
    Ok(slots)
}

/// Check the trap entry at `entry` of `image` and measure its frame.
pub fn trap_entry(
    image: &ImageFacts<'_>,
    entry: Address<Image>,
    control: &mut Work,
) -> Result<TrapEntry> {
    check(image, entry, false, control)
}

/// Check the interrupt entry at `entry` of `image` as [`trap_entry`] does,
/// and its exit from the handler's return to `mret` on every path.
pub fn interrupt_entry(
    image: &ImageFacts<'_>,
    entry: Address<Image>,
    control: &mut Work,
) -> Result<TrapEntry> {
    check(image, entry, true, control)
}

fn check(
    image: &ImageFacts<'_>,
    entry: Address<Image>,
    returns: bool,
    control: &mut Work,
) -> Result<TrapEntry> {
    let (file, functions) = (image.file(), image.functions());
    let set = crate::set::of_image(image)?;
    let name = |address: Address<Image>| {
        functions
            .iter()
            .find(|f| f.address == address)
            .map(Function::label)
            .unwrap_or_else(|| format!("{address:#010x}"))
    };
    let fail = |pc: Address<Image>, message: &str| {
        invalid(format!(
            "trap entry {} at {pc:#010x}: {message}",
            name(entry)
        ))
    };
    // Only an interrupt entry records; the record has a size.
    let record = returns
        .then(|| file.symbols().find(|symbol| symbol.name == ENTRY_RECORD))
        .flatten()
        .and_then(|symbol| {
            let start = Address::of_field("symbol address", symbol.address).ok()?;
            let end = start.checked_add(Offset::of_field("symbol size", symbol.size).ok()?)?;
            (end > start).then_some(start..end)
        });
    // The trial of tasks/650: an interrupt's entry stands on its stack already.
    let mut first = State::entry(entry, record);
    if returns {
        first.registers[Reg::SP.get()] = Value::At(Base::Stack, 0);
        first.trap_sp = Value::At(Base::Stack, 0);
    }
    let mut pending = vec![first];
    let mut paths = 0;
    let mut found: Option<TrapEntry> = None;
    while let Some(mut state) = pending.pop() {
        paths += 1;
        if paths > MAX_PATHS {
            return Err(fail(entry, "takes more paths than the check follows"));
        }
        let mut steps = 0;
        loop {
            steps += 1;
            control.checkpoint(1)?;
            if steps > MAX_STEPS {
                return Err(fail(state.pc, "runs longer than the check follows"));
            }
            let pc = state.pc;
            let bytes = code(file, pc).ok_or_else(|| fail(pc, "leaves the code"))?;
            let decoded = decode(bytes, set).map_err(|_| fail(pc, "undecodable"))?;
            let instruction = decoded.instruction();
            if instruction.flow() == Flow::TrapReturn(TrapReturn::Machine) {
                match state.phase {
                    Phase::Entry => return Err(fail(pc, "returns before calling its handler")),
                    Phase::Exit => {
                        state.returned().map_err(|message| fail(pc, message))?;
                        break;
                    }
                }
            }
            let next = pc
                .checked_add(Offset::from(decoded.length()))
                .ok_or_else(|| fail(pc, "leaves the code"))?;
            let step = state.step(&instruction, pc);
            state.deepen().map_err(|message| fail(pc, message))?;
            match step {
                Step::Next => state.pc = next,
                Step::Jump(to) => state.pc = to,
                Step::Branch(mut taken) => {
                    taken.deepen().map_err(|message| fail(pc, message))?;
                    pending.push(*taken);
                    state.pc = next;
                }
                Step::Call(handler) if state.phase == Phase::Entry => {
                    state.frame().ok_or_else(|| {
                        fail(
                            pc,
                            "calls its handler before it moves sp to the interrupt stack",
                        )
                    })?;
                    let frame = Offset::of_field("trap entry's frame", state.deepest)
                        .map_err(|wider| fail(pc, &wider.to_string()))?;
                    if !state.mstatus.fpu_off {
                        return Err(fail(pc, "calls its handler with the FPU on"));
                    }
                    let this = TrapEntry {
                        entry,
                        frame,
                        handler,
                    };
                    found = match found {
                        None => Some(this),
                        Some(other) if other.handler != handler => {
                            return Err(fail(entry, "calls different handlers on different paths"));
                        }
                        Some(other) => Some(TrapEntry {
                            frame: other.frame.max(frame),
                            ..other
                        }),
                    };
                    if !returns {
                        break;
                    }
                    state.after_handler(next);
                }
                Step::Call(_) => return Err(fail(pc, "calls a function on its way out")),
                Step::Fail(message) => return Err(fail(pc, message)),
            }
        }
    }
    found.ok_or_else(|| fail(entry, "never calls a handler"))
}

/// The code bytes at `address`, to the end of their section.
fn code<'a>(file: &oer_analysis_elf::Executable<'a>, address: Address<Image>) -> Option<&'a [u8]> {
    let address = u64::from(address.get());
    file.sections().find_map(|section| {
        if !section.executable || !section.contains(address) {
            return None;
        }
        section.data.get((address - section.address) as usize..)
    })
}

/// A value at the entry, as the check knows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Value {
    Unknown,
    Constant(u32),
    /// An entry value plus an offset.
    At(Base, i64),
    /// The exclusive or of two entry values: half of a register swap.
    Xor(Base, Base),
    /// Register `n`'s value at the trap (other than `sp`).
    Register(Reg),
    /// A CSR's value at the trap.
    Csr(u16),
}

/// The values the entry starts from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Base {
    /// The interrupted `sp`.
    Sp,
    /// `mscratch` at the trap.
    Scratch,
    /// The lower of the two: the interrupt stack's position.
    Stack,
}

impl Value {
    fn add(self, offset: i64) -> Value {
        match self {
            Value::Constant(value) => Value::Constant(value.wrapping_add(offset as u32)),
            Value::At(base, at) => Value::At(base, at + offset),
            _ => Value::Unknown,
        }
    }

    fn xor(self, other: Value) -> Value {
        match (self, other) {
            (Value::Constant(a), Value::Constant(b)) => Value::Constant(a ^ b),
            (Value::At(a, 0), Value::At(b, 0)) if a != b => Value::Xor(a, b),
            (Value::Xor(a, b), Value::At(c, 0)) | (Value::At(c, 0), Value::Xor(a, b)) => {
                if c == a {
                    Value::At(b, 0)
                } else if c == b {
                    Value::At(a, 0)
                } else {
                    Value::Unknown
                }
            }
            _ => Value::Unknown,
        }
    }

    fn rename(self, lower: Base) -> Value {
        match self {
            Value::At(base, offset) if base == lower => Value::At(Base::Stack, offset),
            Value::Xor(x, y) if x == lower => Value::Xor(Base::Stack, y),
            Value::Xor(x, y) if y == lower => Value::Xor(x, Base::Stack),
            other => other,
        }
    }
}

/// Which part of the trap the check executes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// From the trap to the handler's call.
    Entry,
    /// From the handler's return to `mret`.
    Exit,
}

/// `mstatus`, as the check knows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Status {
    /// The value it was written from: the trap's, or another one.
    base: Value,
    /// `MIE`; `None` when unknown.
    enabled: Option<bool>,
    /// `FS` cleared since the trap.
    fpu_off: bool,
    /// Bits other than `MIE` changed since `base`.
    changed: bool,
}

impl Status {
    /// As the trap left it: `MIE` clear, the rest the interrupted code's.
    const TRAP: Self = Self {
        base: Value::Csr(MSTATUS),
        enabled: Some(false),
        fpu_off: false,
        changed: false,
    };
    const UNKNOWN: Self = Self {
        base: Value::Unknown,
        enabled: None,
        fpu_off: false,
        changed: true,
    };

    /// The value a read returns.
    fn read(self) -> Value {
        if self == Self::TRAP {
            Value::Csr(MSTATUS)
        } else {
            Value::Unknown
        }
    }

    fn write(value: Value) -> Self {
        if value == Value::Csr(MSTATUS) {
            Self::TRAP
        } else {
            Self::UNKNOWN
        }
    }

    /// Set (`set`) or clear the bits of `mask`.
    fn change(self, mask: Value, set: bool) -> Self {
        let Value::Constant(mask) = mask else {
            return Self::UNKNOWN;
        };
        let (mie, fs) = (status::MIE as u32, status::FS_MASK as u32);
        let mut next = self;
        if mask & mie != 0 {
            next.enabled = Some(set);
        }
        if mask & fs != 0 {
            next.fpu_off = !set && mask & fs == fs;
            next.changed |= set || mask & fs != fs;
        }
        if mask & !(mie | fs) != 0 {
            next.changed = true;
        }
        next
    }
}

#[derive(Clone)]
struct State {
    pc: Address<Image>,
    phase: Phase,
    registers: [Value; 32],
    scratch: Value,
    mstatus: Status,
    /// `mepc`, `mcause` and the CLIC threshold.
    mepc: Value,
    mcause: Value,
    threshold: Value,
    tcontrol: Value,
    /// The deepest `sp` below the interrupt stack's position so far.
    deepest: u64,
    /// In the exit, the frame its entry reported: the exit's `sp` limit.
    limit: Option<u64>,
    /// The frame's words by their offset from the interrupt stack's
    /// position.
    memory: BTreeMap<i64, Value>,
    /// The interrupted `sp` and `mscratch`, which `mret` must find again.
    trap_sp: Value,
    trap_scratch: Value,
    /// The [`ENTRY_RECORD`] words an interrupt entry may store into.
    record: Option<std::ops::Range<Address<Image>>>,
}

enum Step {
    Next,
    Jump(Address<Image>),
    /// A branch: the taken path's state; the step leaves the fall-through
    /// path's state in place.
    Branch(Box<State>),
    Call(Address<Image>),
    Fail(&'static str),
}

impl State {
    fn entry(pc: Address<Image>, record: Option<std::ops::Range<Address<Image>>>) -> Self {
        let mut registers = Reg::every().map(Value::Register);
        registers[Reg::ZERO.get()] = Value::Constant(0);
        registers[Reg::SP.get()] = Value::At(Base::Sp, 0);
        Self {
            pc,
            phase: Phase::Entry,
            registers,
            scratch: Value::At(Base::Scratch, 0),
            mstatus: Status::TRAP,
            mepc: Value::Csr(MEPC),
            mcause: Value::Csr(MCAUSE),
            threshold: Value::Csr(MINTTHRESH),
            tcontrol: Value::Csr(TCONTROL),
            deepest: 0,
            limit: None,
            memory: BTreeMap::new(),
            trap_sp: Value::At(Base::Sp, 0),
            trap_scratch: Value::At(Base::Scratch, 0),
            record,
        }
    }

    /// The state at the handler's return to `next`: the frame, `mscratch`
    /// and the preserved registers as the call found them; the rest unknown.
    fn after_handler(&mut self, next: Address<Image>) {
        self.pc = next;
        self.phase = Phase::Exit;
        let preserved = CallAbi::RiscvInteger.preserved();
        for (register, value) in Reg::every().into_iter().zip(self.registers.iter_mut()) {
            if register != Reg::ZERO && !preserved.contains(&register) {
                *value = Value::Unknown;
            }
        }
        self.mstatus = Status::UNKNOWN;
        self.mepc = Value::Unknown;
        self.mcause = Value::Unknown;
        self.threshold = Value::Unknown;
        self.tcontrol = Value::Unknown;
        self.limit = Some(self.deepest);
    }

    /// Record how deep `sp` lies below the interrupt stack's position; the
    /// exit must stay within the frame its entry reported, which the
    /// handler's own frames lie below.
    fn deepen(&mut self) -> std::result::Result<(), &'static str> {
        let Some(depth) = self.frame() else {
            return Ok(());
        };
        if self.limit.is_some_and(|limit| depth > limit) {
            return Err("moves sp below its frame on its way out");
        }
        self.deepest = self.deepest.max(depth);
        Ok(())
    }

    /// Whether `mret` here returns to what the trap interrupted.
    fn returned(&self) -> std::result::Result<(), &'static str> {
        if self.mstatus.enabled != Some(false) {
            return Err("returns with interrupts enabled");
        }
        if self.mstatus != Status::TRAP {
            return Err("returns without the trap's mstatus");
        }
        if self.mepc != Value::Csr(MEPC) {
            return Err("returns without the trap's mepc");
        }
        if self.mcause != Value::Csr(MCAUSE) {
            return Err("returns without the trap's mcause");
        }
        if self.threshold != Value::Csr(MINTTHRESH) {
            return Err("returns without the trap's interrupt threshold");
        }
        if self.tcontrol != Value::Csr(TCONTROL) {
            return Err("returns without the trap's tcontrol");
        }
        if self.get(Reg::SP) != self.trap_sp {
            return Err("returns on another stack than the interrupted one");
        }
        if self.scratch != self.trap_scratch {
            return Err("returns without the trap's mscratch");
        }
        let lost = self
            .registers
            .iter()
            .zip(Reg::every())
            .skip(1)
            .any(|(value, register)| register != Reg::SP && *value != Value::Register(register));
        if lost {
            return Err("returns without restoring a register");
        }
        Ok(())
    }

    fn get(&self, register: Reg) -> Value {
        self.registers[register.get()]
    }

    fn set(&mut self, register: Reg, value: Value) {
        if register != Reg::ZERO {
            self.registers[register.get()] = value;
        }
    }

    /// Bytes `sp` lies below the interrupt stack's position, once `sp` is
    /// there.
    fn frame(&self) -> Option<u64> {
        match self.get(Reg::SP) {
            Value::At(Base::Stack, offset) if offset <= 0 => Some(offset.unsigned_abs()),
            _ => None,
        }
    }

    /// The offset from the interrupt stack's position of `width` bytes at
    /// `base + offset`, when they lie in the frame: at or above `sp`, below
    /// the interrupt stack's position.
    fn in_frame(&self, base: Reg, offset: i64, width: i64) -> Option<i64> {
        let (Value::At(Base::Stack, address), Some(frame)) =
            (self.get(base).add(offset), self.frame())
        else {
            return None;
        };
        (address >= -(frame as i64) && address + width <= 0).then_some(address)
    }

    /// Load `width` bytes at `base + offset` into `dest`: a word the frame
    /// holds keeps its value.
    fn load(&mut self, base: Reg, offset: i64, width: i64, dest: Reg) -> Step {
        let Some(address) = self.in_frame(base, offset, width) else {
            return Step::Fail("accesses memory outside its frame on the interrupt stack");
        };
        let value = match width {
            4 => self.memory.get(&address).copied().unwrap_or(Value::Unknown),
            _ => Value::Unknown,
        };
        self.set(dest, value);
        Step::Next
    }

    /// Whether `width` bytes at `base + offset` are an aligned word of the
    /// [`ENTRY_RECORD`], once `sp` is on the interrupt stack.
    fn in_record(&self, base: Reg, offset: i64, width: i64) -> bool {
        let (Some(record), Value::Constant(word)) = (&self.record, self.get(base).add(offset))
        else {
            return false;
        };
        // The register's word is the access's address.
        let address = Address::new(word);
        self.frame().is_some()
            && width == 4
            && word % 4 == 0
            && record.contains(&address)
            && address
                .checked_add(Offset::WORD)
                .is_some_and(|end| end <= record.end)
    }

    /// Store `width` bytes of `value` at `base + offset`.
    fn store(&mut self, base: Reg, offset: i64, width: i64, value: Value) -> Step {
        let Some(address) = self.in_frame(base, offset, width) else {
            if self.in_record(base, offset, width) {
                return Step::Next;
            }
            return Step::Fail("accesses memory outside its frame on the interrupt stack");
        };
        self.memory
            .retain(|&word, _| word + 4 <= address || word >= address + width);
        if width == 4 {
            self.memory.insert(address, value);
        }
        Step::Next
    }

    /// Whether the frame holds `value`.
    fn saved(&self, value: Value) -> bool {
        self.memory.values().any(|&saved| saved == value)
    }

    /// The paths an unsigned comparison of the interrupted `sp` and
    /// `mscratch` splits: on each, the lower one is the interrupt stack.
    fn compare(&self, lower_if_taken: Value, higher_if_taken: Value) -> Option<(State, State)> {
        let (Value::At(a, 0), Value::At(b, 0)) = (lower_if_taken, higher_if_taken) else {
            return None;
        };
        if !matches!(
            (a, b),
            (Base::Sp, Base::Scratch) | (Base::Scratch, Base::Sp)
        ) {
            return None;
        }
        let rename = |state: &State, lower: Base| {
            let mut state = state.clone();
            for register in state.registers.iter_mut() {
                *register = register.rename(lower);
            }
            for value in state.memory.values_mut() {
                *value = value.rename(lower);
            }
            state.scratch = state.scratch.rename(lower);
            state.trap_sp = state.trap_sp.rename(lower);
            state.trap_scratch = state.trap_scratch.rename(lower);
            state
        };
        // Taken: `a < b`, so `a` is the interrupt stack; otherwise `b <= a`.
        Some((rename(self, a), rename(self, b)))
    }

    /// A CSR access: `dest` takes the old value, `csr` the new one.
    fn csr(
        &mut self,
        op: oer_analysis_riscv_decode::CsrOp,
        dest: Reg,
        operand: Value,
        writes: bool,
        csr: u16,
    ) -> Step {
        use oer_analysis_riscv_decode::CsrOp;
        // The entry runs at the interrupt's level until its handler, and
        // the exit until `mret`: nothing on the way may lower it.
        let masked = self.mstatus.enabled == Some(false);
        let old = match csr {
            MSCRATCH => self.scratch,
            MSTATUS => self.mstatus.read(),
            MEPC => self.mepc,
            MCAUSE => self.mcause,
            MINTTHRESH => self.threshold,
            TCONTROL => self.tcontrol,
            _ => Value::Unknown,
        };
        if writes {
            let next = match op {
                CsrOp::Write => operand,
                CsrOp::Set | CsrOp::Clear => Value::Unknown,
            };
            match csr {
                MSCRATCH => self.scratch = next,
                MSTATUS => {
                    let before = self.mstatus;
                    self.mstatus = match op {
                        CsrOp::Write => Status::write(operand),
                        CsrOp::Set => before.change(operand, true),
                        CsrOp::Clear => before.change(operand, false),
                    };
                    let unmasks =
                        before.enabled == Some(false) && self.mstatus.enabled != Some(false);
                    if self.phase == Phase::Entry
                        && unmasks
                        && !(self.saved(Value::Csr(MEPC))
                            && self.saved(Value::Csr(MCAUSE))
                            && self.saved(Value::Csr(MSTATUS)))
                    {
                        return Step::Fail(
                            "admits nesting before its frame holds mepc, mcause and mstatus",
                        );
                    }
                    // Once the exit masks, an interrupt let in would
                    // overwrite the trap CSRs it restores.
                    if self.phase == Phase::Exit && unmasks {
                        return Step::Fail("enables interrupts again on its way out");
                    }
                }
                MEPC | MCAUSE => {
                    if self.phase == Phase::Entry {
                        return Step::Fail("an entry that writes mepc or mcause");
                    }
                    if !masked {
                        return Step::Fail("restores mepc or mcause with interrupts enabled");
                    }
                    if csr == MEPC {
                        self.mepc = next;
                    } else {
                        self.mcause = next;
                    }
                }
                MINTTHRESH => {
                    // Raising the threshold masks; restoring it waits for
                    // MIE to be clear.
                    let raise = next == Value::Constant(0xff);
                    if !raise && self.phase == Phase::Exit && !masked {
                        return Step::Fail(
                            "restores the interrupt threshold with interrupts enabled",
                        );
                    }
                    if !raise && self.phase == Phase::Entry {
                        return Step::Fail("an entry that lowers the interrupt threshold");
                    }
                    self.threshold = next;
                }
                TCONTROL => {
                    if self.phase == Phase::Entry && !self.saved(Value::Csr(TCONTROL)) {
                        return Step::Fail("changes tcontrol before its frame holds it");
                    }
                    if self.phase == Phase::Exit && !masked {
                        return Step::Fail("restores tcontrol with interrupts enabled");
                    }
                    self.tcontrol = next;
                }
                _ => return Step::Fail("writes a CSR the trap check does not model"),
            }
        }
        self.set(dest, old);
        Step::Next
    }

    /// One instruction, as the decoder describes it: its flow, its
    /// extension, its CSR access, its fence, its access and its
    /// computations, asked in that order.
    fn step(&mut self, instruction: &Instruction, pc: Address<Image>) -> Step {
        let flow = instruction.flow();
        match flow {
            // `mret` ends the walk before a step; another trap return ends
            // no trap of machine mode.
            Flow::TrapReturn(_) => return Step::Fail("returns by a trap return of another mode"),
            Flow::Trap(DecodedTrap::Illegal) => {
                return Step::Fail("traps before calling its handler");
            }
            Flow::Trap(DecodedTrap::EnvironmentCall | DecodedTrap::Breakpoint) => {
                return Step::Fail("a nested trap in a trap entry");
            }
            Flow::Next | Flow::Branch { .. } | Flow::Jump { .. } | Flow::Return { .. } => {}
        }
        match instruction.extension() {
            Some(Extension::A) => return Step::Fail("an atomic access in a trap entry"),
            // Every floating-point instruction reads or changes a register
            // or `fcsr` of the interrupted code, which no trap saves.
            Some(Extension::F) => {
                return Step::Fail("a floating-point instruction, whose state no trap saves");
            }
            Some(Extension::Zcmp) => return Step::Fail("a Zcmp instruction in a trap entry"),
            _ => {}
        }
        if let Some(
            access @ Csr {
                op,
                dest,
                source,
                csr,
            },
        ) = instruction.csr()
        {
            use oer_analysis_riscv_decode::Operand;
            let operand = match source {
                Operand::Register(register) => self.get(register),
                Operand::Immediate(value) => Value::Constant(value),
            };
            let writes = access.writes_csr();
            if crate::LevelDrop::of_csr(access).is_some() {
                return Step::Fail("an entry that lowers the interrupt level");
            }
            return self.csr(op, dest, operand, writes, csr);
        }
        if instruction.fence().is_some() {
            return Step::Next;
        }
        let bytes = |width| match width {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
        };
        match instruction.memory() {
            Memory::None => {}
            Memory::Access(Access {
                base,
                displacement,
                kind,
            }) => {
                return match kind {
                    AccessKind::Load {
                        into: Register::Integer(dest),
                        width,
                    } => self.load(base, displacement.into(), bytes(width.width()), dest),
                    AccessKind::Store {
                        from: Register::Integer(src),
                        width,
                    } => self.store(base, displacement.into(), bytes(width), self.get(src)),
                    // The A and F extensions failed above.
                    AccessKind::Load { .. } | AccessKind::Store { .. } => {
                        Step::Fail("a floating-point instruction, whose state no trap saves")
                    }
                    AccessKind::LoadReserved { .. }
                    | AccessKind::StoreConditional { .. }
                    | AccessKind::Atomic { .. } => Step::Fail("an atomic access in a trap entry"),
                };
            }
            // Zcmp failed above.
            Memory::Stack(_) => return Step::Fail("a Zcmp instruction in a trap entry"),
        }
        // A jump links `x0` or `ra`.
        let transfer = |target: Address<Image>, link: Option<Reg>| match link {
            None => Step::Jump(target),
            Some(Reg::RA) => Step::Call(target),
            Some(_) => Step::Fail("a jump that links a register other than ra"),
        };
        match flow {
            Flow::Jump {
                target: Target::Direct { offset },
                link,
            } => {
                // The target is the machine's word, wrapping as RV32 does.
                return transfer(
                    Address::new(pc.get().wrapping_add(offset.as_u32())),
                    link.written(),
                );
            }
            Flow::Jump {
                target: Target::Indirect { base, offset },
                link,
            } => {
                let Value::Constant(target) = self.get(base).add(offset.as_i32().into()) else {
                    return Step::Fail("an indirect transfer to an unknown target");
                };
                return transfer(Address::new(target & !1), link.written());
            }
            // `jalr x0, 0(ra)` or `0(t0)`.
            Flow::Return { through } => {
                let Value::Constant(target) = self.get(through) else {
                    return Step::Fail("an indirect transfer to an unknown target");
                };
                return transfer(Address::new(target & !1), None);
            }
            Flow::Branch {
                comparison,
                left,
                right,
                offset,
            } => {
                let target = Address::new(pc.get().wrapping_add(offset.as_u32()));
                return match comparison {
                    Comparison::LessUnsigned | Comparison::GreaterOrEqualUnsigned => {
                        let Some((lower_first, lower_second)) =
                            self.compare(self.get(left), self.get(right))
                        else {
                            return self.fork(target);
                        };
                        // `bltu a, b` is taken when `a` is lower, `bgeu a, b`
                        // when `b` is.
                        let (mut taken, fallthrough) = if comparison == Comparison::LessUnsigned {
                            (lower_first, lower_second)
                        } else {
                            (lower_second, lower_first)
                        };
                        taken.pc = target;
                        *self = fallthrough;
                        Step::Branch(Box::new(taken))
                    }
                    // A flag the frame holds decides the branch.
                    Comparison::Equal | Comparison::NotEqual => {
                        match (self.get(left), self.get(right)) {
                            (Value::Constant(a), Value::Constant(b)) => {
                                if (a == b) == (comparison == Comparison::Equal) {
                                    Step::Jump(target)
                                } else {
                                    Step::Next
                                }
                            }
                            _ => self.fork(target),
                        }
                    }
                    Comparison::Less | Comparison::GreaterOrEqual => self.fork(target),
                };
            }
            Flow::Next | Flow::TrapReturn(_) | Flow::Trap(_) => {}
        }
        // `lui` and `auipc` give constants, `addi`, `add` and `xor` the
        // values the walk follows; every other computation an unknown.
        for computation in instruction.value().computations() {
            let value = match computation.constant(pc) {
                Some(constant) => Value::Constant(constant),
                None => match (computation.op, computation.left, computation.right) {
                    (IntegerOp::Add, Input::Register(src1), Input::Immediate(imm)) => {
                        self.get(src1).add(imm.cast_signed().into())
                    }
                    (IntegerOp::Add, Input::Register(src1), Input::Register(src2)) => {
                        match (self.get(src1), self.get(src2)) {
                            (Value::Constant(c), other) | (other, Value::Constant(c)) => {
                                other.add(i64::from(c as i32))
                            }
                            _ => Value::Unknown,
                        }
                    }
                    (IntegerOp::Xor, Input::Register(src1), Input::Register(src2)) => {
                        self.get(src1).xor(self.get(src2))
                    }
                    _ => Value::Unknown,
                },
            };
            self.set(computation.dest, value);
        }
        Step::Next
    }

    fn fork(&self, target: Address<Image>) -> Step {
        let mut taken = self.clone();
        taken.pc = target;
        Step::Branch(Box::new(taken))
    }
}

fn invalid(message: String) -> Error {
    Error::new(ErrorCode::Integrity, message)
}
