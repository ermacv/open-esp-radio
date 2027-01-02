//! Functions, compiler frame records and value-analysis observations of one
//! static RV32 image.
use crate::{LoadAddress, TransferKind};
use oer_analysis_riscv_analysis::{
    FunctionInput, JumpTableSource, KnownJump, PreparedReferences, research_following_tables,
};
use oer_analysis_riscv_decode::Extensions;
use oer_analysis_riscv_decode::Length;
use oer_analysis_riscv_lift::RiscvDecoder;
use oer_analysis_riscv_model::*;
use oer_analysis_riscv_program::ProgramView;
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_portable_values_address_space::{Address, Image, Offset};
use std::collections::BTreeMap;

const SP: u8 = 2;

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;

/// A defined code symbol and every alias at its address.
pub use oer_analysis_riscv_program::code::Function;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::Integrity, message)
}

/// The words of the data object that starts at `address` in an unwritable
/// section: a table whose every entry an index the language bounds-checks
/// against the object's length may load.
pub(crate) fn table(
    image: &ImageFacts<'_>,
    address: Address<Image>,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let Some(size) = image.data_object(address) else {
        return Ok(None);
    };
    words(image, address, size / 4, control)
}

/// The `count` read-only words from `base`, each charged to `control`
/// before it is read; `None` at the first word outside read-only data.
pub(crate) fn words(
    image: &ImageFacts<'_>,
    base: Address<Image>,
    count: u64,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let mut words = Vec::new();
    let mut at = Some(base);
    for _ in 0..count {
        control.checkpoint(1)?;
        let Some(word) = at.and_then(|address| image.read_only_word(address)) else {
            return Ok(None);
        };
        words.push(word);
        at = at.and_then(|address| address.checked_add(Offset::WORD));
    }
    Ok(Some(words))
}

/// The entries of the jump table the compiler labelled at `base`, each
/// charged to `control` as it is read.
pub(crate) fn jump_table(
    image: &ImageFacts<'_>,
    base: Address<Image>,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let Some(entries) = image.jump_table(base) else {
        return Ok(None);
    };
    let mut words = Vec::new();
    let mut at = Some(base);
    for entry in entries {
        control.checkpoint(1)?;
        if at.and_then(|address| image.read_only_word(address)) != Some(entry) {
            return Ok(None);
        }
        words.push(entry);
        at = at.and_then(|address| address.checked_add(Offset::WORD));
    }
    Ok(Some(words))
}

/// Labels and relocations delimit the candidate table; the image's immutable
/// words must independently agree with every entry before it can close a CFG.
pub(crate) struct ReadOnlyTables<'f, 'a> {
    pub image: &'f ImageFacts<'a>,
}

impl TableEntries for ReadOnlyTables<'_, '_> {
    fn entries(
        &self,
        base: &AbstractValue,
        count: Option<u32>,
        section: u32,
        control: &mut Work,
    ) -> Result<Option<TableWords>> {
        let Some(words) = oer_analysis_riscv_program::tables::ImageTables { image: self.image }
            .entries(base, count, section, control)?
        else {
            return Ok(None);
        };
        let (AbstractValue::Constant { value: base }
        | AbstractValue::ImageAddress { address: base }) = base
        else {
            return Ok(None);
        };
        // The base's word is the table's address.
        let mut at = Some(Address::new(*base));
        for &entry in &words.entries {
            control.checkpoint(1)?;
            if at
                .and_then(|address| self.image.read_only_word(address))
                .map(u64::from)
                != Some(entry)
            {
                return Ok(None);
            }
            at = at.and_then(|address| address.checked_add(Offset::WORD));
        }
        Ok(Some(words))
    }
}

/// The ULEB128 value at `at`, refused when it does not fit 64 bits: a frame
/// read with its high bits lost would be a bound too low.
fn uleb128(bytes: &[u8], at: &mut usize) -> Result<u64> {
    let truncated = || invalid("truncated .stack_sizes entry");
    let mut rest =
        gimli::EndianSlice::new(bytes.get(*at..).ok_or_else(truncated)?, gimli::LittleEndian);
    let before = rest.len();
    let value = gimli::leb128::read::unsigned(&mut rest).map_err(|error| match error {
        gimli::Error::BadUnsignedLeb128 => invalid(".stack_sizes value wider than 64 bits"),
        _ => truncated(),
    })?;
    *at += before - rest.len();
    Ok(value)
}

/// The compiler's frame record of each function: `.stack_sizes` entries of a
/// 32-bit address followed by a ULEB128 size. An image without the section has
/// no records; one function recorded twice with different sizes is an error.
pub fn stack_sizes(
    image: &ImageFacts<'_>,
    control: &mut Work,
) -> Result<BTreeMap<Address<Image>, Offset>> {
    let file = image.file();
    let mut sizes = BTreeMap::new();
    let Some(section) = file.section_by_name(".stack_sizes") else {
        return Ok(sizes);
    };
    let bytes = section.data;
    // At least five bytes per record.
    control.checkpoint(bytes.len() as u64 / 5)?;
    let mut at = 0;
    while at < bytes.len() {
        let address = bytes
            .get(at..at + 4)
            .ok_or_else(|| invalid("truncated .stack_sizes address"))?;
        // The section's word, one step inside: the function's address.
        let address = Address::new(u32::from_le_bytes(address.try_into().unwrap()));
        at += 4;
        // The record's number, one step inside: the frame's extent.
        let size = Offset::of_field(".stack_sizes record", uleb128(bytes, &mut at)?)?;
        if let Some(previous) = sizes.insert(address, size)
            && previous != size
        {
            return Err(invalid(format!(
                "{address:#010x} has .stack_sizes {} and {}",
                previous.get(),
                size.get()
            )));
        }
    }
    Ok(sizes)
}

/// The bytes of `function` in its section.
pub(crate) fn function_bytes<'a>(
    file: &oer_analysis_elf::Executable<'a>,
    function: &Function,
) -> Result<&'a [u8]> {
    let section = file
        .section(function.section)
        .map_err(|_| invalid("function in a missing section"))?;
    let start = u64::from(function.address.get())
        .checked_sub(section.address)
        .ok_or_else(|| invalid("function before its section"))? as usize;
    section
        .data
        .get(start..start + function.size.get() as usize)
        .ok_or_else(|| invalid(format!("{} exceeds its section", function.label())))
}

/// The address past `function`'s last byte: its first address and its
/// symbol's size; none past the address space.
pub(crate) fn code_end(function: &Function) -> Option<Address<Image>> {
    function.address.checked_add(function.size)
}

/// The length of an instruction the lifter reads as `bytes` bytes: 2 or
/// 4, none else.
pub(crate) const fn length(bytes: u8) -> Option<Length> {
    match bytes {
        2 => Some(Length::Bits16),
        4 => Some(Length::Bits32),
        _ => None,
    }
}

/// A walk through a function's code: the byte index of the next
/// instruction in the code's bytes and that instruction's address, each
/// step by an instruction's length.
#[derive(Clone, Copy)]
pub(crate) struct Walk {
    pub(crate) index: usize,
    pub(crate) pc: Address<Image>,
}

impl Walk {
    /// The walk from `function`'s first instruction.
    pub(crate) const fn of(function: &Function) -> Self {
        Self {
            index: 0,
            pc: function.address,
        }
    }

    /// Past an instruction of `length`; false where its end passes the
    /// address space, which no function's code reaches.
    pub(crate) fn step(&mut self, length: Length) -> bool {
        match self.pc.checked_add(Offset::from(length)) {
            Some(pc) => {
                self.pc = pc;
                self.index = self.index.saturating_add(length.bytes());
                true
            }
            None => false,
        }
    }
}

/// What the value analysis observed in one function.
pub(crate) struct Observation {
    /// The deepest entry-relative `sp`, unless some `sp` value is not entry-relative.
    pub depth: Option<Offset>,
    pub complete: bool,
    /// The complete graph never moves `sp` from its entry value: every
    /// return leaves it there, whichever register it returns through.
    pub keeps_sp: bool,
    pub expression_limited: bool,
    pub limit_events: [u64; 2],
    /// Transfers whose target the value analysis resolved.
    pub resolved: Vec<(Address<Image>, Address<Image>, TransferKind)>,
    /// Sites of indirect jumps whose targets the analysis found inside the
    /// function, and those it followed through a proven jump table, whose
    /// entries all lie inside it: code the linear sweep already covers.
    pub local_jumps: Vec<Address<Image>>,
    /// Bytes below the entry `sp` at each transfer the analysis reached.
    pub site_depths: BTreeMap<Address<Image>, Offset>,
    /// The exact integer registers at each transfer the analysis reached.
    pub site_registers: BTreeMap<Address<Image>, [Option<u32>; 32]>,
    /// What the analysis knows of the address each load reads, by site.
    pub loads: BTreeMap<Address<Image>, LoadAddress>,
    pub predecessors: BTreeMap<Address<Image>, Vec<Address<Image>>>,
    /// The function's own control flow: each edge from an instruction to
    /// one inside the function, a call's excepted ([`FunctionFacts::edges`]).
    pub edges: Vec<(Address<Image>, Address<Image>)>,
    /// Whether each jump inside the function is among [`Self::edges`] by all its targets.
    pub jumps_known: bool,
    /// As [`Self::jumps_known`], but for jumps through a register of which the analysis knows nothing ([`OpenGraph::exits`]):
    /// whether one leads into the function is the image's to say.
    pub jumps_known_or_blind: bool,
    pub(crate) open_graph: OpenGraph,
}

impl Observation {
    /// Only this unresolved external indirect exit is missing. Its eventual
    /// targets must all be outside the function before using this proof.
    pub fn closed_except(&self, site: Address<Image>) -> bool {
        !self.open_graph.whole
            && self.open_graph.sites.len() == 1
            && self.open_graph.sites.get(&u64::from(site.get())) == Some(&true)
            && !self
                .predecessors
                .values()
                .any(|incoming| incoming.contains(&site))
    }

    /// A sole open exit whose value-analysis targets are all external. Feeding
    /// those targets back to the graph can prove the function's own frame.
    pub fn resolved_external_exit(&self, function: &Function) -> Option<Address<Image>> {
        let (&site, _) = self.open_graph.sites.first_key_value()?;
        let site = Address::of_field("open site", site).ok()?;
        if !self.closed_except(site) {
            return None;
        }
        let mut resolved = false;
        for &(_, target, kind) in self.resolved.iter().filter(|(at, ..)| *at == site) {
            if kind != TransferKind::Tail || crate::inside(function, target) {
                return None;
            }
            resolved = true;
        }
        resolved.then_some(site)
    }
}

#[derive(Default)]
pub(crate) struct OpenGraph {
    // A site is eligible only if every opening record there is an
    // unresolved external indirect edge, rather than a gap or conflict.
    sites: BTreeMap<u64, bool>,
    whole: bool,
}

impl OpenGraph {
    pub(crate) fn closed(&self) -> bool {
        !self.whole && self.sites.is_empty()
    }

    /// Whether all that opens the graph is jumps through a register whose targets are not known.
    pub(crate) fn exits(&self) -> bool {
        !self.whole && self.sites.values().all(|&eligible| eligible)
    }

    fn record(&mut self, record: &FunctionRecord) {
        if oer_analysis_riscv_analysis::closes_local_graph(record) {
            return;
        }
        let (site, eligible) = match record {
            FunctionRecord::Edge {
                from,
                target,
                relation,
                external,
            } => (
                *from,
                target.is_none() && *relation == EdgeKind::Indirect && *external,
            ),
            FunctionRecord::Gap { start, .. } => (*start, false),
            _ => {
                self.whole = true;
                return;
            }
        };
        *self.sites.entry(site).or_insert_with(|| true) &= eligible;
    }
}

/// The value analysis's records of one function, read into what the stack
/// analysis keeps.
struct Observer {
    deepest: i64,
    shallowest: i64,
    /// The first offset where some `sp` value is not entry-relative.
    dynamic: Option<u64>,
    expression_limited: bool,
    unexpanded: Vec<Address<Image>>,
    site_depths: BTreeMap<Address<Image>, Offset>,
    site_registers: BTreeMap<Address<Image>, [Option<u32>; 32]>,
    loads: BTreeMap<Address<Image>, LoadAddress>,
    transfers: Vec<(Address<Image>, Address<Image>, TransferKind)>,
    predecessors: BTreeMap<Address<Image>, Vec<Address<Image>>>,
    edges: Vec<(Address<Image>, Address<Image>)>,
    open_graph: OpenGraph,
}

impl FunctionSink for Observer {
    fn record(&mut self, record: &FunctionRecord, _: &mut Work) -> Result<()> {
        self.open_graph.record(record);
        match record {
            FunctionRecord::Edge {
                from,
                target,
                external,
                relation,
            } => {
                if let Some(target) = target
                    && !external
                {
                    let (from, target) = (widened(*from), widened(*target));
                    let incoming = self.predecessors.entry(target).or_default();
                    if !incoming.contains(&from) {
                        incoming.push(from);
                    }
                    // A call into the function itself enters it anew; it
                    // closes no path of this invocation.
                    if *relation != EdgeKind::Call {
                        self.edges.push((from, target));
                    }
                }
            }
            FunctionRecord::Value {
                offset: at,
                register: SP,
                value,
                ..
            } => match value {
                AbstractValue::EntryStack { offset } => {
                    self.deepest = self.deepest.min(*offset);
                    self.shallowest = self.shallowest.max(*offset);
                }
                _ => {
                    self.dynamic = Some(self.dynamic.map_or(*at, |first| first.min(*at)));
                }
            },
            FunctionRecord::Transfer {
                offset,
                target,
                call,
            } => {
                let kind = if *call {
                    TransferKind::Call
                } else {
                    TransferKind::Tail
                };
                // Every alternative must be an address for the site to count
                // as resolved.
                let addresses: Option<Vec<Address<Image>>> = match target {
                    AbstractValue::ImageAddress { address } => Some(vec![Address::new(*address)]),
                    AbstractValue::Alternatives { values } => values
                        .values()
                        .iter()
                        .map(|value| match value {
                            ValueAlternative::ImageAddress { address } => {
                                Some(Address::new(*address))
                            }
                            _ => None,
                        })
                        .collect(),
                    _ => None,
                };
                for address in addresses.into_iter().flatten() {
                    self.transfers.push((widened(*offset), address, kind));
                }
            }
            FunctionRecord::SemanticGap {
                offset,
                reason: SemanticGapReason::UnexpandedControlFlow,
            } => self.unexpanded.push(widened(*offset)),
            FunctionRecord::SemanticGap {
                reason: SemanticGapReason::ExpressionLimit,
                ..
            } => self.expression_limited = true,
            FunctionRecord::MemoryAccess {
                offset,
                access: MemoryKind::Load | MemoryKind::LoadReserved | MemoryKind::FloatLoad,
                address,
                ..
            } => {
                let site = widened(*offset);
                let known = load_address(address);
                let known = match self.loads.remove(&site) {
                    Some(earlier) => earlier.or(known),
                    None => known,
                };
                self.loads.insert(site, known);
            }
            FunctionRecord::CallInputs { offset, registers } => {
                if let Some(AbstractValue::EntryStack { offset: sp }) = registers.get(SP as usize) {
                    // The record's number, one step inside: the site's depth.
                    let depth = Offset::of_field("call site's sp", sp.unsigned_abs())?;
                    self.site_depths.insert(widened(*offset), depth);
                }
                self.site_registers
                    .insert(widened(*offset), exact_registers(registers));
            }
            _ => {}
        }
        Ok(())
    }
}

/// What `address` says of the place a load reads.
fn load_address(address: &AbstractValue) -> LoadAddress {
    let exact = |address: u32| LoadAddress::Exact([Address::new(address)].into());
    match address {
        AbstractValue::Constant { value: address } | AbstractValue::ImageAddress { address } => {
            exact(*address)
        }
        AbstractValue::EntryStack { .. } => LoadAddress::Stack,
        AbstractValue::Alternatives { values } => values
            .values()
            .iter()
            .map(|value| match value {
                ValueAlternative::Constant { value: address }
                | ValueAlternative::ImageAddress { address } => exact(*address),
                ValueAlternative::EntryStack { .. } => LoadAddress::Stack,
                ValueAlternative::Section { .. } | ValueAlternative::Symbol { .. } => {
                    LoadAddress::Unread
                }
            })
            .reduce(LoadAddress::or)
            .unwrap_or(LoadAddress::Unread),
        AbstractValue::Unknown
        | AbstractValue::Expression { .. }
        | AbstractValue::Section { .. }
        | AbstractValue::Symbol { .. } => LoadAddress::Unread,
    }
}

/// The address a 64-bit field holds of an RV32 address: a value-analysis
/// record's, or an ELF32 field its reader widened. Its low 32 bits, the
/// address.
pub(crate) fn widened(field: u64) -> Address<Image> {
    Address::new(field as u32)
}

/// The exact integer registers among a call site's inputs.
pub(crate) fn exact_registers(registers: &[AbstractValue]) -> [Option<u32>; 32] {
    let mut exact = [None; 32];
    for (slot, value) in exact.iter_mut().zip(registers) {
        *slot = match value {
            AbstractValue::Constant { value: v } | AbstractValue::ImageAddress { address: v } => {
                Some(*v)
            }
            _ => None,
        };
    }
    exact
}

/// The jump tables of a function's dispatches, from the facts of its image.
pub(crate) type Tables<'a> = dyn JumpTableSource<Table = JumpDispatch> + 'a;

/// The bounded value analysis of one function, its control-flow graph
/// following the indirect jumps the given jumps name and the jump tables
/// the given source proves ([`research_following_tables`]).
pub(crate) type Observe<'a> =
    dyn FnMut(&Function, &[KnownJump], &Tables<'_>, &mut Work) -> Result<Observation> + 'a;

/// Whether the first `sp` value that is not entry-relative, at `first`
/// (an offset of the function at `start`), is a load of `sp` from memory
/// after which the function can only leave. After the load, in order to the
/// function's end, only these may come:
/// - a load or store whose base is not `sp` (no access through the stack
///   the load handed over);
/// - a CSR access;
/// - then one way out: a return of no memory access (a `jalr`, `Flow::Return`)
///   or a trap return, with no transfer and no other instruction between.
///
/// The load itself may read through `sp`: it reads the function's own
/// frame, which its depth already counts. What a later instruction does with
/// `sp`'s value (a CSR takes it, a store writes it to memory through another
/// base, a load or a CSR read replaces it) touches no stack of this
/// function's. The function's stack is handed back by the load: what it used
/// before the load is its depth, and where the exit goes is not claimed.
fn hands_back(code: &[u8], start: Address<Image>, first: u64, set: Extensions) -> bool {
    use oer_analysis_riscv_decode::{
        Access, AccessKind, Flow, Instruction, Memory, Reg, Register, decode,
    };
    let sp = Reg::SP;
    let Some(mut offset) = first
        .checked_sub(u64::from(start.get()))
        .and_then(|offset| usize::try_from(offset).ok())
    else {
        return false;
    };
    let mut loaded = false;
    while let Some(bytes) = code.get(offset..) {
        let Ok(decoded) = decode(bytes, set) else {
            return false;
        };
        let instruction = decoded.instruction();
        let memory = instruction.memory();
        if !loaded {
            // The first value off the entry's frame is the load itself.
            match memory {
                Memory::Access(Access {
                    kind: AccessKind::Load { into, .. },
                    ..
                }) if into == Register::Integer(sp) => loaded = true,
                _ => return false,
            }
        } else {
            match instruction.flow() {
                Flow::TrapReturn(_) => return true,
                // A `cm.popret` loads through the stack the load handed
                // over: not this way out.
                Flow::Return { .. } => return memory == Memory::None,
                Flow::Next => match instruction {
                    // A wait goes on at the next instruction: no part of
                    // the way out.
                    Instruction::Wfi => return false,
                    _ if instruction.csr().is_some() => {}
                    // A base access (in `Next`, the forms of no extension
                    // are the base's) away from the stack handed over.
                    _ if instruction.extension().is_none()
                        && matches!(memory, Memory::Access(access) if access.base != sp) => {}
                    _ => return false,
                },
                Flow::Branch { .. } | Flow::Jump { .. } | Flow::Trap(_) => return false,
            }
        }
        offset += decoded.length().bytes();
    }
    false
}

/// Run `body` with an observer of `image`'s functions: `observe(function,
/// jumps, tables)` runs the bounded value analysis over one
/// function, its control-flow graph following the indirect jumps `jumps`
/// names and the tables `tables` proves.
pub(crate) fn observing<R>(
    image: &ImageFacts<'_>,
    call_behavior: &dyn CallBehavior,
    traps: oer_analysis_riscv_analysis::TrapSemantics,
    control: &mut Work,
    body: impl FnOnce(&mut Observe<'_>, &mut Work) -> Result<R>,
) -> Result<R> {
    let file = image.file();
    let set = crate::set::of_image(image)?;
    let isa = RiscvDecoder::new(set);
    let view = ProgramView::new(image.bytes(), file, ConstantMemory::default(), control)?
        .map_err(crate::outside_profile)?;
    let mut observe = |function: &Function,
                       jumps: &[KnownJump],
                       tables: &Tables<'_>,
                       control: &mut Work|
     -> Result<Observation> {
        let code = function_bytes(file, function)?;
        let references =
            PreparedReferences::new(&[], function.section.get() as u32, &isa, control)?;
        let mut observer = Observer {
            deepest: 0,
            shallowest: 0,
            dynamic: None,
            expression_limited: false,
            unexpanded: Vec::new(),
            site_depths: BTreeMap::new(),
            site_registers: BTreeMap::new(),
            loads: BTreeMap::new(),
            transfers: Vec::new(),
            predecessors: BTreeMap::new(),
            edges: Vec::new(),
            open_graph: OpenGraph::default(),
        };
        let (summary, followed) = research_following_tables(
            FunctionInput {
                traps,
                image: Some(&view),
                section: function.section.get() as u32,
                extent: CodeRange {
                    start: u64::from(function.address.get()),
                    length: u64::from(function.size.get()),
                },
                bytes: code,
                relocations: &references,
                data_ranges: &[],
                jumps,
                returns: &NoSummaries,
                call_behavior,
            },
            tables,
            &isa,
            control,
            &mut observer,
            // The psABI preserves sp and the saved registers across calls.
            Some(CallAbi::RiscvInteger),
        )?;
        // Calls retain their local continuation under the psABI even when
        // their target is unknown. Prove this frame from the local graph;
        // the stack walk must still resolve and bound every callee.
        // A load of `sp` from memory hands the stack to whatever it loads;
        // where only an exit can follow it, the function's own depth is
        // what it used before the load.
        let dynamic = observer
            .dynamic
            .is_some_and(|first| !hands_back(code, function.address, first, set));
        let jumps_known_or_blind = summary.coverage.decoding
            && observer.open_graph.exits()
            && observer.unexpanded.is_empty();
        let jumps_known = jumps_known_or_blind && observer.open_graph.closed();
        let complete = jumps_known && !dynamic && !observer.expression_limited;
        let depth = (!dynamic)
            .then(|| Offset::of_field("deepest sp", observer.deepest.unsigned_abs()))
            .transpose()?;
        let mut local_jumps = observer.unexpanded;
        for table in &followed.tables {
            local_jumps.push(widened(table.site()));
        }
        let keeps_sp = complete && observer.deepest == 0 && observer.shallowest == 0;
        Ok(Observation {
            keeps_sp,
            expression_limited: observer.expression_limited,
            limit_events: summary.limit_events,
            depth,
            complete,
            resolved: observer.transfers,
            local_jumps,
            site_depths: observer.site_depths,
            site_registers: observer.site_registers,
            loads: observer.loads,
            predecessors: observer.predecessors,
            jumps_known,
            jumps_known_or_blind,
            edges: {
                let mut edges = observer.edges;
                edges.sort_unstable();
                edges.dedup();
                edges
            },
            open_graph: observer.open_graph,
        })
    };
    body(&mut observe, control)
}
