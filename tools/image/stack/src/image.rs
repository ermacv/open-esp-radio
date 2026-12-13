//! Functions, compiler frame records and value-analysis observations of one
//! static RV32 image.
use crate::TransferKind;
use oer_tools_analysis_riscv_analysis::{
    FunctionInput, JumpTableSource, KnownJump, PreparedReferences, research_following_tables,
};
use oer_tools_analysis_riscv_decode::Address;
use oer_tools_analysis_riscv_decode::Extensions;
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::ProgramView;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::BTreeMap;

const SP: u8 = 2;

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;

/// A defined code symbol and every alias at its address.
pub use oer_tools_analysis_riscv_program::code::Function;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::Integrity, message)
}

/// The words of the data object that starts at `address` in an unwritable
/// section: a table whose every entry an index the language bounds-checks
/// against the object's length may load.
pub(crate) fn table(
    image: &ImageFacts<'_>,
    address: u32,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let Some(size) = image.data_object(Address::new(address)) else {
        return Ok(None);
    };
    words(image, address, size / 4, control)
}

/// The `count` read-only words from `base`, each charged to `control`
/// before it is read; `None` at the first word outside read-only data.
pub(crate) fn words(
    image: &ImageFacts<'_>,
    base: u32,
    count: u64,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let mut words = Vec::new();
    for i in 0..count {
        control.checkpoint(1)?;
        let Some(word) = image.read_only_word(Address::new(base.wrapping_add(4 * i as u32))) else {
            return Ok(None);
        };
        words.push(word);
    }
    Ok(Some(words))
}

/// The entries of the jump table the compiler labelled at `base`, each
/// charged to `control` as it is read.
pub(crate) fn jump_table(
    image: &ImageFacts<'_>,
    base: u32,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let Some(entries) = image.jump_table(Address::new(base)) else {
        return Ok(None);
    };
    let mut words = Vec::new();
    for (index, entry) in entries.enumerate() {
        control.checkpoint(1)?;
        let address = u32::try_from(index)
            .ok()
            .and_then(|index| index.checked_mul(4))
            .and_then(|offset| base.checked_add(offset));
        if address.and_then(|address| image.read_only_word(Address::new(address))) != Some(entry) {
            return Ok(None);
        }
        words.push(entry);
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
        let Some(words) =
            oer_tools_analysis_riscv_program::tables::ImageTables { image: self.image }
                .entries(base, count, section, control)?
        else {
            return Ok(None);
        };
        let (AbstractValue::Constant { value: base }
        | AbstractValue::ImageAddress { address: base }) = base
        else {
            return Ok(None);
        };
        for (index, &entry) in words.entries.iter().enumerate() {
            control.checkpoint(1)?;
            let address = u32::try_from(index)
                .ok()
                .and_then(|index| index.checked_mul(4))
                .and_then(|offset| base.checked_add(offset));
            if address
                .and_then(|address| self.image.read_only_word(Address::new(address)))
                .map(u64::from)
                != Some(entry)
            {
                return Ok(None);
            }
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
pub fn stack_sizes(image: &ImageFacts<'_>, control: &mut Work) -> Result<BTreeMap<u32, u64>> {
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
        let address = u32::from_le_bytes(address.try_into().unwrap());
        at += 4;
        let size = uleb128(bytes, &mut at)?;
        if let Some(previous) = sizes.insert(address, size)
            && previous != size
        {
            return Err(invalid(format!(
                "{address:#010x} has .stack_sizes {previous} and {size}"
            )));
        }
    }
    Ok(sizes)
}

/// The bytes of `function` in its section.
pub(crate) fn function_bytes<'a>(
    file: &oer_tools_analysis_elf::Executable<'a>,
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
        .get(start..start + function.size as usize)
        .ok_or_else(|| invalid(format!("{} exceeds its section", function.label())))
}

/// What the value analysis observed in one function.
pub(crate) struct Observation {
    /// The deepest entry-relative `sp`, unless some `sp` value is not entry-relative.
    pub depth: Option<u64>,
    pub complete: bool,
    /// The complete graph never moves `sp` from its entry value: every
    /// return leaves it there, whichever register it returns through.
    pub keeps_sp: bool,
    pub expression_limited: bool,
    pub limit_events: [u64; 2],
    /// Transfers whose target the value analysis resolved.
    pub resolved: Vec<(u32, u32, TransferKind)>,
    /// Sites of indirect jumps whose targets the analysis found inside the
    /// function, and those it followed through a proven jump table, whose
    /// entries all lie inside it: code the linear sweep already covers.
    pub local_jumps: Vec<u32>,
    /// Bytes below the entry `sp` at each transfer the analysis reached.
    pub site_depths: BTreeMap<u32, u64>,
    /// The exact integer registers at each transfer the analysis reached.
    pub site_registers: BTreeMap<u32, [Option<u32>; 32]>,
    pub predecessors: BTreeMap<u32, Vec<u32>>,
    /// The function's own control flow: each edge from an instruction to
    /// one inside the function, a call's excepted ([`FunctionFacts::edges`]).
    pub edges: Vec<(u32, u32)>,
    pub(crate) open_graph: OpenGraph,
}

impl Observation {
    /// Only this unresolved external indirect exit is missing. Its eventual
    /// targets must all be outside the function before using this proof.
    pub fn closed_except(&self, site: u32) -> bool {
        !self.open_graph.whole
            && self.open_graph.sites.len() == 1
            && self.open_graph.sites.get(&u64::from(site)) == Some(&true)
            && !self
                .predecessors
                .values()
                .any(|incoming| incoming.contains(&site))
    }

    /// A sole open exit whose value-analysis targets are all external. Feeding
    /// those targets back to the graph can prove the function's own frame.
    pub fn resolved_external_exit(&self, function: &Function) -> Option<u32> {
        let (&site, _) = self.open_graph.sites.first_key_value()?;
        let site = u32::try_from(site).ok()?;
        if !self.closed_except(site) {
            return None;
        }
        let mut resolved = false;
        for &(_, target, kind) in self.resolved.iter().filter(|(at, ..)| *at == site) {
            if kind != TransferKind::Tail
                || (target >= function.address.get()
                    && target - function.address.get() < function.size)
            {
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

    fn record(&mut self, record: &FunctionRecord) {
        if oer_tools_analysis_riscv_analysis::closes_local_graph(record) {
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
    unexpanded: Vec<u32>,
    site_depths: BTreeMap<u32, u64>,
    site_registers: BTreeMap<u32, [Option<u32>; 32]>,
    transfers: Vec<(u32, u32, TransferKind)>,
    predecessors: BTreeMap<u32, Vec<u32>>,
    edges: Vec<(u32, u32)>,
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
                    let incoming = self.predecessors.entry(*target as u32).or_default();
                    if !incoming.contains(&(*from as u32)) {
                        incoming.push(*from as u32);
                    }
                    // A call into the function itself enters it anew; it
                    // closes no path of this invocation.
                    if *relation != EdgeKind::Call {
                        self.edges.push((*from as u32, *target as u32));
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
                let addresses: Option<Vec<u32>> = match target {
                    AbstractValue::ImageAddress { address } => Some(vec![*address]),
                    AbstractValue::Alternatives { values } => values
                        .values()
                        .iter()
                        .map(|value| match value {
                            ValueAlternative::ImageAddress { address } => Some(*address),
                            _ => None,
                        })
                        .collect(),
                    _ => None,
                };
                for address in addresses.into_iter().flatten() {
                    self.transfers.push((*offset as u32, address, kind));
                }
            }
            FunctionRecord::SemanticGap {
                offset,
                reason: SemanticGapReason::UnexpandedControlFlow,
            } => self.unexpanded.push(*offset as u32),
            FunctionRecord::SemanticGap {
                reason: SemanticGapReason::ExpressionLimit,
                ..
            } => self.expression_limited = true,
            FunctionRecord::CallInputs { offset, registers } => {
                if let Some(AbstractValue::EntryStack { offset: sp }) = registers.get(SP as usize) {
                    self.site_depths.insert(*offset as u32, sp.unsigned_abs());
                }
                self.site_registers
                    .insert(*offset as u32, exact_registers(registers));
            }
            _ => {}
        }
        Ok(())
    }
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
fn hands_back(code: &[u8], start: u32, first: u64, set: Extensions) -> bool {
    use oer_tools_analysis_riscv_decode::{
        Access, AccessKind, Flow, Instruction, Memory, Reg, Register, decode,
    };
    let sp = Reg::SP;
    let Some(mut offset) = first
        .checked_sub(u64::from(start))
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
    traps: oer_tools_analysis_riscv_analysis::TrapSemantics,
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
        let references = PreparedReferences::new(&[], function.section as u32, &isa, control)?;
        let mut observer = Observer {
            deepest: 0,
            shallowest: 0,
            dynamic: None,
            expression_limited: false,
            unexpanded: Vec::new(),
            site_depths: BTreeMap::new(),
            site_registers: BTreeMap::new(),
            transfers: Vec::new(),
            predecessors: BTreeMap::new(),
            edges: Vec::new(),
            open_graph: OpenGraph::default(),
        };
        let (summary, followed) = research_following_tables(
            FunctionInput {
                traps,
                image: Some(&view),
                section: function.section as u32,
                extent: CodeRange {
                    start: u64::from(function.address.get()),
                    length: u64::from(function.size),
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
            .is_some_and(|first| !hands_back(code, function.address.get(), first, set));
        let complete = summary.coverage.decoding
            && observer.open_graph.closed()
            && observer.unexpanded.is_empty()
            && !dynamic
            && !observer.expression_limited;
        let depth = (!dynamic).then_some(observer.deepest.unsigned_abs());
        let mut local_jumps = observer.unexpanded;
        for table in &followed.tables {
            local_jumps.push(table.site() as u32);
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
            predecessors: observer.predecessors,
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
