//! Two builds of the same firmware compared by their MMIO behavior, function
//! by function: the register-access observations inside the given windows,
//! without what changes between builds of unchanged code: symbol hashes,
//! code layout, branch offsets, the addresses of loaded data, and a stored
//! address of a sized symbol that moved: a stored value matches an
//! identical access first, then the same symbol and offset, then the same
//! value. Any other stored image address compares by value.
//!
//! A function is its place in its build: the input, the object and the
//! symbol that define it. The functions of the two builds are paired by the
//! correspondence of `oer-tools-analysis-function-identity` (the symbol
//! name, then the symbol name in its object, the demangled name, the body,
//! the call graph, similarity and the neighbourhood), and a function it leaves unpaired with candidates is
//! ambiguous, compared with none of them.
use crate::in_process::Executable;
use crate::*;
use oer_tools_analysis_elf::{SymbolKind, classify as elf};
use oer_tools_analysis_function_identity::correspond::{
    Correspondence, Cost, Fingerprinted, Member, Names, Outcome as CorrespondenceOutcome, Policy,
    correlate,
};
use oer_tools_analysis_function_identity::fingerprint::Function;
use std::collections::BTreeMap;

/// One function's MMIO accesses in one build.
#[derive(Default)]
struct Accesses {
    analyzed: bool,
    blocked: bool,
    /// Some analysis of it is incomplete.
    incomplete: bool,
    accesses: Vec<MmioAccess>,
    unresolved: u64,
}

impl Accesses {
    fn state(&self) -> MmioFunctionState {
        match (self.blocked, self.analyzed) {
            (true, _) => MmioFunctionState::Blocked,
            (false, true) => MmioFunctionState::Analyzed,
            (false, false) => MmioFunctionState::Absent,
        }
    }

    /// Whether its analysis is complete.
    fn complete(&self) -> bool {
        self.state() == MmioFunctionState::Analyzed && !self.incomplete
    }

    /// Whether it has MMIO behavior, known or unknown: accesses, unresolved
    /// ones, or a blocked analysis.
    fn mmio(&self) -> bool {
        !self.accesses.is_empty() || self.unresolved != 0 || self.blocked
    }
}

/// The name a function keeps across builds: demangled, without crate
/// disambiguators or legacy hashes.
fn stable_name(name: Option<&[u8]>) -> String {
    let name = String::from_utf8_lossy(name.unwrap_or_default());
    format!("{:#}", rustc_demangle::demangle(&name))
}

/// Whether the `width` bytes at `address` overlap a window, as
/// `register-accesses` selects them.
fn in_ranges(address: u32, width: u8, ranges: &[ImageRegion]) -> bool {
    ranges.iter().any(|r| {
        u64::from(address) < r.end().unwrap_or(0)
            && u64::from(r.start) < u64::from(address) + u64::from(width)
    })
}

fn operation(fact: &FunctionRecord) -> Option<(MmioOperation, Option<u8>)> {
    match fact {
        FunctionRecord::MemoryAccess { access, width, .. } => Some((
            match access {
                MemoryKind::Load => MmioOperation::Load,
                MemoryKind::Store => MmioOperation::Store,
                MemoryKind::LoadReserved => MmioOperation::LoadReserved,
                MemoryKind::StoreConditional => MmioOperation::StoreConditional,
                MemoryKind::Atomic => MmioOperation::Atomic,
                MemoryKind::FloatLoad => MmioOperation::FloatLoad,
                MemoryKind::FloatStore => MmioOperation::FloatStore,
            },
            Some(*width),
        )),
        _ => None,
    }
}

/// The MMIO access of one observation, or `None` for one outside the
/// windows or unresolved (`unresolved` then counts one outside the stack).
fn access(
    observation: crate::registers::Candidate<'_>,
    stored: Option<Vec<StoredBits>>,
    reads: Option<ReadUses>,
    ranges: &[ImageRegion],
    symbols: &Symbols,
    unresolved: &mut u64,
) -> Option<MmioAccess> {
    let (operation, width) = operation(observation.fact)?;
    // The observations already overlap a window: the ranges select them.
    let location = match (observation.address, observation.indexed) {
        (Some(address), _) => MmioLocation::At { address },
        (None, Some(progression)) => MmioLocation::Indexed { progression },
        (None, None) => {
            // An access through the stack is never MMIO.
            let through_stack = matches!(
                observation.fact,
                FunctionRecord::MemoryAccess {
                    address: AbstractValue::EntryStack { .. },
                    ..
                }
            );
            if !through_stack {
                *unresolved += 1;
            }
            return None;
        }
    };
    let stored = stored
        .into_iter()
        .flatten()
        .map(|run| MmioStoredBits {
            low: run.low,
            width: run.width,
            source: match run.source {
                StoredBitsSource::Constant { value } => MmioStoredSource::Constant {
                    value,
                    symbol: symbols
                        .at(value)
                        .filter(|_| run.low == 0 && run.width == 32)
                        .map(|(name, offset)| MmioSymbolOffset {
                            name: name.to_owned(),
                            offset,
                        }),
                },
                StoredBitsSource::EntryRegister { register, low } => {
                    MmioStoredSource::EntryRegister { register, low }
                }
                StoredBitsSource::Load {
                    address,
                    width,
                    low,
                    same_word,
                } => MmioStoredSource::Load {
                    address: address.filter(|&address| in_ranges(address, width, ranges)),
                    width,
                    low,
                    same_word,
                },
                StoredBitsSource::Unknown => MmioStoredSource::Unknown,
            },
        })
        .collect();
    Some(MmioAccess {
        location,
        operation,
        width,
        mask: observation.mask,
        reads: reads
            .as_ref()
            .zip(width)
            .map(|(reads, width)| MmioReadUses::new(reads, width)),
        stored,
    })
}

/// The symbols one input of a build defines, by address: what a stored
/// address names across builds.
#[derive(Default)]
struct Symbols(Vec<(u64, u64, String)>);

impl Symbols {
    /// Sort the symbols by address, charging the comparisons to `c`.
    fn sort(&mut self, c: &mut dyn RunControl) -> Result<()> {
        charge_sort(self.0.len(), c)?;
        self.0.sort_unstable();
        Ok(())
    }

    /// The symbol `address` lies in, and the offset into it.
    fn at(&self, address: u32) -> Option<(&str, u32)> {
        let address = u64::from(address);
        let after = self.0.partition_point(|&(start, _, _)| start <= address);
        let (start, end, name) = self.0[..after].last()?;
        (address < *end).then(|| (name.as_str(), (address - start) as u32))
    }
}

/// The sized symbols each static executable among `inputs` defines; none
/// for a relocatable input, whose addresses are relocations, not words.
fn symbols<'m>(
    inputs: &[Executable],
    memory: &'m WorkingMemory,
    control: &mut dyn RunControl,
    admitted: &mut Vec<MemoryReservation<'m>>,
) -> Result<Vec<Symbols>> {
    let mut out = Vec::new();
    for input in inputs {
        let inventory = crate::captured::inventory(input, memory, control)?;
        let mut symbols = Symbols::default();
        for object in &inventory.objects {
            let Some(elf) = object
                .elf
                .as_ref()
                .filter(|elf| elf::object_kind(elf.object_type) == elf::ObjectKind::Executable)
            else {
                continue;
            };
            for symbol in &elf.symbols {
                control.checkpoint(1)?;
                // A defined function or data object with a size.
                if symbol.size == 0
                    || !elf::symbol_section(symbol.raw_section, symbol.extended_section)
                        .is_defined()
                    || !matches!(
                        SymbolKind::of_type(symbol.symbol_type),
                        SymbolKind::Data | SymbolKind::Text
                    )
                {
                    continue;
                }
                let name = stable_name(symbol.name.as_deref());
                admit(
                    memory,
                    admitted,
                    name.len() + size_of::<(u64, u64, String)>(),
                    control,
                )?;
                symbols
                    .0
                    .push((symbol.value, symbol.value + symbol.size, name));
            }
        }
        symbols.sort(control)?;
        out.push(symbols);
    }
    Ok(out)
}

/// One function of a build: its place and what the build knows of it.
struct Found {
    function: MmioFunction,
    accesses: Accesses,
}

/// A function of a build with its fingerprint: what the correspondence
/// pairs, and what its answers refer to.
struct Identified {
    found: Found,
    fingerprint: Function,
}

impl Fingerprinted for Identified {
    fn fingerprint(&self) -> &Function {
        &self.fingerprint
    }
}

/// What one build knows of its functions.
struct Collected {
    /// Every function with its fingerprint.
    functions: Vec<Identified>,
    /// How many functions the build blocks.
    blocked: u64,
    /// Why code was not analyzed.
    gaps: Vec<MmioGap>,
    limited: AnalysisLimited,
}

/// The fingerprint of every sized function the static symbol tables of a
/// build define, by input, object and symbol index.
#[derive(Default)]
struct Identities {
    fingerprints: BTreeMap<(u64, ObjectId, u64), Function>,
}

/// The bytes a fingerprint holds.
fn fingerprint_bytes(function: &Function) -> usize {
    [
        size_of::<Function>(),
        function.member.len(),
        function.name.len(),
        function.code.len(),
        function.named.len(),
        function.tokens.len().saturating_mul(size_of::<u64>()),
    ]
    .into_iter()
    .chain(
        function
            .calls
            .iter()
            .map(|call| call.len().saturating_add(size_of::<String>())),
    )
    .fold(0, usize::saturating_add)
}

/// The identities of every object of `inputs`: a member's bytes are read
/// once, under `memory`, to fingerprint its functions. A member that holds
/// no bytes or no ELF has no fingerprint; the analysis reports its gap.
fn identities<'m>(
    inputs: &[Executable],
    memory: &'m WorkingMemory,
    control: &mut dyn RunControl,
    admitted: &mut Vec<MemoryReservation<'m>>,
) -> Result<Identities> {
    let mut identities = Identities::default();
    for (input, executable) in inputs.iter().enumerate() {
        let input = u64::try_from(input)
            .map_err(|_| Error::new(ErrorCode::ResourceLimited, "too many inputs"))?;
        crate::captured::visit_members(executable, memory, control, &mut |member, c| {
            let name = String::from_utf8_lossy(member.name.unwrap_or_default());
            let Ok(source) = member.bytes else {
                return Ok(());
            };
            let length = usize::try_from(source.len())
                .map_err(|_| Error::new(ErrorCode::ResourceLimited, "member size overflow"))?;
            // The copy is released when the member's functions are read.
            let _copy = memory.reserve(source.len(), c.position())?;
            let mut bytes = vec![0; length];
            source.read_at(0, &mut bytes, c)?;
            let Ok(object) = oer_tools_analysis_elf::Elf::parse(&bytes) else {
                return Ok(());
            };
            let codes = object.every_code(&name).map_err(|error| {
                Error::new(
                    ErrorCode::Incompatible,
                    format!("input {input} member {name:?}: functions unreadable: {error}"),
                )
            })?;
            for code in &codes {
                c.checkpoint(u64::try_from(code.bytes.len()).unwrap_or(u64::MAX))?;
                let function = Function::of(code);
                admit(memory, admitted, fingerprint_bytes(&function), c)?;
                let symbol = u64::try_from(code.symbol)
                    .map_err(|_| Error::new(ErrorCode::Integrity, "symbol index overflow"))?;
                identities
                    .fingerprints
                    .insert((input, member.id.clone(), symbol), function);
            }
            Ok(())
        })?;
    }
    Ok(identities)
}

/// The entry of `function`, defined in the archive member named `member`,
/// among `functions`, made at its first visit.
fn found<'f, 'm>(
    functions: &'f mut BTreeMap<(u64, SymbolId), Found>,
    member: Option<&[u8]>,
    function: &LibraryFunction,
    memory: &'m WorkingMemory,
    admitted: &mut Vec<MemoryReservation<'m>>,
    c: &mut dyn RunControl,
) -> Result<&'f mut Found> {
    use std::collections::btree_map::Entry;
    match functions.entry((function.input, function.symbol.clone())) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(entry) => {
            let name =
                String::from_utf8_lossy(function.name.as_deref().unwrap_or_default()).into_owned();
            let member = String::from_utf8_lossy(member.unwrap_or_default()).into_owned();
            admit(
                memory,
                admitted,
                name.len()
                    .saturating_add(member.len())
                    .saturating_add(size_of::<Found>()),
                c,
            )?;
            Ok(entry.insert(Found {
                function: MmioFunction {
                    input: function.input,
                    member,
                    symbol: function.symbol.clone(),
                    name,
                },
                accesses: Accesses::default(),
            }))
        }
    }
}

/// What one build knows of every function, by place, how many it blocks
/// and why code was not analyzed. A build with no analyzed function is an
/// error: nothing of its behavior is known.
#[allow(clippy::too_many_arguments)]
fn collect<'m>(
    build: &str,
    inputs: &[Executable],
    assumptions: crate::library::Assumptions<'_>,
    ranges: &[ImageRegion],
    decoder: &dyn FunctionSemantics,
    memory: &'m WorkingMemory,
    control: &mut dyn RunControl,
    admitted: &mut Vec<MemoryReservation<'m>>,
) -> Result<Collected> {
    let symbols = symbols(inputs, memory, control, admitted)?;
    let mut identities = identities(inputs, memory, control, admitted)?;
    let callees = crate::registers::Callees::capture(inputs, memory, control)?;
    // Every function the analysis visits, by input and symbol.
    let mut functions: BTreeMap<(u64, SymbolId), Found> = BTreeMap::new();
    let mut blocked = 0;
    let mut gaps = Vec::new();
    let mut limited = AnalysisLimited::default();
    crate::library::analyze_library(
        inputs,
        assumptions,
        decoder,
        memory,
        control,
        &mut |outcome, c| match outcome {
            crate::library::LibraryOutcome::Analyzed(analyzed) => {
                let mut function_limits = analyzed.limits.clone();
                let entry = &mut found(
                    &mut functions,
                    analyzed.member,
                    analyzed.function,
                    memory,
                    admitted,
                    c,
                )?
                .accesses;
                entry.analyzed = true;
                entry.incomplete |= !analyzed.complete();
                c.phase(RunPhase::AnalyzeValues)?;
                let facts = oer_tools_analysis_blobray_analysis::navigation::Facts::new(
                    analyzed.records,
                    memory,
                    c,
                )?;
                let mut flow = crate::registers::ReadObservations::new(
                    &facts,
                    memory,
                    decoder,
                    ranges,
                    assumptions.abi,
                    &callees,
                    analyzed.function,
                    analyzed.summaries,
                    &[],
                    assumptions.symbolic_stores,
                );
                crate::registers::observe(
                    analyzed.records,
                    &facts,
                    memory,
                    ranges,
                    c,
                    &mut |mut o, c| {
                        // Unlocated candidates only contribute to the unresolved
                        // count. Their provenance never enters a comparison.
                        let stored = if o.address.is_some() || o.indexed.is_some() {
                            flow.stored(&o, c)?
                        } else {
                            None
                        };
                        let reads = if o.address.is_some() || o.indexed.is_some() {
                            flow.reads(o.fact, c)?
                        } else {
                            None
                        };
                        if let FunctionRecord::MemoryAccess { width, .. } = o.fact {
                            o.mask = o.mask.or_else(|| {
                                stored.as_deref().and_then(|stored| {
                                    oer_tools_analysis_blobray_analysis::registers::write_mask(
                                        *width, stored,
                                    )
                                })
                            });
                        }
                        let input = &symbols[analyzed.function.input as usize];
                        if let Some(access) =
                            access(o, stored, reads, ranges, input, &mut entry.unresolved)
                        {
                            admit(memory, admitted, access_bytes(&access), c)?;
                            entry.accesses.push(access);
                        }
                        Ok(())
                    },
                )?;
                for exhausted in flow.local_budget_exhaustion() {
                    if exhausted {
                        function_limits.event(LimitReason::LocalBudget(LocalBudgetScope::ReadFlow));
                    }
                }
                limited.function(&function_limits);
                Ok(())
            }
            crate::library::LibraryOutcome::Blocked {
                function, member, ..
            } => {
                blocked += 1;
                found(&mut functions, member, function, memory, admitted, c)?
                    .accesses
                    .blocked = true;
                Ok(())
            }
            crate::library::LibraryOutcome::Gap {
                input,
                object,
                reason,
            } => {
                admit(memory, admitted, reason.len() + size_of::<MmioGap>(), c)?;
                gaps.push(MmioGap {
                    input,
                    object: object.cloned(),
                    reason: reason.to_owned(),
                });
                Ok(())
            }
        },
    )?;
    if !functions
        .values()
        .any(|function| function.accesses.analyzed)
    {
        let why = match (gaps.first(), blocked) {
            (Some(gap), _) => gap.reason.clone(),
            (None, 0) => "it defines none".to_owned(),
            (None, blocked) => format!("its {blocked} functions are blocked"),
        };
        return Err(Error::new(
            ErrorCode::InvalidRequest,
            format!("the {build} build has no analyzed function: {why}"),
        ));
    }
    // Every function with its fingerprint. A blocked function the static
    // symbol table does not size has no body: it pairs by its name or the
    // call graph alone. An analyzed one always has its fingerprint.
    let mut identified = Vec::with_capacity(functions.len());
    for ((input, symbol), found) in functions {
        control.checkpoint(1)?;
        let fingerprint = match symbol.table {
            SymbolTableKind::Static => {
                identities
                    .fingerprints
                    .remove(&(input, symbol.object.clone(), symbol.index))
            }
            SymbolTableKind::Dynamic => None,
        };
        let fingerprint = match (fingerprint, found.accesses.analyzed) {
            (Some(fingerprint), _) => fingerprint,
            (None, false) => Function::of(&oer_tools_analysis_elf::Code {
                member: found.function.member.clone(),
                symbol: usize::try_from(symbol.index).unwrap_or(usize::MAX),
                name: &found.function.name,
                bytes: &[],
                sites: Vec::new(),
            }),
            (None, true) => {
                return Err(Error::new(
                    ErrorCode::Incompatible,
                    format!(
                        "the {build} build's function {:?} of input {input} member {:?} is \
                         analyzed but has no sized static symbol to fingerprint",
                        found.function.name, found.function.member
                    ),
                ));
            }
        };
        identified.push(Identified { found, fingerprint });
    }
    Ok(Collected {
        functions: identified,
        blocked,
        gaps,
        limited,
    })
}

/// The bytes one access holds: itself, its stored runs and the names of
/// the symbols they store.
fn access_bytes(access: &MmioAccess) -> usize {
    size_of::<MmioAccess>()
        + access.stored.len() * size_of::<MmioStoredBits>()
        + access
            .stored
            .iter()
            .map(|run| match &run.source {
                MmioStoredSource::Constant {
                    symbol: Some(symbol),
                    ..
                } => symbol.name.len(),
                _ => 0,
            })
            .sum::<usize>()
}

/// Charge sorting `count` items: about `count · log2 count` comparisons.
fn charge_sort(count: usize, c: &mut dyn RunControl) -> Result<()> {
    let log = usize::BITS - count.max(1).leading_zeros();
    c.checkpoint((count as u64).saturating_mul(u64::from(log)))
}

fn admit<'m>(
    memory: &'m WorkingMemory,
    admitted: &mut Vec<MemoryReservation<'m>>,
    bytes: usize,
    c: &mut dyn RunControl,
) -> Result<()> {
    c.checkpoint(1)?;
    admitted.push(memory.reserve(bytes as u64, c.position())?);
    Ok(())
}

/// `access` with every stored constant reduced by `reduce`.
fn keyed(
    access: &MmioAccess,
    reduce: impl Fn(u32, &Option<MmioSymbolOffset>) -> MmioStoredSource,
) -> MmioAccess {
    MmioAccess {
        stored: access
            .stored
            .iter()
            .map(|run| MmioStoredBits {
                source: match &run.source {
                    MmioStoredSource::Constant { value, symbol } => reduce(*value, symbol),
                    source => source.clone(),
                },
                ..run.clone()
            })
            .collect(),
        ..access.clone()
    }
}

/// Mark the unmatched accesses of `old` and `new` that equal ones of the
/// other side under `key`, as multisets.
/// The keys of each side's unmatched accesses, which it builds, admits in
/// `memory` and charges to `c`, are released when it returns.
fn pair(
    old: &[MmioAccess],
    new: &[MmioAccess],
    matched: &mut [Vec<bool>; 2],
    key: &dyn Fn(&MmioAccess) -> MmioAccess,
    memory: &WorkingMemory,
    c: &mut dyn RunControl,
) -> Result<()> {
    let mut keys = Vec::new();
    let mut open = |accesses: &[MmioAccess],
                    done: &[bool],
                    c: &mut dyn RunControl|
     -> Result<Vec<(MmioAccess, usize)>> {
        let open = done.iter().filter(|done| !**done).count();
        let bytes = open * size_of::<(MmioAccess, usize)>()
            + accesses
                .iter()
                .zip(done)
                .filter(|(_, done)| !**done)
                .map(|(access, _)| access_bytes(access))
                .sum::<usize>();
        admit(memory, &mut keys, bytes, c)?;
        let mut pending = Vec::with_capacity(open);
        for (i, access) in accesses.iter().enumerate() {
            if !done[i] {
                c.checkpoint(1)?;
                pending.push((key(access), i));
            }
        }
        charge_sort(pending.len(), c)?;
        pending.sort_unstable();
        Ok(pending)
    };
    let before = open(old, &matched[0], c)?;
    let after = open(new, &matched[1], c)?;
    let mut j = 0;
    for (access, i) in &before {
        c.checkpoint(1)?;
        while j < after.len() && after[j].0 < *access {
            j += 1;
        }
        if j < after.len() && after[j].0 == *access {
            matched[0][*i] = true;
            matched[1][after[j].1] = true;
            j += 1;
        }
    }
    Ok(())
}

/// The accesses `old` has and `new` lacks, and those `new` has and `old`
/// lacks, as multisets. Identical accesses match first; of the rest, a
/// stored whole word in the same symbol at the same offset matches (the
/// object moved between the builds), then the same stored value whatever
/// symbol it lands in. Matching by symbol before value keeps a value that
/// one moved object took over from another from stealing either's pair.
/// What it returns is admitted in `admitted`.
fn unmatched<'m>(
    old: &[MmioAccess],
    new: &[MmioAccess],
    memory: &'m WorkingMemory,
    admitted: &mut Vec<MemoryReservation<'m>>,
    c: &mut dyn RunControl,
) -> Result<(Vec<MmioAccess>, Vec<MmioAccess>)> {
    let _matched = memory.reserve((old.len() + new.len()) as u64, c.position())?;
    let mut matched = [vec![false; old.len()], vec![false; new.len()]];
    pair(old, new, &mut matched, &|access| access.clone(), memory, c)?;
    let by_symbol = |access: &MmioAccess| {
        keyed(access, |value, symbol| MmioStoredSource::Constant {
            value: if symbol.is_some() { 0 } else { value },
            symbol: symbol.clone(),
        })
    };
    pair(old, new, &mut matched, &by_symbol, memory, c)?;
    let by_value = |access: &MmioAccess| {
        keyed(access, |value, _| MmioStoredSource::Constant {
            value,
            symbol: None,
        })
    };
    pair(old, new, &mut matched, &by_value, memory, c)?;
    let mut rest = |accesses: &[MmioAccess],
                    done: &[bool],
                    c: &mut dyn RunControl|
     -> Result<Vec<MmioAccess>> {
        let mut out = Vec::new();
        for (access, _) in accesses.iter().zip(done).filter(|(_, done)| !**done) {
            admit(memory, admitted, access_bytes(access), c)?;
            out.push(access.clone());
        }
        Ok(out)
    };
    Ok((rest(old, &matched[0], c)?, rest(new, &matched[1], c)?))
}

/// What the accesses of one function in each build show: a difference, a
/// sameness not shown, or nothing. A build without the function holds no
/// accesses.
enum Outcome {
    Changed {
        state: [MmioFunctionState; 2],
        complete: [bool; 2],
        removed: Vec<MmioAccess>,
        added: Vec<MmioAccess>,
        unresolved: [u64; 2],
    },
    Uncertain {
        state: [MmioFunctionState; 2],
        complete: [bool; 2],
    },
    Same,
}

/// The outcome of `old` against `new`; what it returns is admitted in
/// `admitted`.
fn outcome<'m>(
    old: &Accesses,
    new: &Accesses,
    memory: &'m WorkingMemory,
    admitted: &mut Vec<MemoryReservation<'m>>,
    control: &mut dyn RunControl,
) -> Result<Outcome> {
    control.checkpoint(1)?;
    let state = [old.state(), new.state()];
    // A blocked function's accesses are unknown: only its state compares.
    let compared = !state.contains(&MmioFunctionState::Blocked);
    let (removed, added) = if compared {
        unmatched(&old.accesses, &new.accesses, memory, admitted, control)?
    } else {
        (Vec::new(), Vec::new())
    };
    // A function with no MMIO accesses in either build has no MMIO
    // behavior to differ, however its presence differs.
    let mmio = !old.accesses.is_empty()
        || !new.accesses.is_empty()
        || old.unresolved != 0
        || new.unresolved != 0;
    let changed = !removed.is_empty()
        || !added.is_empty()
        || old.unresolved != new.unresolved
        || (state[0] != state[1] && (mmio || !compared));
    let complete = [old.complete(), new.complete()];
    if changed {
        return Ok(Outcome::Changed {
            state,
            complete,
            removed,
            added,
            unresolved: [old.unresolved, new.unresolved],
        });
    }
    let defined = !state.contains(&MmioFunctionState::Absent);
    Ok(
        if defined && (!compared || old.incomplete || new.incomplete) {
            Outcome::Uncertain { state, complete }
        } else {
            Outcome::Same
        },
    )
}

/// The bytes one entry of a map or set of the correspondence holds beside
/// its key and value: the tree's node share or the hash table's control
/// byte and spare capacity, rounded up.
const TABLE_ENTRY: usize = 48;

/// The bytes the correspondence of `functions` holds while it runs, per
/// function:
///
/// - its name and code as the candidate keys (a copy of each), its
///   demangled name in the demangled step's table and in the candidate keys
///   (a copy each), the three keys' entries and the list of places under
///   each;
/// - per token, its shingle and its count, each in a hash table: a word and
///   a pair of words with their tables' entries;
/// - per call, the relation in both directions of the call tables;
/// - its place in each of the tables that key or hold it: the unique
///   names, the unique names in their members, the pairs, the paired
///   places, the best scores in both directions and the neighbourhood's
///   three tables, each an entry of a place and a pair at most.
///
/// The candidate sets and the answers are admitted by the correspondence
/// itself as they grow (`Cost::Bytes`).
fn correspondence_bytes(functions: &[Identified]) -> usize {
    const PLACES: usize = 9;
    let entry = |held: usize| held.saturating_add(TABLE_ENTRY);
    functions
        .iter()
        .map(|Identified { fingerprint, .. }| fingerprint)
        .map(|function| {
            let names = function
                .name
                .len()
                .saturating_mul(3)
                .saturating_add(function.code.len())
                .saturating_add(entry(size_of::<(u8, String, Vec<usize>)>()).saturating_mul(3));
            let tokens = function.tokens.len().saturating_mul(
                entry(size_of::<u64>()).saturating_add(entry(size_of::<(u64, usize)>())),
            );
            let calls = function
                .calls
                .len()
                .saturating_mul(entry(size_of::<[usize; 2]>()).saturating_mul(2));
            let places = entry(size_of::<[usize; 6]>()).saturating_mul(PLACES);
            [names, tokens, calls, places]
                .into_iter()
                .fold(0, usize::saturating_add)
        })
        .fold(0, usize::saturating_add)
}

/// The correspondence of the two builds' functions, with the reservation
/// of what it holds once it returns: the candidate sets and the answers it
/// admits as they grow. Its tables are admitted only while it runs.
fn correspond<'f, 'm>(
    before: &'f [Identified],
    after: &'f [Identified],
    memory: &'m WorkingMemory,
    control: &mut dyn RunControl,
) -> Result<(Correspondence<'f, Identified>, MemoryReservation<'m>)> {
    let mut answers = memory.reserve(0, control.position())?;
    let _running = memory.reserve(
        correspondence_bytes(before).saturating_add(correspondence_bytes(after)) as u64,
        control.position(),
    )?;
    let correspondence = correlate(
        before,
        after,
        Names::SymbolsThenDemangled,
        Policy::default(),
        &mut |cost| match cost {
            Cost::Units(units) => control.checkpoint(units),
            Cost::Bytes(bytes) => answers.grow(bytes, control.position()),
        },
    )?;
    Ok((correspondence, answers))
}

/// The functions of `candidates`.
fn candidates(candidates: &[Member<'_, Identified>]) -> Vec<MmioFunction> {
    candidates
        .iter()
        .map(|candidate| candidate.function().found.function.clone())
        .collect()
}

/// The entries of one list with the demangled names they are ordered by,
/// sorted.
fn ordered<T>(mut entries: Vec<(String, T)>, control: &mut dyn RunControl) -> Result<Vec<T>> {
    charge_sort(entries.len(), control)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries.into_iter().map(|(_, entry)| entry).collect())
}

/// The demangled name of `function`, without crate disambiguators or
/// legacy hashes.
pub fn displayed(function: &MmioFunction) -> String {
    stable_name(Some(function.name.as_bytes()))
}

/// Compare the MMIO behavior of the builds `old` and `new` inside `ranges`.
/// Each build is analyzed as `register-accesses` analyzes it; its functions
/// are told apart by their places, and paired across builds by the
/// correspondence of their names and fingerprints.
#[allow(clippy::too_many_arguments)]
pub fn mmio_diff(
    old: &[Executable],
    new: &[Executable],
    assumptions: crate::library::Assumptions<'_>,
    ranges: &[ImageRegion],
    decoder: &dyn FunctionSemantics,
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
) -> Result<(MmioDiff, AnalysisLimited)> {
    crate::registers::validate_ranges(ranges)?;
    if ranges.is_empty() {
        return Err(Error::new(
            ErrorCode::InvalidRequest,
            "an MMIO comparison requires at least one address window",
        ));
    }
    let mut admitted = Vec::new();
    let Collected {
        functions: mut before,
        blocked: blocked_before,
        gaps: gaps_before,
        mut limited,
    } = collect(
        "old",
        old,
        assumptions,
        ranges,
        decoder,
        memory,
        control,
        &mut admitted,
    )?;
    let Collected {
        functions: mut after,
        blocked: blocked_after,
        gaps: gaps_after,
        limited: after_limits,
    } = collect(
        "new",
        new,
        assumptions,
        ranges,
        decoder,
        memory,
        control,
        &mut admitted,
    )?;
    limited.merge(&after_limits);
    for Identified { found, .. } in before.iter_mut().chain(after.iter_mut()) {
        charge_sort(found.accesses.accesses.len(), control)?;
        found.accesses.accesses.sort_unstable();
    }
    let with_accesses = |functions: &[Identified]| {
        functions
            .iter()
            .filter(|f| !f.found.accesses.accesses.is_empty())
            .count() as u64
    };
    let functions = [with_accesses(&before), with_accesses(&after)];
    let (correspondence, answers) = correspond(&before, &after, memory, control)?;
    admitted.push(answers);
    let absent = Accesses::default();
    let mut changes = Vec::new();
    let mut uncertain = Vec::new();
    let mut ambiguous = Vec::new();
    // Every pair, in the order of its new function.
    let pairs = correspondence
        .right()
        .iter()
        .filter_map(|answer| match &answer.outcome {
            CorrespondenceOutcome::Paired(pair) => Some((answer, pair)),
            CorrespondenceOutcome::Unpaired { .. } => None,
        });
    for (answer, pair) in pairs {
        let (old, new) = (
            &pair.counterpart.function().found,
            &answer.function.function().found,
        );
        let counterparts = || MmioCounterparts::Pair {
            old: old.function.clone(),
            new: new.function.clone(),
            evidence: pair.evidence,
        };
        let name = displayed(&old.function);
        match outcome(&old.accesses, &new.accesses, memory, &mut admitted, control)? {
            Outcome::Changed {
                state,
                complete,
                removed,
                added,
                unresolved,
            } => {
                admit(
                    memory,
                    &mut admitted,
                    size_of::<MmioFunctionChange>(),
                    control,
                )?;
                changes.push((
                    name,
                    MmioFunctionChange {
                        counterparts: counterparts(),
                        state,
                        complete,
                        removed,
                        added,
                        unresolved,
                    },
                ));
            }
            Outcome::Uncertain { state, complete } => {
                admit(
                    memory,
                    &mut admitted,
                    size_of::<MmioUncertainFunction>(),
                    control,
                )?;
                uncertain.push((
                    name,
                    MmioUncertainFunction {
                        old: old.function.clone(),
                        new: new.function.clone(),
                        evidence: pair.evidence,
                        state,
                        complete,
                    },
                ));
            }
            Outcome::Same => {}
        }
    }
    // A function of one build alone: all its accesses removed or added. One
    // with candidates is compared with none of them.
    let sides = [
        (MmioBuild::Old, correspondence.left()),
        (MmioBuild::New, correspondence.right()),
    ];
    for (build, answers) in sides {
        let unpaired = answers.iter().filter_map(|answer| match &answer.outcome {
            CorrespondenceOutcome::Paired(_) => None,
            CorrespondenceOutcome::Unpaired { candidates } => Some((answer, candidates)),
        });
        for (answer, function_candidates) in unpaired {
            let found = &answer.function.function().found;
            if function_candidates.is_empty() {
                let (old, new) = match build {
                    MmioBuild::Old => (&found.accesses, &absent),
                    MmioBuild::New => (&absent, &found.accesses),
                };
                let Outcome::Changed {
                    state,
                    complete,
                    removed,
                    added,
                    unresolved,
                } = outcome(old, new, memory, &mut admitted, control)?
                else {
                    continue;
                };
                let counterparts = match build {
                    MmioBuild::Old => MmioCounterparts::Old {
                        function: found.function.clone(),
                    },
                    MmioBuild::New => MmioCounterparts::New {
                        function: found.function.clone(),
                    },
                };
                admit(
                    memory,
                    &mut admitted,
                    size_of::<MmioFunctionChange>(),
                    control,
                )?;
                changes.push((
                    displayed(&found.function),
                    MmioFunctionChange {
                        counterparts,
                        state,
                        complete,
                        removed,
                        added,
                        unresolved,
                    },
                ));
                continue;
            }
            control.checkpoint(1)?;
            let shown = found.accesses.mmio()
                || function_candidates
                    .iter()
                    .any(|candidate| candidate.function().found.accesses.mmio());
            if !shown {
                continue;
            }
            admit(
                memory,
                &mut admitted,
                found
                    .accesses
                    .accesses
                    .iter()
                    .map(access_bytes)
                    .fold(size_of::<MmioAmbiguousFunction>(), usize::saturating_add)
                    .saturating_add(
                        function_candidates
                            .len()
                            .saturating_mul(size_of::<MmioFunction>()),
                    ),
                control,
            )?;
            ambiguous.push((
                displayed(&found.function),
                MmioAmbiguousFunction {
                    function: found.function.clone(),
                    build,
                    state: found.accesses.state(),
                    complete: found.accesses.complete(),
                    accesses: found.accesses.accesses.clone(),
                    unresolved: found.accesses.unresolved,
                    candidates: candidates(function_candidates),
                },
            ));
        }
    }
    admit(memory, &mut admitted, size_of_val(ranges), control)?;
    Ok((
        MmioDiff {
            ranges: ranges.to_vec(),
            functions,
            changes: ordered(changes, control)?,
            uncertain: ordered(uncertain, control)?,
            ambiguous: ordered(ambiguous, control)?,
            blocked: [blocked_before, blocked_after],
            gaps: [gaps_before, gaps_after],
        },
        limited,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_analysis_function_identity::correspond::Evidence;

    /// A store of `value` to `address`.
    fn store(address: u32, value: u32) -> MmioAccess {
        MmioAccess {
            location: MmioLocation::At { address },
            operation: MmioOperation::Store,
            width: Some(4),
            mask: None,
            reads: None,
            stored: vec![MmioStoredBits {
                low: 0,
                width: 32,
                source: MmioStoredSource::Constant {
                    value,
                    symbol: None,
                },
            }],
        }
    }

    struct Units(u64);
    impl RunControl for Units {
        fn checkpoint(&mut self, units: u64) -> Result<()> {
            self.0 = self
                .0
                .checked_sub(units)
                .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "work units exhausted"))?;
            Ok(())
        }
    }

    #[test]
    fn sorting_the_symbol_table_is_charged_by_its_comparisons() {
        let table = || {
            Symbols(
                (0..1024u64)
                    .rev()
                    .map(|i| (4 * i, 4 * i + 4, format!("s{i}")))
                    .collect(),
            )
        };
        // One unit per symbol does not cover sorting 1024 of them.
        let error = table().sort(&mut Units(1024)).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
        let mut symbols = table();
        symbols.sort(&mut Units(1024 * 11)).unwrap();
        assert_eq!(symbols.at(8), Some(("s2", 0)));
    }

    #[test]
    fn the_comparison_admits_its_keys_and_charges_their_sort() {
        // Disjoint sides: every key is built, sorted and left unmatched.
        let old: Vec<_> = (0..512).map(|i| store(0x2000_0000 + 4 * i, 0)).collect();
        let new: Vec<_> = (0..512).map(|i| store(0x2000_0000 + 4 * i, 1)).collect();
        let compare = |memory: &WorkingMemory, control: &mut dyn RunControl| {
            let mut admitted = Vec::new();
            unmatched(&old, &new, memory, &mut admitted, control)
                .map(|(removed, added)| (removed.len(), added.len(), admitted.len()))
        };
        let memory = WorkingMemory::new(1 << 30).unwrap();
        let (removed, added, admitted) = compare(&memory, &mut || Ok(())).unwrap();
        assert_eq!((removed, added), (512, 512));
        assert_eq!(admitted, 1024, "each returned access is admitted");
        let needed = memory.peak();
        assert!(needed >= 1024 * size_of::<MmioAccess>() as u64);
        // Less memory than the keys and results need fails inside the
        // comparison.
        let error = compare(&WorkingMemory::new(needed - 1).unwrap(), &mut || Ok(())).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
        // Sorting the keys is charged: the units that cover building and
        // walking every key (three passes of 1024 keys and 512 steps, and
        // 1024 results) do not cover sorting them.
        let error = compare(&memory, &mut Units(6000)).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    }

    const RET: u32 = 0x0000_8067;

    /// `lui a5, 0x20000; li a4, value; sw a4, offset(a5)` for each
    /// `(offset, value)`, then `ret`: whole-word stores into the window.
    fn stores(words: &[(u32, u32)]) -> Vec<u32> {
        let mut code = vec![0x2000_07b7];
        for (offset, value) in words {
            code.push((value << 20) | 0x0000_0713);
            code.push(0x00e7_a023 | ((offset & 0x1f) << 7) | ((offset >> 5) << 25));
        }
        code.push(RET);
        code
    }

    /// A relocatable object of the functions `(name, scope, code)`; an empty
    /// name is an unnamed function symbol.
    fn object(functions: &[(&str, object::SymbolScope, Vec<u32>)]) -> Vec<u8> {
        use object::write::{Object, Symbol, SymbolSection};
        let mut object = Object::new(
            object::BinaryFormat::Elf,
            object::Architecture::Riscv32,
            object::Endianness::Little,
        );
        let text = object.add_section(Vec::new(), b".text".to_vec(), object::SectionKind::Text);
        for (name, scope, code) in functions {
            let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
            let offset = object.append_section_data(text, &bytes, 4);
            object.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value: offset,
                size: bytes.len() as u64,
                kind: object::SymbolKind::Text,
                scope: *scope,
                weak: false,
                section: SymbolSection::Section(text),
                flags: object::SymbolFlags::None,
            });
        }
        object.write().unwrap()
    }

    /// A GNU `ar` archive of `members`.
    fn archive(members: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut archive = b"!<arch>\n".to_vec();
        for (name, data) in members {
            let header = format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                format!("{name}/"),
                0,
                0,
                0,
                644,
                data.len()
            );
            archive.extend_from_slice(header.as_bytes());
            archive.extend_from_slice(data);
            if data.len() % 2 == 1 {
                archive.push(b'\n');
            }
        }
        archive
    }

    /// The comparison of `old` with `new` inside the first page of the
    /// window at `0x2000_0000`.
    fn diff(old: Vec<u8>, new: Vec<u8>) -> MmioDiff {
        attempt(old, new, false).unwrap()
    }

    /// The comparison of `old` with `new`, with or without call summaries,
    /// or its error.
    fn attempt(old: Vec<u8>, new: Vec<u8>, call_summaries: bool) -> Result<MmioDiff> {
        let memory = WorkingMemory::new(1 << 30)?;
        mmio_diff(
            &[Executable::new(old)],
            &[Executable::new(new)],
            crate::library::Assumptions {
                abi: Some(oer_tools_analysis_riscv_model::CallAbi::RiscvInteger),
                call_summaries,
                ..crate::library::Assumptions::default()
            },
            &[ImageRegion {
                start: 0x2000_0000,
                length: 0x1000,
            }],
            &oer_tools_analysis_riscv_lift::RiscvDecoder,
            &memory,
            &mut || Ok(()),
        )
        .map(|(diff, ..)| diff)
    }

    /// The member and name of a function.
    fn place(function: &MmioFunction) -> (&str, &str) {
        (function.member.as_str(), function.name.as_str())
    }

    /// The old and new member and name of a change's counterparts, and how
    /// they were paired.
    fn counterparts(change: &MmioFunctionChange) -> ((&str, &str), (&str, &str), Evidence) {
        let MmioCounterparts::Pair { old, new, evidence } = &change.counterparts else {
            panic!("{change:?}");
        };
        (place(old), place(new), *evidence)
    }

    #[test]
    fn two_static_functions_of_one_name_stay_two_entries() {
        use object::SymbolScope::Compilation as Static;
        let idle = || ("idle", Static, vec![RET]);
        // Each member's own `init` writes its own word; the new build's
        // `a.o` writes both, and `b.o` keeps none. Each `init` pairs by its
        // member: `a.o`'s adds a word, `b.o`'s is gone, and neither is
        // merged into the other.
        let old = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 1)]))])),
            (
                "b.o",
                object(&[("init", Static, stores(&[(4, 2)])), idle()]),
            ),
        ]);
        let new = archive(&[
            (
                "a.o",
                object(&[("init", Static, stores(&[(0, 1), (4, 2)]))]),
            ),
            ("b.o", object(&[idle()])),
        ]);
        let merged = diff(old, new);
        let [paired, gone] = merged.changes.as_slice() else {
            panic!("{:?}", merged.changes);
        };
        assert_eq!(
            counterparts(paired),
            (("a.o", "init"), ("a.o", "init"), Evidence::SameMemberName)
        );
        assert_eq!((paired.removed.len(), paired.added.len()), (0, 1));
        let MmioCounterparts::Old { function } = &gone.counterparts else {
            panic!("{gone:?}");
        };
        assert_eq!(place(function), ("b.o", "init"));
        assert_eq!((gone.removed.len(), gone.added.len()), (1, 0));
        assert!(merged.ambiguous.is_empty(), "{:?}", merged.ambiguous);
        // One of the two changes its value: that one is the change, under
        // its own member, and the other is not merged into it.
        let old = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 1)]))])),
            ("b.o", object(&[("init", Static, stores(&[(4, 2)]))])),
        ]);
        let new = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 1)]))])),
            ("b.o", object(&[("init", Static, stores(&[(4, 3)]))])),
        ]);
        let changed = diff(old, new);
        let [change] = changed.changes.as_slice() else {
            panic!("{:?}", changed.changes);
        };
        let (old, new, _) = counterparts(change);
        assert_eq!((old, new), (("b.o", "init"), ("b.o", "init")));
        assert_eq!((change.removed.len(), change.added.len()), (1, 1));
        assert!(changed.ambiguous.is_empty(), "{:?}", changed.ambiguous);
    }

    #[test]
    fn an_unnamed_function_is_its_own_entry() {
        use object::SymbolScope::Compilation as Static;
        // Two unnamed functions, each writing its own word, become one that
        // writes both: none is merged into another.
        let old = object(&[
            ("", Static, stores(&[(0, 1)])),
            ("", Static, stores(&[(4, 2)])),
        ]);
        let new = object(&[("", Static, stores(&[(0, 1), (4, 2)]))]);
        let report = diff(old, new);
        let entries: Vec<_> = report
            .ambiguous
            .iter()
            .map(|entry| {
                (
                    entry.build,
                    entry.function.symbol.index,
                    entry.candidates.len(),
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                (MmioBuild::Old, 1, 1),
                (MmioBuild::Old, 2, 1),
                (MmioBuild::New, 1, 2)
            ]
        );
    }

    #[test]
    fn legacy_names_that_differ_by_their_hash_alone_stay_two_entries() {
        use object::SymbolScope::Compilation as Static;
        const FIRST: &str = "_ZN3foo4init17h0000000000000001E";
        const SECOND: &str = "_ZN3foo4init17h0000000000000002E";
        let old = object(&[
            (FIRST, Static, stores(&[(0, 1)])),
            (SECOND, Static, stores(&[(4, 2)])),
        ]);
        let new = object(&[
            (FIRST, Static, stores(&[(0, 3)])),
            (SECOND, Static, stores(&[(4, 4)])),
        ]);
        let report = diff(old, new);
        let pairs: Vec<_> = report.changes.iter().map(counterparts).collect();
        assert_eq!(
            pairs,
            [
                (("", FIRST), ("", FIRST), Evidence::SameName),
                (("", SECOND), ("", SECOND), Evidence::SameName),
            ]
        );
    }

    #[test]
    fn changes_of_one_displayed_name_follow_the_new_build() {
        use object::SymbolScope::Compilation as Static;
        const FIRST: &str = "_ZN3foo4init17h0000000000000001E";
        const SECOND: &str = "_ZN3foo4init17h0000000000000002E";
        // Both pair by their names; the new build holds them the other way
        // round, and both display as `foo::init`.
        let old = object(&[
            (FIRST, Static, stores(&[(0, 1)])),
            (SECOND, Static, stores(&[(4, 2)])),
        ]);
        let new = object(&[
            (SECOND, Static, stores(&[(4, 4)])),
            (FIRST, Static, stores(&[(0, 3)])),
        ]);
        let report = diff(old, new);
        let pairs: Vec<_> = report.changes.iter().map(counterparts).collect();
        assert_eq!(
            pairs,
            [
                (("", SECOND), ("", SECOND), Evidence::SameName),
                (("", FIRST), ("", FIRST), Evidence::SameName),
            ]
        );
    }

    #[test]
    fn statics_of_one_name_in_two_members_pair_by_member() {
        use object::SymbolScope::Compilation as Static;
        // Both `init`s change their value: each pairs by its member, and
        // they stay two changes.
        let old = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 1)]))])),
            ("b.o", object(&[("init", Static, stores(&[(4, 2)]))])),
        ]);
        let new = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 3)]))])),
            ("b.o", object(&[("init", Static, stores(&[(4, 5)]))])),
        ]);
        let report = diff(old, new);
        let pairs: Vec<_> = report.changes.iter().map(counterparts).collect();
        assert_eq!(
            pairs,
            [
                (("a.o", "init"), ("a.o", "init"), Evidence::SameMemberName),
                (("b.o", "init"), ("b.o", "init"), Evidence::SameMemberName),
            ]
        );
        for change in &report.changes {
            assert_eq!((change.removed.len(), change.added.len()), (1, 1));
        }
        assert!(report.ambiguous.is_empty(), "{:?}", report.ambiguous);
    }

    /// A function of `member` and `name`, one instruction per token, as
    /// the correspondence sees it.
    fn identified(member: &str, index: u64, name: &str, tokens: &[u32]) -> Identified {
        let bytes: Vec<u8> = tokens
            .iter()
            .flat_map(|token| ((token << 7) | 0x13).to_le_bytes())
            .collect();
        Identified {
            found: Found {
                function: MmioFunction {
                    input: 0,
                    member: member.to_owned(),
                    symbol: SymbolId {
                        object: ObjectId {
                            artifact: ArtifactId::of_bytes(member.as_bytes()),
                            location: ObjectLocation::Standalone,
                        },
                        table: SymbolTableKind::Static,
                        table_section: 1,
                        index,
                    },
                    name: name.to_owned(),
                },
                accesses: Accesses::default(),
            },
            fingerprint: Function::of(&oer_tools_analysis_elf::Code {
                member: member.into(),
                symbol: index as usize,
                name,
                bytes: &bytes,
                sites: vec![],
            }),
        }
    }

    /// A control that counts the units it is charged.
    struct Spent(u64);
    impl RunControl for Spent {
        fn checkpoint(&mut self, units: u64) -> Result<()> {
            self.0 = self.0.saturating_add(units);
            Ok(())
        }
    }

    #[test]
    fn the_correspondence_admits_its_candidate_sets_before_they_grow() {
        // Six old and six new functions all alike and tied: each lists the
        // six of the other build.
        let old: Vec<u32> = (1..=10).collect();
        let new: Vec<u32> = (1..=7).chain(50..53).collect();
        let before: Vec<_> = (0..6)
            .map(|n| identified("a.o", n, &format!("old{n}"), &old))
            .collect();
        let after: Vec<_> = (0..6)
            .map(|n| identified("a.o", n, &format!("new{n}"), &new))
            .collect();
        let attempt = |limit: u64| {
            let memory = WorkingMemory::new(limit).unwrap();
            let mut spent = Spent(0);
            let held =
                correspond(&before, &after, &memory, &mut spent).map(|(correspondence, held)| {
                    let listed = correspondence
                        .left()
                        .iter()
                        .map(|answer| match &answer.outcome {
                            CorrespondenceOutcome::Paired(_) => 0,
                            CorrespondenceOutcome::Unpaired { candidates } => candidates.len(),
                        })
                        .sum::<usize>();
                    (listed, held.bytes())
                });
            (held, memory.peak(), spent.0)
        };
        let (held, need, work) = attempt(1 << 30);
        let (listed, held) = held.unwrap();
        assert_eq!(listed, 36);
        // Each candidate an entry of a place in each direction's set.
        let entry = size_of::<[usize; 2]>() as u64 + 48;
        assert!(held >= 2 * 36 * entry, "{held}");
        let running = (correspondence_bytes(&before) + correspondence_bytes(&after)) as u64;
        assert_eq!(need, running + held);
        // Just below the need fails inside the correspondence.
        let (failed, ..) = attempt(need - 1);
        assert_eq!(failed.unwrap_err().code, ErrorCode::ResourceLimited);
        // Room for the tables alone fails at the first candidate set,
        // before the correspondence has done its work.
        let (failed, _, spent) = attempt(running);
        assert_eq!(failed.unwrap_err().code, ErrorCode::ResourceLimited);
        assert!(spent < work, "{spent} of {work}");
        // Enough succeeds.
        let (held, ..) = attempt(need);
        assert!(held.is_ok());
    }

    #[test]
    fn an_ambiguous_function_without_accesses_is_listed_where_one_candidate_has_some() {
        use object::SymbolScope::Compilation as Static;
        const NOP: u32 = 0x0000_0013;
        // The old `init` accesses nothing and is like neither new one; of
        // its two new namesakes, in other members, one stores a word, the
        // other accesses nothing either.
        let old = archive(&[(
            "c.o",
            object(&[("init", Static, vec![NOP, NOP, NOP, NOP, NOP, RET])]),
        )]);
        let new = archive(&[
            ("a.o", object(&[("init", Static, stores(&[(0, 1)]))])),
            ("b.o", object(&[("init", Static, vec![RET])])),
        ]);
        let report = diff(old, new);
        assert!(report.changes.is_empty(), "{:?}", report.changes);
        let ambiguous: Vec<_> = report
            .ambiguous
            .iter()
            .map(|entry| {
                let candidates: Vec<_> = entry.candidates.iter().map(place).collect();
                (entry.build, place(&entry.function), candidates)
            })
            .collect();
        assert_eq!(
            ambiguous,
            [
                (
                    MmioBuild::Old,
                    ("c.o", "init"),
                    vec![("a.o", "init"), ("b.o", "init")]
                ),
                (MmioBuild::New, ("a.o", "init"), vec![("c.o", "init")]),
            ]
        );
    }

    #[test]
    fn a_function_carries_the_member_that_defines_it_with_call_summaries_too() {
        use object::SymbolScope::Compilation as Static;
        let build = |value| {
            archive(&[
                ("a.o", object(&[("init", Static, stores(&[(0, value)]))])),
                ("b.o", object(&[("idle", Static, vec![RET])])),
            ])
        };
        for call_summaries in [false, true] {
            let report = attempt(build(1), build(2), call_summaries).unwrap();
            let pairs: Vec<_> = report.changes.iter().map(counterparts).collect();
            assert_eq!(
                pairs,
                [(("a.o", "init"), ("a.o", "init"), Evidence::SameName)],
                "call summaries: {call_summaries}"
            );
        }
    }

    #[test]
    fn an_analyzed_function_without_a_static_symbol_is_incompatible() {
        use object::SymbolScope::Linkage as Global;
        // The object's symbol table, retyped as the dynamic one: its
        // functions are analyzed, and none has a static symbol to
        // fingerprint.
        let mut dynamic = object(&[("init", Global, stores(&[(0, 1)]))]);
        let read = |at: usize, width: usize| {
            dynamic[at..at + width]
                .iter()
                .rev()
                .fold(0, |value, byte| value << 8 | usize::from(*byte))
        };
        let (headers, size, count) = (read(0x20, 4), read(0x2e, 2), read(0x30, 2));
        let table = (0..count)
            .map(|index| headers + index * size + 4)
            .find(|&at| read(at, 4) == object::elf::SHT_SYMTAB.0 as usize)
            .unwrap();
        dynamic[table..table + 4].copy_from_slice(&object::elf::SHT_DYNSYM.0.to_le_bytes());
        let error = attempt(
            object(&[("init", Global, stores(&[(0, 1)]))]),
            dynamic,
            false,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::Incompatible, "{error:?}");
        assert!(error.message.contains("init"), "{error:?}");
    }

    #[test]
    fn a_hash_changed_between_builds_pairs_by_the_demangled_name() {
        use object::SymbolScope::Compilation as Static;
        const OLD: &str = "_ZN3foo4init17h0123456789abcdefE";
        const NEW: &str = "_ZN3foo4init17hfedcba9876543210E";
        let report = diff(
            object(&[(OLD, Static, stores(&[(0, 1)]))]),
            object(&[(NEW, Static, stores(&[(0, 2)]))]),
        );
        let [change] = report.changes.as_slice() else {
            panic!("{:?}", report.changes);
        };
        assert_eq!(
            counterparts(change),
            (("", OLD), ("", NEW), Evidence::SameDemangledName)
        );
        assert_eq!((change.removed.len(), change.added.len()), (1, 1));
    }
}
