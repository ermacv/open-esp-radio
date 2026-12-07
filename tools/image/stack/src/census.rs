//! The census of code addresses an image holds as a value (`U`), from the
//! image alone: its sections, symbols, relocations and code. No debug
//! information, no name of a function, an executor or a chip.
//!
//! - A data word that holds a function's entry puts it in `U` when code can
//!   reach the word: code makes the address of the word's object and reads
//!   through it or lets it go, or a word code can reach holds that address.
//!   A word outside every sized object can be reached.
//! - An address code makes (`HI20`, `PCREL_HI20`) puts its function in `U`
//!   unless its use is read: the walk follows the value, and what is made
//!   from it, through the making function's graph. A load or store address,
//!   a comparison or a CSR write uses it; anything else lets it go.
//! - An address inside a function, or in code outside every function, is
//!   placed only as a compiler table's entry whose every load goes to that
//!   table's dispatch, or as a code-made value that never goes. Otherwise
//!   the census refuses, as it does a relocation of another form that
//!   names code (a table of offsets is one).
use crate::image::function_bytes;
use crate::{Analysis, Fact, Resolutions, TransferKind};
use oer_tools_analysis_elf::{Function, SymbolKind, rv32::Role};
use oer_tools_analysis_riscv_decode::{
    AccessKind, Base, Extensions, Instruction, Memory, Operand as Source, Reg, Register, Stack,
    decode,
};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::{BTreeMap, BTreeSet};

const IMAGE_SET: Extensions = Extensions::ALL.union(Extensions::ZCMT);

/// Where an address in `U` is held.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Holding {
    /// A data word at this address that code can reach.
    Word { address: u32 },
    /// Made by the code at this site, and let go there.
    Code { site: u32, gone: u32 },
}

/// Why the census gives no set.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Refusal {
    /// A relocation at `site` names code in a form the census does not
    /// read: a difference (a table of offsets), a GOT or TLS form, `c.lui`.
    Form { site: u32 },
    /// The word at `word` holds `address`, inside a function or in code
    /// outside every function, and no table's dispatch places it.
    Interior { word: u32, address: u32 },
    /// The code at `site` makes `address`, inside a function or in code
    /// outside every function, and lets it go at `gone`.
    Made { site: u32, address: u32, gone: u32 },
}

/// The census of one image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Census {
    /// Every function entry in `U`, with each place that holds it.
    pub members: BTreeMap<u32, BTreeSet<Holding>>,
    /// The functions that hold an address inside themselves (a compiler
    /// table's entries, a recovery point): their indirect jumps may be a
    /// dispatch the census cannot tell from a tail call.
    pub interior: BTreeSet<u32>,
    /// Why the census gives no set, if it does not.
    pub refusals: BTreeSet<Refusal>,
}

impl Census {
    /// `U`'s entries, when the census places every code address it reads.
    pub fn set(&self) -> Option<BTreeSet<u32>> {
        self.refusals
            .is_empty()
            .then(|| self.members.keys().copied().collect())
    }
}

/// What the use of an address code makes comes to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Use {
    /// Only as an address of loads or stores, in comparisons and CSR
    /// writes, and nothing loaded through it.
    Used,
    /// As above, and something was loaded through it.
    Read,
    /// As above, a word was loaded through it and every such word went
    /// only to a jump (a dispatch).
    Dispatched,
    /// It, or what was made from it, leaves the walk at this site.
    Gone(u32),
}

/// The census of `image` over the functions of `analysis`.
pub fn census(image: &ImageFacts<'_>, control: &mut Work) -> Result<Census> {
    let functions = image.functions();
    let code = |address: u32| {
        image
            .executable_ranges()
            .iter()
            .any(|&(start, end)| start <= address && address < end)
    };
    let entry = |address: u32| {
        functions
            .binary_search_by_key(&address, |function| function.address)
            .is_ok()
    };
    let containing = |address: u32| {
        let at = functions.partition_point(|function| function.address <= address);
        at.checked_sub(1)
            .and_then(|at| functions.get(at))
            .filter(|function| address - function.address < function.size.max(1))
    };
    let objects = objects(image, control)?;
    let object_of = |address: u32| {
        let at = objects.partition_point(|&(start, _)| start <= address);
        at.checked_sub(1)
            .and_then(|at| objects.get(at))
            .filter(|&&(start, end)| address >= start && address < end)
            .copied()
    };
    let tables = tables(image, control)?;
    let table_of = |address: u32| {
        tables
            .iter()
            .find(|&&(start, end)| address >= start && address < end)
            .copied()
    };

    let mut inputs = Inputs {
        image,
        known: BTreeMap::new(),
    };
    let mut census = Census::default();
    // The objects code reaches by its own uses, and the words it holds.
    let mut reached: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut dispatched: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut words: Vec<(u32, u32)> = Vec::new();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        let site = u32::try_from(address_use.relocation.at).unwrap_or(u32::MAX);
        let value = address_use.value.canonical();
        match address_use.role {
            Role::Hint | Role::Call | Role::Jump | Role::Branch => {}
            // The high half names the address; the low completes it.
            Role::AbsoluteLow | Role::PcRelativeLow => {}
            Role::Other => {
                if value.is_none_or(code) {
                    census.refusals.insert(Refusal::Form { site });
                }
            }
            Role::Word => {
                if let Some(value) = value {
                    words.push((site, value));
                }
            }
            Role::AbsoluteHigh | Role::PcRelativeHigh => {
                let Some(value) = value else {
                    census.refusals.insert(Refusal::Form { site });
                    continue;
                };
                if !code(site) {
                    census.refusals.insert(Refusal::Form { site });
                    continue;
                }
                let entries: Vec<u32> = match table_of(value) {
                    Some((start, _)) => image.jump_table(start).into_iter().flatten().collect(),
                    None => Vec::new(),
                };
                let made = if containing(value).is_some() {
                    Made::Code
                } else {
                    Made::Data
                };
                let walked = match containing(site) {
                    Some(maker) => walk(image, &mut inputs, maker, site, &entries, made, control)?,
                    None => Use::Gone(site),
                };
                if code(value) {
                    match (walked, entry(value)) {
                        (Use::Gone(gone), true) => {
                            census
                                .members
                                .entry(value)
                                .or_default()
                                .insert(Holding::Code { site, gone });
                        }
                        (Use::Gone(gone), false) => {
                            census.refusals.insert(Refusal::Made {
                                site,
                                address: value,
                                gone,
                            });
                        }
                        (_, true) => {}
                        (_, false) => {
                            if let Some(function) = containing(value) {
                                census.interior.insert(function.address);
                            }
                        }
                    }
                }
                let object = table_of(value).or_else(|| object_of(value));
                match (walked, object) {
                    (Use::Used, _) => {}
                    (Use::Dispatched, Some(table)) if Some(table) == table_of(value) => {
                        dispatched.insert(table);
                    }
                    (_, Some(object)) => {
                        reached.insert(object);
                    }
                    // An address outside every object that code reads
                    // through or lets go reaches what lies there: the words
                    // outside every object are reached anyway.
                    (_, None) => {}
                }
            }
        }
    }
    // A table every load of which a dispatch takes is no object code reads
    // otherwise, unless another use reaches it.
    dispatched.retain(|table| !reached.contains(table));
    // Close the reached objects over the words they hold.
    words.sort_unstable();
    let mut pending: Vec<(u32, u32)> = reached.iter().copied().collect();
    let held_in = |object: (u32, u32)| {
        let start = words.partition_point(|&(at, _)| at < object.0);
        words[start..]
            .iter()
            .take_while(move |&&(at, _)| at < object.1)
            .copied()
    };
    for &(at, value) in &words {
        control.checkpoint(1)?;
        if object_of(at).is_none()
            && table_of(at).is_none()
            && let Some(object) = table_of(value).or_else(|| object_of(value))
            && reached.insert(object)
        {
            pending.push(object);
        }
    }
    while let Some(object) = pending.pop() {
        for (_, value) in held_in(object) {
            control.checkpoint(1)?;
            if let Some(next) = table_of(value).or_else(|| object_of(value))
                && reached.insert(next)
            {
                pending.push(next);
            }
        }
    }
    for &(at, value) in &words {
        control.checkpoint(1)?;
        if !code(value) {
            continue;
        }
        let holder = table_of(at).or_else(|| object_of(at));
        let reachable = holder.is_none_or(|holder| reached.contains(&holder));
        let table = table_of(at).filter(|table| dispatched.contains(table));
        if entry(value) {
            if reachable || table.is_some() {
                census
                    .members
                    .entry(value)
                    .or_default()
                    .insert(Holding::Word { address: at });
            }
            continue;
        }
        if let Some(function) = containing(value) {
            census.interior.insert(function.address);
        }
        if reachable && table.is_none() {
            census.refusals.insert(Refusal::Interior {
                word: at,
                address: value,
            });
        }
    }
    Ok(census)
}

/// The sized data objects of the image, `[start, end)`, ascending.
fn objects(image: &ImageFacts<'_>, control: &mut Work) -> Result<Vec<(u32, u32)>> {
    let mut objects = Vec::new();
    for symbol in image.file().symbols() {
        control.checkpoint(1)?;
        if symbol.kind != SymbolKind::Data || !symbol.defined || symbol.size == 0 {
            continue;
        }
        let (Ok(start), Ok(end)) = (
            u32::try_from(symbol.address),
            u32::try_from(symbol.address.saturating_add(symbol.size)),
        ) else {
            continue;
        };
        objects.push((start, end));
    }
    objects.sort_unstable();
    objects.dedup();
    Ok(objects)
}

/// The compiler's jump tables, `[start, end)`: each `.LJTI` label to the
/// next symbol of its section, as [`ImageFacts::jump_table`] reads them.
fn tables(image: &ImageFacts<'_>, control: &mut Work) -> Result<Vec<(u32, u32)>> {
    let mut tables = Vec::new();
    for symbol in image.file().symbols() {
        control.checkpoint(1)?;
        let Ok(start) = u32::try_from(symbol.address) else {
            continue;
        };
        if !image.is_jump_table(start) {
            continue;
        }
        let Some(entries) = image.jump_table(start) else {
            continue;
        };
        let count = u32::try_from(entries.count()).unwrap_or(u32::MAX);
        tables.push((start, start.saturating_add(count.saturating_mul(4))));
    }
    tables.sort_unstable();
    tables.dedup();
    Ok(tables)
}

/// What a walk may assume of the value it follows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Made {
    /// An address in a function: a word loaded through it is code, not an
    /// address, and is not followed.
    Code,
    /// Any other address: a word loaded through it is followed.
    Data,
}

/// What a function does with the registers its caller hands it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Input {
    /// The registers it may read before it writes them.
    read: u32,
    /// The result registers (`a0`, `a1`) it may return unwritten: what the
    /// caller put there comes back.
    through: u32,
}

/// Every argument read: a callee the walk does not read.
const UNKNOWN: Input = Input {
    read: ARGUMENTS,
    through: 0,
};

/// The inputs of functions, by entry. Asked once a function.
struct Inputs<'i, 'a> {
    image: &'i ImageFacts<'a>,
    known: BTreeMap<u32, Input>,
}

impl Inputs<'_, '_> {
    /// The integer registers the function at `entry` may read before it
    /// writes them on some path: what its own instructions read, what a call
    /// or a jump out of it may take (the arguments it has not written), what
    /// a return gives back (`a0`, `a1`), and everything it has not written
    /// where it does not read what an instruction does. A target outside
    /// the image's functions reads every argument.
    fn of(&mut self, entry: u32, control: &mut Work) -> Result<Input> {
        if let Some(&known) = self.known.get(&entry) {
            return Ok(known);
        }
        // A call back into a function being read reads every argument.
        self.known.insert(entry, UNKNOWN);
        let functions = self.image.functions();
        let Ok(at) = functions.binary_search_by_key(&entry, |function| function.address) else {
            return Ok(UNKNOWN);
        };
        let function = &functions[at];
        let bytes = function_bytes(self.image.file(), function)?;
        let (start, end) = (
            function.address,
            function.address.saturating_add(function.size),
        );
        let dispatches = dispatches(self.image, start, end, control)?;
        let mut written: BTreeMap<u32, u32> = BTreeMap::new();
        let mut pending = vec![(start, 0u32)];
        let mut inputs = 0u32;
        let mut through = 0u32;
        while let Some((pc, state)) = pending.pop() {
            control.checkpoint(1)?;
            if let Some(&seen) = written.get(&pc) {
                // The registers written on every path to `pc`.
                let meet = seen & state;
                if meet == seen {
                    continue;
                }
                written.insert(pc, meet);
            } else {
                written.insert(pc, state);
            }
            let state = written.get(&pc).copied().unwrap_or(state);
            let unwritten = !state & !1;
            let code = (pc >= start && pc < end)
                .then(|| bytes.get(pc.wrapping_sub(start) as usize..))
                .flatten()
                .filter(|bytes| !bytes.is_empty());
            let Some(code) = code else {
                inputs |= unwritten;
                continue;
            };
            let Ok(decoded) = decode(code, IMAGE_SET) else {
                inputs |= unwritten;
                continue;
            };
            let instruction = decoded.instruction();
            let after = pc.wrapping_add(decoded.length().bytes() as u32);
            let mut next = state;
            for register in instruction.writes().integers() {
                next |= bit(register);
            }
            let inside = |target: u32| target >= start && target < end;
            match instruction {
                Instruction::I(
                    Base::Beq { offset, src1, src2 }
                    | Base::Bne { offset, src1, src2 }
                    | Base::Blt { offset, src1, src2 }
                    | Base::Bge { offset, src1, src2 }
                    | Base::Bltu { offset, src1, src2 }
                    | Base::Bgeu { offset, src1, src2 },
                ) => {
                    inputs |= (bit(src1) | bit(src2)) & unwritten;
                    let target = pc.wrapping_add(offset.as_u32());
                    if inside(target) {
                        pending.push((target, state));
                    } else {
                        inputs |= ARGUMENTS & unwritten;
                    }
                    pending.push((after, state));
                    continue;
                }
                Instruction::I(Base::Jal { offset, dest }) => {
                    let target = pc.wrapping_add(offset.as_u32());
                    if dest == Reg::ZERO && inside(target) {
                        pending.push((target, state));
                    } else if dest == Reg::RA {
                        let callee = self.of(target, control)?;
                        inputs |= callee.read & unwritten;
                        // What the callee returns unwritten stays unwritten.
                        pending.push((after, (state | !SAVED) & !(callee.through & unwritten)));
                    } else {
                        inputs |= ARGUMENTS & unwritten;
                        if dest != Reg::ZERO {
                            pending.push((after, state | !SAVED));
                        }
                    }
                    continue;
                }
                Instruction::I(Base::Jalr { base, dest, .. }) => {
                    inputs |= bit(base) & unwritten;
                    if dest == Reg::ZERO && base == Reg::RA {
                        through |= RESULTS & unwritten;
                    } else if dest == Reg::ZERO {
                        // A jump the walk does not follow: a tail call,
                        // which takes the arguments, or a dispatch of one of
                        // the function's compiler tables.
                        inputs |= ARGUMENTS & unwritten;
                        for &entry in &dispatches {
                            pending.push((entry, state));
                        }
                    } else {
                        inputs |= ARGUMENTS & unwritten;
                        pending.push((after, state | !SAVED));
                    }
                    continue;
                }
                Instruction::Unimp => continue,
                Instruction::Zcmp(Stack::Pop { ret: Some(_), .. }) => {
                    through |= RESULTS & !next & !1;
                    continue;
                }
                _ => {}
            }
            match reads(instruction, code) {
                Some(read) => inputs |= read & unwritten,
                None => inputs |= unwritten,
            }
            pending.push((after, next));
        }
        let input = Input {
            read: inputs,
            through,
        };
        self.known.insert(entry, input);
        Ok(input)
    }
}

/// The integer registers `instruction` (at `bytes`) reads, besides the
/// control flow its caller reads; `None` where the walk does not know.
fn reads(instruction: Instruction, bytes: &[u8]) -> Option<u32> {
    let mut read = 0u32;
    match instruction.memory() {
        Memory::Access(access) => {
            read |= bit(access.base);
            match access.kind {
                AccessKind::Store {
                    from: Register::Integer(from),
                    ..
                }
                | AccessKind::StoreConditional { from, .. }
                | AccessKind::Atomic { from, .. } => read |= bit(from),
                AccessKind::Store { .. }
                | AccessKind::Load { .. }
                | AccessKind::LoadReserved { .. } => {}
            }
            return match instruction {
                // A floating-point access reads its base alone.
                Instruction::F(_) | Instruction::I(_) | Instruction::A(_) => Some(read),
                _ => None,
            };
        }
        // The prologue's push reads the saved registers and `ra`.
        Memory::Stack(_) => {
            return match instruction {
                Instruction::Zcmp(Stack::Push { .. }) => Some(SAVED | bit(Reg::RA)),
                _ => Some(0),
            };
        }
        Memory::None => {}
    }
    match instruction {
        Instruction::Zicsr(csr) => Some(match csr.source {
            Source::Register(source) => bit(source),
            Source::Immediate(_) => 0,
        }),
        Instruction::Zcmp(Stack::MoveFromSaved { first, second }) => Some(bit(first) | bit(second)),
        Instruction::Zcmp(Stack::MoveToSaved { .. }) => Some(bit(Reg::A0) | bit(Reg::A1)),
        Instruction::Zcmp(_) | Instruction::Zifencei | Instruction::Unimp => Some(0),
        Instruction::F(_) => None,
        _ => match RiscvDecoder.lift(bytes).operation() {
            SemanticOp::Integer { left, right, .. } => {
                for operand in [left, right] {
                    if let Operand::Register(register) = operand {
                        read |= 1u32.wrapping_shl(u32::from(register));
                    }
                }
                Some(read & !1)
            }
            SemanticOp::Upper { .. } | SemanticOp::Fence { .. } | SemanticOp::Link { .. } => {
                Some(0)
            }
            _ => None,
        },
    }
}

/// Follow the register the instruction at `site` (an upper immediate)
/// writes, and every register made from it, through `function`'s graph. A
/// jump through a word loaded through it is the dispatch of the table whose
/// `entries` it made: the walk goes on at each of them.
fn walk(
    image: &ImageFacts<'_>,
    inputs: &mut Inputs<'_, '_>,
    function: &Function,
    site: u32,
    entries: &[u32],
    made: Made,
    control: &mut Work,
) -> Result<Use> {
    let bytes = function_bytes(image.file(), function)?;
    let start = function.address;
    let end = start.saturating_add(function.size);
    let at = |pc: u32| {
        bytes
            .get(pc.wrapping_sub(start) as usize..)
            .filter(|b| !b.is_empty())
    };
    let Some(first) = at(site) else {
        return Ok(Use::Gone(site));
    };
    let Ok(decoded) = decode(first, IMAGE_SET) else {
        return Ok(Use::Gone(site));
    };
    let Some(register) = decoded.instruction().writes().integers().next() else {
        return Ok(Use::Gone(site));
    };
    let next = site.wrapping_add(decoded.length().bytes() as u32);
    // The function's jumps through a table of known entries, as the sweep
    // reads them, and every entry of the compiler's tables whose entries
    // lie in the function: where its dispatches may go.
    let swept = crate::sweep::transfers(image, function, control)?;
    let dispatches = dispatches(image, start, end, control)?;
    // At each instruction: the registers holding an address made from the
    // value (`held`) and those holding a word loaded through one (`loaded`).
    let mut seen: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut pending = vec![(next, bit(register), 0u32)];
    let mut read = false;
    let mut dispatched = false;
    while let Some((pc, held, loaded)) = pending.pop() {
        control.checkpoint(1)?;
        let (held, loaded) = (held & !1, loaded & !1);
        if held | loaded == 0 {
            continue;
        }
        let entry = seen.entry(pc).or_insert((0, 0));
        if entry.0 | held == entry.0 && entry.1 | loaded == entry.1 && entry.0 | entry.1 != 0 {
            continue;
        }
        entry.0 |= held;
        entry.1 |= loaded;
        let (held, loaded) = *entry;
        let any = held | loaded;
        if pc < start || pc >= end {
            return Ok(Use::Gone(pc));
        }
        let Some(bytes) = at(pc) else {
            return Ok(Use::Gone(pc));
        };
        let Ok(decoded) = decode(bytes, IMAGE_SET) else {
            return Ok(Use::Gone(pc));
        };
        let instruction = decoded.instruction();
        let after = pc.wrapping_add(decoded.length().bytes() as u32);
        let has = |set: u32, register: Reg| set & bit(register) != 0;
        let mut written = 0u32;
        for register in instruction.writes().integers() {
            written |= bit(register);
        }
        let (mut next_held, mut next_loaded) = (held & !written, loaded & !written);
        // A call takes what its callee reads and keeps the saved registers
        // (the psABI's integer calling convention, which the analysis takes
        // at every `ra` call).
        let mut call = |callee: Option<u32>, control: &mut Work| -> Result<Option<Input>> {
            let input = match callee {
                Some(callee) => inputs.of(callee, control)?,
                None => UNKNOWN,
            };
            Ok((any & input.read == 0).then_some(input))
        };
        match instruction {
            Instruction::I(
                Base::Beq { offset, src1, src2 }
                | Base::Bne { offset, src1, src2 }
                | Base::Blt { offset, src1, src2 }
                | Base::Bge { offset, src1, src2 }
                | Base::Bltu { offset, src1, src2 }
                | Base::Bgeu { offset, src1, src2 },
            ) => {
                // A comparison of the address is a use; of a loaded word it
                // is no dispatch.
                if has(loaded, src1) || has(loaded, src2) {
                    return Ok(Use::Gone(pc));
                }
                pending.push((pc.wrapping_add(offset.as_u32()), held, loaded));
                pending.push((after, held, loaded));
                continue;
            }
            Instruction::I(Base::Jal { offset, dest }) => {
                let target = pc.wrapping_add(offset.as_u32());
                if dest == Reg::RA {
                    let Some(input) = call(Some(target), control)? else {
                        return Ok(Use::Gone(pc));
                    };
                    let kept = SAVED | input.through;
                    pending.push((after, held & kept, loaded & kept));
                    continue;
                }
                if dest != Reg::ZERO {
                    return Ok(Use::Gone(pc));
                }
                if target < start || target >= end {
                    // A tail call: the callee takes what it reads and gives
                    // our caller back what it returns unwritten.
                    let Some(input) = call(Some(target), control)? else {
                        return Ok(Use::Gone(pc));
                    };
                    if any & input.through != 0 {
                        return Ok(Use::Gone(pc));
                    }
                    continue;
                }
                pending.push((target, held, loaded));
                continue;
            }
            Instruction::I(Base::Jalr { offset, base, dest }) => {
                if dest == Reg::ZERO && has(loaded, base) && !entries.is_empty() {
                    dispatched = true;
                    for &entry in entries {
                        pending.push((entry & !1, held, loaded));
                    }
                    continue;
                }
                if has(any, base) {
                    return Ok(Use::Gone(pc));
                }
                if dest == Reg::RA {
                    // `auipc ra; jalr ra`: a direct call of a known callee.
                    let callee = decode_auipc(bytes_before(&at, pc), Reg::RA).map(|upper| {
                        pc.wrapping_sub(4)
                            .wrapping_add(upper)
                            .wrapping_add(offset.as_u32())
                    });
                    let Some(input) = call(callee, control)? else {
                        return Ok(Use::Gone(pc));
                    };
                    let kept = SAVED | input.through;
                    pending.push((after, held & kept, loaded & kept));
                    continue;
                }
                if dest != Reg::ZERO {
                    return Ok(Use::Gone(pc));
                }
                // A return gives the caller `a0` and `a1` alone.
                if base == Reg::RA {
                    if any & RESULTS != 0 {
                        return Ok(Use::Gone(pc));
                    }
                    continue;
                }
                if let Some((_, targets)) = swept.jumps.iter().find(|(at, _)| *at == pc) {
                    for &target in targets {
                        pending.push((target & !1, held, loaded));
                    }
                    continue;
                }
                // Another jump with an address held in a saved register
                // alone: no tail call, whose epilogue has given the saved
                // registers back (the psABI's convention), so a dispatch of
                // one of the function's tables.
                if any & !SAVED == 0 && !dispatches.is_empty() {
                    for &target in &dispatches {
                        pending.push((target, held, loaded));
                    }
                    continue;
                }
                return Ok(Use::Gone(pc));
            }
            Instruction::Unimp => continue,
            Instruction::Zcmp(Stack::Pop { ret: Some(_), .. }) => {
                if (next_held | next_loaded) & RESULTS != 0 {
                    return Ok(Use::Gone(pc));
                }
                continue;
            }
            Instruction::Zcmp(Stack::MoveFromSaved { first, second }) => {
                for (from, to) in [(first, Reg::A0), (second, Reg::A1)] {
                    if has(held, from) {
                        next_held |= bit(to);
                    }
                    if has(loaded, from) {
                        next_loaded |= bit(to);
                    }
                }
            }
            Instruction::Zcmp(Stack::MoveToSaved { first, second }) => {
                for (to, from) in [(first, Reg::A0), (second, Reg::A1)] {
                    if has(held, from) {
                        next_held |= bit(to);
                    }
                    if has(loaded, from) {
                        next_loaded |= bit(to);
                    }
                }
            }
            _ => match instruction.memory() {
                Memory::Access(access) => {
                    if has(loaded, access.base) {
                        return Ok(Use::Gone(pc));
                    }
                    match access.kind {
                        AccessKind::Load { into, .. } => {
                            if has(held, access.base) && made == Made::Data {
                                read = true;
                                match into {
                                    Register::Integer(into) => next_loaded |= bit(into),
                                    Register::Float(_) => return Ok(Use::Gone(pc)),
                                }
                            }
                        }
                        AccessKind::Store { from, .. } => {
                            if let Register::Integer(from) = from
                                && has(any, from)
                            {
                                return Ok(Use::Gone(pc));
                            }
                        }
                        AccessKind::LoadReserved { .. }
                        | AccessKind::StoreConditional { .. }
                        | AccessKind::Atomic { .. } => {
                            if reads(instruction, bytes).is_none_or(|read| read & any != 0) {
                                return Ok(Use::Gone(pc));
                            }
                        }
                    }
                }
                Memory::Stack(_) => {
                    if reads(instruction, bytes).is_none_or(|read| read & any != 0) {
                        return Ok(Use::Gone(pc));
                    }
                }
                Memory::None => {
                    if let Instruction::Zicsr(csr) = instruction {
                        // A CSR write of the address is its use.
                        if let Source::Register(source) = csr.source
                            && has(loaded, source)
                        {
                            return Ok(Use::Gone(pc));
                        }
                    } else {
                        let Some(read) = reads(instruction, bytes) else {
                            if any != 0 {
                                return Ok(Use::Gone(pc));
                            }
                            pending.push((after, next_held, next_loaded));
                            continue;
                        };
                        // What reads the address is made from it; what
                        // reads a loaded word is no dispatch.
                        if read & loaded != 0 {
                            return Ok(Use::Gone(pc));
                        }
                        if read & held != 0 {
                            next_held |= written;
                        }
                    }
                }
            },
        }
        pending.push((after, next_held, next_loaded));
    }
    Ok(match (read, dispatched) {
        (false, _) => Use::Used,
        (true, true) => Use::Dispatched,
        (true, false) => Use::Read,
    })
}

/// Every entry of the compiler's tables whose entries all lie in
/// `[start, end)`: where a dispatch of that function may go.
fn dispatches(
    image: &ImageFacts<'_>,
    start: u32,
    end: u32,
    control: &mut Work,
) -> Result<Vec<u32>> {
    let mut dispatches = Vec::new();
    for symbol in image.file().symbols() {
        control.checkpoint(1)?;
        let Ok(table) = u32::try_from(symbol.address) else {
            continue;
        };
        if !image.is_jump_table(table) {
            continue;
        }
        let words: Vec<u32> = image.jump_table(table).into_iter().flatten().collect();
        if !words.is_empty() && words.iter().all(|&word| word >= start && word < end) {
            dispatches.extend(words.iter().map(|word| word & !1));
        }
    }
    dispatches.sort_unstable();
    dispatches.dedup();
    Ok(dispatches)
}

/// The bytes of the instruction 4 bytes before `pc`.
fn bytes_before<'b>(at: &dyn Fn(u32) -> Option<&'b [u8]>, pc: u32) -> Option<&'b [u8]> {
    at(pc.wrapping_sub(4))
}

/// The immediate of `auipc register, imm` at `bytes`, shifted.
fn decode_auipc(bytes: Option<&[u8]>, register: Reg) -> Option<u32> {
    let decoded = decode(bytes?, IMAGE_SET).ok()?;
    match decoded.instruction() {
        Instruction::I(Base::Auipc { uimm, dest }) if dest == register => Some(uimm.as_u32()),
        _ => None,
    }
}

/// `s0`..`s11` (`x8`, `x9`, `x18`..`x27`): the registers a callee keeps.
/// SOURCE: RISC-V ELF psABI, Integer Register Convention (callee-saved:
/// `sp`, `s0`-`s11`; arguments `a0`-`a7`; return values `a0`, `a1`).
const SAVED: u32 = (1 << 8) | (1 << 9) | (0x3ff << 18);
/// `a0`..`a7` (`x10`..`x17`): a call's arguments.
const ARGUMENTS: u32 = 0xff << 10;
/// `a0`, `a1`: a return's values.
const RESULTS: u32 = 0b11 << 10;

const fn bit(register: Reg) -> u32 {
    1u32.wrapping_shl(register.number() as u32)
}

/// Every indirect call and indirect jump that no finer fact resolves takes
/// `U`, when the census gives it: a jump only in a function that holds no
/// address inside itself, and not one through `table[index]`.
pub fn census_resolutions(
    analysis: &Analysis,
    census: &Census,
    finer: &Resolutions,
    control: &mut Work,
) -> Result<Resolutions> {
    let mut resolutions = Resolutions::new();
    let Some(set) = census.set() else {
        return Ok(resolutions);
    };
    for (&address, facts) in &analysis.functions {
        for transfer in &facts.transfers {
            control.checkpoint(1)?;
            if transfer.target.is_some()
                || facts.code_facts.contains_key(&transfer.site)
                || finer.get(transfer.site).is_some()
            {
                continue;
            }
            let taken = match transfer.kind {
                TransferKind::Call => true,
                TransferKind::Tail => {
                    transfer.table.is_none() && !census.interior.contains(&address)
                }
            };
            if taken {
                resolutions.add(transfer.site, Fact::AddressCensus, set.iter().copied());
            }
        }
    }
    Ok(resolutions)
}

#[cfg(test)]
mod tests;
