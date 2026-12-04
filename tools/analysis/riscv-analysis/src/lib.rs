//! Bounded local control-flow exploration. No filesystem, project or ISA implementation.
#![expect(
    clippy::allow_attributes_without_reason,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::enum_glob_use,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::unwrap_in_result,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::panic_in_result_fn,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::cast_lossless,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::large_types_passed_by_value,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unreachable,
    clippy::unwrap_used,
    reason = "host tool: the ban covers the code an image reaches"
)]
use oer_tools_analysis_riscv_model::*;
mod dispatch;
#[cfg(test)]
mod noreturn_tests;
mod references;
mod tables;
mod value_sets;
mod values;
pub use dispatch::{RecognizedTables, jump_tables};
pub use references::PreparedReferences;
pub use tables::{
    JumpTableSource, ProvenTables, research_following_tables,
    research_following_tables_with_options,
};
pub use values::fold_integer;

/// The same closure contract used by task publication: unknown calls retain
/// their continuation, unknown non-calls can enter unobserved local blocks.
/// Fall-through and call continuations must stay inside the function;
/// conflicts and stops never close its graph.
pub fn closes_local_graph(record: &FunctionRecord) -> bool {
    match record {
        FunctionRecord::Gap { reason, .. } => *reason == GapReason::Unvisited,
        FunctionRecord::Edge {
            target,
            relation,
            external,
            ..
        } => closes_local_edge(*target, *relation, *external),
        _ => true,
    }
}

pub(crate) fn closes_local_edge(target: Option<u64>, relation: EdgeKind, external: bool) -> bool {
    !matches!(relation, EdgeKind::Conflict | EdgeKind::Stop)
        && !(external
            && matches!(
                relation,
                EdgeKind::Fallthrough | EdgeKind::PossibleContinuation
            ))
        && (target.is_some()
            || matches!(relation, EdgeKind::Call | EdgeKind::Return | EdgeKind::Trap))
}

/// Whether the image proves illegal-instruction exceptions cannot resume.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TrapSemantics {
    #[default]
    Unknown,
    Terminal,
}

pub struct FunctionInput<'a> {
    pub traps: TrapSemantics,
    pub image: Option<&'a dyn ImageMemory>,
    pub section: u32,
    pub extent: CodeRange,
    pub bytes: &'a [u8],
    pub relocations: &'a PreparedReferences<'a>,
    pub data_ranges: &'a [CodeRange],
    /// Indirect jumps whose targets the caller knows from the build's facts.
    pub jumps: &'a [KnownJump],
    /// The constant results of the functions this one calls, which a call
    /// takes for its result registers ([`CallSummaries`]).
    pub returns: &'a dyn CallSummaries,
    /// Explicit proofs of non-returning callees. Unknown behavior keeps
    /// the call's possible continuation; result values imply no behavior.
    pub call_behavior: &'a dyn CallBehavior,
}
/// The targets of one indirect jump that the build's facts name, such as
/// the entries a jump table's relocations hold: the control-flow graph
/// follows them as jumps.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnownJump {
    pub site: u64,
    pub targets: Vec<u64>,
}
#[derive(Default)]
pub struct AnalysisSummary {
    /// Fresh expression-capacity and value-alternative limit events.
    pub limit_events: [u64; 2],
    pub coverage: FunctionCoverage,
    pub instructions: u64,
    pub blocks: u64,
    pub edges: u64,
    pub references: u64,
    pub gaps: u64,
    pub semantics: SemanticSummary,
}
struct Node {
    offset: u64,
    decoded: DecodedOp,
    conflict: bool,
}
struct Edge {
    from: u64,
    target: Option<u64>,
    relation: EdgeKind,
    external: bool,
}

/// Observe the same local-graph contract as record consumers while the CFG
/// emits decoding gaps. Edges also enter this result when they are built,
/// before value analysis runs and before their records are emitted.
struct GraphClosure<'a> {
    output: &'a mut dyn FunctionSink,
    closed: bool,
}
impl FunctionSink for GraphClosure<'_> {
    fn record(&mut self, record: &FunctionRecord, c: &mut dyn RunControl) -> Result<()> {
        self.closed &= closes_local_graph(record);
        self.output.record(record, c)
    }
}
/// The caller's known jump at `site`, each visited entry charged to
/// `control`.
fn known_jump<'j>(
    jumps: &'j [KnownJump],
    site: u64,
    control: &mut dyn RunControl,
) -> Result<Option<&'j KnownJump>> {
    for jump in jumps {
        control.checkpoint(1)?;
        if jump.site == site {
            return Ok(Some(jump));
        }
    }
    Ok(None)
}
fn reserve_vec<T>(capacity: usize) -> Result<Vec<T>> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(capacity)
        .map_err(|_| Error::new(ErrorCode::ResourceLimited, "graph allocation refused"))?;
    Ok(result)
}
fn target(base: u64, delta: i64) -> Option<u64> {
    base.checked_add_signed(delta)
}
/// Every queued halfword is marked before insertion. Cycles cannot grow the queue.
pub fn analyze(
    input: FunctionInput<'_>,
    decoder: &dyn FunctionSemantics,
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
) -> Result<AnalysisSummary> {
    analyze_with(
        input, decoder, memory, control, sink, false, None, false, false,
    )
}
/// The same CFG/value engine with a bounded expression DAG and explicit ABI assumption.
pub fn research(
    input: FunctionInput<'_>,
    decoder: &dyn FunctionSemantics,
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    abi: Option<CallAbi>,
) -> Result<AnalysisSummary> {
    research_with_options(
        input,
        decoder,
        memory,
        control,
        sink,
        ResearchOptions {
            abi,
            symbolic_spills: false,
            relocated_loads: false,
        },
    )
}

/// Explicit value-proof profile. Existing callback and publication consumers
/// keep exact stack words; the opt-in profile also captures symbolic words at
/// exact affine entry-register addresses, using the same bounded word lattice.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResearchOptions {
    pub abi: Option<CallAbi>,
    pub symbolic_spills: bool,
    /// Retain symbolic values loaded through resolved relocations, using the
    /// same bounded expression DAG as ordinary loads. Disabled by default.
    pub relocated_loads: bool,
}

pub fn research_with_options(
    input: FunctionInput<'_>,
    decoder: &dyn FunctionSemantics,
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    options: ResearchOptions,
) -> Result<AnalysisSummary> {
    analyze_with(
        input,
        decoder,
        memory,
        control,
        sink,
        true,
        options.abi,
        options.symbolic_spills,
        options.relocated_loads,
    )
}
#[allow(clippy::too_many_arguments)]
fn analyze_with(
    input: FunctionInput<'_>,
    decoder: &dyn FunctionSemantics,
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    symbolic: bool,
    abi: Option<CallAbi>,
    symbolic_spills: bool,
    relocated_loads: bool,
) -> Result<AnalysisSummary> {
    // Prove call targets on the graph with every possible continuation.
    // In particular, AUIPC/JALR needs the value analysis, including all
    // incoming paths, rather than a guess from the preceding instruction.
    let mut records = RecordBuffer::new(memory);
    let (summary, noreturn) = analyze_pass(
        &input,
        decoder,
        memory,
        control,
        &mut tables::Buffer(&mut records),
        symbolic,
        abi,
        symbolic_spills,
        relocated_loads,
        &[],
    )?;
    if noreturn.is_empty() {
        for record in records.iter() {
            sink.record(record, control)?;
        }
        return Ok(summary);
    }
    drop(records);
    // The first pass proved a superset of the runtime targets without
    // relying on any pruned edge. Rebuild so unreachable decode gaps and
    // their outgoing paths contribute neither records nor coverage holes.
    analyze_pass(
        &input,
        decoder,
        memory,
        control,
        sink,
        symbolic,
        abi,
        symbolic_spills,
        relocated_loads,
        &noreturn,
    )
    .map(|(mut final_summary, _)| {
        for (total, earlier) in final_summary
            .limit_events
            .iter_mut()
            .zip(summary.limit_events)
        {
            *total += earlier;
        }
        final_summary
    })
}

#[allow(clippy::too_many_arguments)]
fn analyze_pass<'m>(
    input: &FunctionInput<'_>,
    decoder: &dyn FunctionSemantics,
    memory: &'m WorkingMemory,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    symbolic: bool,
    abi: Option<CallAbi>,
    symbolic_spills: bool,
    relocated_loads: bool,
    noreturn: &[u64],
) -> Result<(AnalysisSummary, AdmittedVec<'m, u64>)> {
    let mut closure = GraphClosure {
        output: sink,
        closed: true,
    };
    let sink = &mut closure;
    if let Some(capture_id) = input.image.and_then(ImageMemory::capture_id) {
        sink.record(
            &FunctionRecord::ImageContext {
                capture_id,
                extent: input.extent,
            },
            control,
        )?;
    }
    control.phase(RunPhase::AnalyzeFunction)?;
    // INVARIANT: the caller's function view gives the bytes of its extent,
    // aligned and inside its section. Removed by a function view that proves
    // its extent equals its bytes.
    let end = input
        .extent
        .start
        .checked_add(input.extent.length)
        .ok_or_else(|| Error::new(ErrorCode::Invariant, "code extent overflow"))?;
    // INVARIANT: as above.
    if input.bytes.is_empty()
        || input.bytes.len() as u64 != input.extent.length
        || !input.extent.start.is_multiple_of(2)
    {
        return Err(Error::new(
            ErrorCode::Invariant,
            "code view and extent disagree",
        ));
    }
    let slots = input.bytes.len().div_ceil(2);
    let capacity = (slots as u64)
        .checked_mul(512)
        .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "graph capacity overflow"))?;
    let _capacity = memory.reserve(capacity, control.position())?;
    let mut states = reserve_vec::<u8>(slots)?;
    states.resize(slots, 0); // 0 unseen, 1 queued, 2 start, 3 interior, 4 gap
    let mut nodes = reserve_vec::<Node>(slots)?;
    let mut work = reserve_vec::<u64>(slots)?;
    // Each instruction adds at most two edges, and a known jump one per
    // target; the known jumps' edges, and one instruction's outgoing edges
    // before they join the graph, are admitted beyond the graph's own
    // capacity, so pushing them never grows either vector unadmitted. Both
    // sizes read every known jump once.
    control.checkpoint(input.jumps.len() as u64)?;
    let known_edges = input
        .jumps
        .iter()
        .try_fold(0usize, |sum, jump| sum.checked_add(jump.targets.len()))
        .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "edge capacity overflow"))?;
    let outgoing_capacity = input
        .jumps
        .iter()
        .map(|jump| jump.targets.len())
        .max()
        .unwrap_or(0)
        .saturating_add(2);
    let known_bytes = (known_edges as u64)
        .checked_mul(std::mem::size_of::<Edge>() as u64)
        .and_then(|edges| {
            (outgoing_capacity as u64)
                .checked_mul(std::mem::size_of::<(Option<u64>, EdgeKind)>() as u64)
                .and_then(|outgoing| edges.checked_add(outgoing))
        })
        .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "edge capacity overflow"))?;
    let _known_capacity = memory.reserve(known_bytes, control.position())?;
    let mut outgoing = reserve_vec::<(Option<u64>, EdgeKind)>(outgoing_capacity)?;
    let mut edges = reserve_vec::<Edge>(
        slots
            .checked_mul(2)
            .and_then(|own| own.checked_add(known_edges))
            .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "edge capacity overflow"))?,
    )?;
    let mut summary = AnalysisSummary::default();
    let mut conflicts = reserve_vec::<bool>(slots)?;
    conflicts.resize(slots, false);
    let mut leaders = reserve_vec::<bool>(slots)?;
    leaders.resize(slots, false);
    states[0] = 1;
    leaders[0] = true;
    work.push(input.extent.start);
    let in_scope = |address: u64| address >= input.extent.start && address < end;
    for site in input.relocations.first_at(input.extent.start)..input.relocations.first_at(end) {
        let raw = &input.relocations[site];
        control.checkpoint(1)?;
        if !in_scope(raw.offset) {
            continue;
        }
        let r = input.relocations.normalized(site);
        summary.coverage.references &= r.known;
        emit(
            sink,
            FunctionRecord::Reference {
                raw: Box::new(raw.clone()),
                reference_kind: r.kind,
                target: r.target.clone(),
                addend: r.addend,
                paired: r.paired,
                known: r.known,
            },
            control,
            &mut summary,
        )?;
    }
    while let Some(offset) = work.pop() {
        control.checkpoint(1)?;
        let index = ((offset - input.extent.start) / 2) as usize;
        if states[index] == 2 || states[index] == 4 {
            continue;
        }
        if states[index] == 3 {
            conflicts[index] = true;
            summary.coverage.control_flow = false;
            emit(
                sink,
                FunctionRecord::Gap {
                    start: offset,
                    length: 2.min(end - offset),
                    reason: GapReason::ConflictingBoundary,
                },
                control,
                &mut summary,
            )?;
            continue;
        }
        let mut declared_data = false;
        for range in input.data_ranges {
            control.checkpoint(1)?;
            if offset >= range.start && offset - range.start < range.length {
                declared_data = true;
                break;
            }
        }
        let decoded = if declared_data {
            None
        } else {
            decoder
                .decode(&input.bytes[(offset - input.extent.start) as usize..])
                .filter(|op| {
                    op.flow != InstructionFlow::Trap || input.traps == TrapSemantics::Terminal
                })
        };
        let Some(decoded) = decoded else {
            states[index] = 4;
            summary.coverage.decoding = false;
            summary.coverage.control_flow = false;
            emit(
                sink,
                FunctionRecord::Gap {
                    start: offset,
                    length: 2.min(end - offset),
                    reason: if declared_data {
                        GapReason::DeclaredData
                    } else {
                        GapReason::UnsupportedInstruction
                    },
                },
                control,
                &mut summary,
            )?;
            continue;
        };
        let width = u64::from(decoded.length);
        // INVARIANT: the decoder returns a length of 2 or 4 that fits in the
        // bytes it was given. Removed by a length enum and a decoder that
        // takes the remaining bytes as its bound.
        if !matches!(width, 2 | 4) || offset.checked_add(width).is_none_or(|e| e > end) {
            return Err(Error::new(
                ErrorCode::Invariant,
                "decoder returned an invalid instruction width",
            ));
        }
        if width == 4 && matches!(states[index + 1], 2..=4) {
            conflicts[index] = true;
            conflicts[index + 1] = true;
            states[index] = 4;
            summary.coverage.control_flow = false;
            summary.coverage.decoding = false;
            emit(
                sink,
                FunctionRecord::Gap {
                    start: offset,
                    length: width,
                    reason: GapReason::ConflictingBoundary,
                },
                control,
                &mut summary,
            )?;
            continue;
        }
        states[index] = 2;
        if width == 4 {
            if states[index + 1] == 1 {
                conflicts[index + 1] = true;
                summary.coverage.control_flow = false;
                emit(
                    sink,
                    FunctionRecord::Gap {
                        start: offset + 2,
                        length: 2,
                        reason: GapReason::ConflictingBoundary,
                    },
                    control,
                    &mut summary,
                )?;
            }
            states[index + 1] = 3;
        }
        let next = offset + width;
        let mut relocated = None;
        let mut relevant = 0;
        let mut unknown = false;
        for site in input.relocations.first_at(offset.saturating_sub(4))
            ..input.relocations.first_at(offset.saturating_add(1))
        {
            let r = &input.relocations[site];
            control.checkpoint(1)?;
            if input.image.is_some() {
                break;
            }
            let exact = r.offset == offset;
            let call_pair = r.offset.checked_add(4) == Some(offset)
                && r.offset >= input.extent.start
                && decoded.flow.through_register().is_some();
            if !exact && !call_pair {
                continue;
            }
            let normalized = input.relocations.normalized(site);
            if call_pair && normalized.kind == ReferenceKind::Call {
                let position = (r.offset - input.extent.start) as usize;
                let first =
                    u32::from_le_bytes(input.bytes[position..position + 4].try_into().unwrap());
                if first & 0x7f != 0x17
                    || !matches!(decoded.flow.through_register(), Some((base, ..)) if u32::from(base) == (first >> 7) & 31)
                {
                    unknown = true;
                    continue;
                }
            } else if !exact || normalized.kind != ReferenceKind::Branch {
                if exact && normalized.kind == ReferenceKind::Unknown {
                    unknown = true;
                }
                continue;
            }
            relevant += 1;
            relocated = Some(
                if normalized.known && normalized.target.section == Some(input.section) {
                    normalized
                        .addend
                        .and_then(|add| target(normalized.target.offset, add))
                } else {
                    None
                },
            );
        }
        if relevant > 1 {
            unknown = true;
        }
        outgoing.clear();
        let destination = |displacement: i32| {
            if unknown {
                None
            } else {
                relocated.unwrap_or_else(|| {
                    if input.image.is_some() {
                        Some(u64::from((offset as u32).wrapping_add(displacement as u32)))
                    } else {
                        target(offset, i64::from(displacement))
                    }
                })
            }
        };
        match decoded.flow {
            InstructionFlow::Next => outgoing.push((Some(next), EdgeKind::Fallthrough)),
            InstructionFlow::Branch { displacement } => {
                outgoing.push((destination(displacement), EdgeKind::Taken));
                outgoing.push((Some(next), EdgeKind::Fallthrough));
            }
            InstructionFlow::Jump { displacement, link } => {
                outgoing.push((
                    destination(displacement),
                    if link { EdgeKind::Call } else { EdgeKind::Jump },
                ));
                if link && noreturn.binary_search(&offset).is_err() {
                    outgoing.push((Some(next), EdgeKind::PossibleContinuation));
                }
            }
            flow @ (InstructionFlow::Indirect { .. } | InstructionFlow::Return { .. }) => {
                let (_, _, link) = flow.through_register().unwrap_or_default();
                let returns = matches!(decoded.flow, InstructionFlow::Return { .. });
                let known = if link || returns {
                    None
                } else {
                    known_jump(input.jumps, offset, control)?
                };
                if let Some(known) = known {
                    for &target in &known.targets {
                        outgoing.push((Some(target), EdgeKind::Jump));
                    }
                } else if relocated.is_none() && !unknown && returns {
                    outgoing.push((None, EdgeKind::Return));
                } else {
                    if relocated.is_none() || unknown {
                        summary.coverage.control_flow = false;
                    }
                    outgoing.push((
                        if unknown { None } else { relocated.flatten() },
                        if link {
                            EdgeKind::Call
                        } else if relocated.is_some() {
                            EdgeKind::Jump
                        } else {
                            EdgeKind::Indirect
                        },
                    ));
                    if link && noreturn.binary_search(&offset).is_err() {
                        outgoing.push((Some(next), EdgeKind::PossibleContinuation));
                    }
                }
            }
            InstructionFlow::Trap => outgoing.push((None, EdgeKind::Trap)),
            InstructionFlow::Stop => {
                summary.coverage.control_flow = false;
                outgoing.push((None, EdgeKind::Stop));
            }
        }
        if unknown {
            summary.coverage.control_flow = false;
        }
        if matches!(
            decoded.flow,
            InstructionFlow::Branch { .. } | InstructionFlow::Jump { .. }
        ) && relocated.is_none()
            && outgoing.first().is_some_and(|(to, _)| to.is_none())
        {
            summary.coverage.control_flow = false;
        }
        let transfer = !matches!(decoded.flow, InstructionFlow::Next);
        for (destination, mut relation) in outgoing.drain(..) {
            let external = destination.is_none_or(|v| !in_scope(v));
            if let Some(to) = destination.filter(|v| in_scope(*v)) {
                if !to.is_multiple_of(2) {
                    relation = EdgeKind::Conflict;
                    summary.coverage.control_flow = false;
                } else {
                    let i = ((to - input.extent.start) / 2) as usize;
                    if relation != EdgeKind::Call {
                        if transfer {
                            leaders[i] = true;
                        }
                        if states[i] == 0 {
                            states[i] = 1;
                            work.push(to);
                        } else if states[i] == 3 {
                            conflicts[i] = true;
                            relation = EdgeKind::Conflict;
                            summary.coverage.control_flow = false;
                        }
                    }
                }
            }
            sink.closed &= closes_local_edge(destination, relation, external);
            edges.push(Edge {
                from: offset,
                target: destination,
                relation,
                external,
            });
        }
        if matches!(decoded.flow, InstructionFlow::Next) && next == end {
            summary.coverage.control_flow = false;
        }
        nodes.push(Node {
            offset,
            decoded,
            conflict: false,
        });
    }
    nodes.sort_unstable_by_key(|n| n.offset);
    for node in &mut nodes {
        let index = ((node.offset - input.extent.start) / 2) as usize;
        node.conflict = conflicts[index] || (node.decoded.length == 4 && conflicts[index + 1]);
    }
    edges.sort_unstable_by_key(|e| (e.from, e.target, e.relation as u8));
    let mut found_noreturn = AdmittedVec::new(memory);
    // Every rejecting decode gap and every edge contributes to this result.
    // The later Unvisited records preserve closure under the shared contract.
    let closed_graph = sink.closed;
    (summary.semantics, summary.limit_events) = values::analyze_with(
        input,
        &nodes,
        &edges,
        decoder,
        memory,
        control,
        sink,
        symbolic,
        abi,
        symbolic_spills,
        relocated_loads,
        &mut found_noreturn,
        closed_graph,
    )?;
    summary.semantics.complete &= summary.coverage.decoding && summary.coverage.control_flow;
    summary.instructions = nodes.len() as u64;
    let mut block = None;
    for (index, node) in nodes.iter().enumerate() {
        control.checkpoint(1)?;
        let next = node.offset + u64::from(node.decoded.length);
        if block.is_none() {
            block = Some(node.offset);
        }
        let closes = !matches!(node.decoded.flow, InstructionFlow::Next)
            || nodes.get(index + 1).is_none_or(|n| {
                n.offset != next || leaders[((n.offset - input.extent.start) / 2) as usize]
            });
        if closes {
            let start = block.take().unwrap();
            emit(
                sink,
                FunctionRecord::Block {
                    id: start,
                    start,
                    end: next,
                },
                control,
                &mut summary,
            )?;
        }
    }
    edges.sort_unstable_by_key(|e| (e.from, e.target, e.relation as u8));
    for edge in edges {
        emit(
            sink,
            FunctionRecord::Edge {
                from: edge.from,
                target: edge.target,
                relation: edge.relation,
                external: edge.external,
            },
            control,
            &mut summary,
        )?;
    }
    let mut cursor = input.extent.start;
    for node in &nodes {
        if cursor < node.offset {
            emit(
                sink,
                FunctionRecord::Gap {
                    start: cursor,
                    length: node.offset - cursor,
                    reason: GapReason::Unvisited,
                },
                control,
                &mut summary,
            )?;
        }
        cursor = node.offset + u64::from(node.decoded.length);
    }
    if cursor < end {
        emit(
            sink,
            FunctionRecord::Gap {
                start: cursor,
                length: end - cursor,
                reason: GapReason::Unvisited,
            },
            control,
            &mut summary,
        )?;
    }
    Ok((summary, found_noreturn))
}

fn emit(
    sink: &mut dyn FunctionSink,
    record: FunctionRecord,
    control: &mut dyn RunControl,
    summary: &mut AnalysisSummary,
) -> Result<()> {
    control.checkpoint(1)?;
    match &record {
        FunctionRecord::Instruction { .. } => summary.instructions += 1,
        FunctionRecord::Block { .. } => summary.blocks += 1,
        FunctionRecord::Edge { .. } => summary.edges += 1,
        FunctionRecord::Reference { .. } => summary.references += 1,
        FunctionRecord::Gap { .. } => summary.gaps += 1,
        _ => {}
    }
    sink.record(&record, control)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decoder the analysis must never reach.
    struct Unreached;
    impl FunctionDecoder for Unreached {
        fn identity(&self) -> &'static str {
            "unreached"
        }
        fn decode(&self, _: &[u8]) -> Option<DecodedOp> {
            unreachable!("the graph's capacity is admitted before decoding")
        }
        fn reference(
            &self,
            _: &FunctionRelocation,
            _: &[FunctionRelocation],
            _: u32,
            _: &mut dyn RunControl,
        ) -> Result<NormalizedReference> {
            unreachable!()
        }
    }
    impl FunctionSemantics for Unreached {
        fn semantic_identity(&self) -> &'static str {
            "unreached"
        }
        fn lift(&self, _: &[u8]) -> SemanticOp {
            unreachable!()
        }
        fn value_relocation(&self, _: &FunctionRelocation, _: SemanticOp) -> ValueRelocation {
            unreachable!()
        }
    }
    struct Discard;
    impl FunctionSink for Discard {
        fn record(&mut self, _: &FunctionRecord, _: &mut dyn RunControl) -> Result<()> {
            Ok(())
        }
    }

    /// Two-byte instructions: `1` is `jalr zero, 0(a5)`, anything else
    /// falls through.
    struct Jalr;
    impl FunctionDecoder for Jalr {
        fn identity(&self) -> &'static str {
            "jalr"
        }
        fn decode(&self, bytes: &[u8]) -> Option<DecodedOp> {
            Some(DecodedOp {
                length: 2,
                text: String::new(),
                flow: if bytes[0] == 1 {
                    InstructionFlow::Indirect {
                        base: 15,
                        offset: 0,
                        link: false,
                    }
                } else {
                    InstructionFlow::Next
                },
            })
        }
        fn reference(
            &self,
            _: &FunctionRelocation,
            _: &[FunctionRelocation],
            _: u32,
            _: &mut dyn RunControl,
        ) -> Result<NormalizedReference> {
            unreachable!()
        }
    }
    impl FunctionSemantics for Jalr {
        fn semantic_identity(&self) -> &'static str {
            "jalr"
        }
        fn lift(&self, _: &[u8]) -> SemanticOp {
            SemanticOp::None
        }
        fn value_relocation(&self, _: &FunctionRelocation, _: SemanticOp) -> ValueRelocation {
            unreachable!()
        }
    }

    #[test]
    fn the_graph_charges_its_known_jump_search_at_a_jump() {
        struct Meter(u64);
        impl RunControl for Meter {
            fn checkpoint(&mut self, units: u64) -> Result<()> {
                self.0 += units;
                Ok(())
            }
        }
        let work = |code: [u8; 2], jumps: &[KnownJump]| {
            let input = FunctionInput {
                traps: crate::TrapSemantics::Unknown,
                image: None,
                section: 1,
                extent: CodeRange {
                    start: 0,
                    length: 2,
                },
                bytes: &code,
                relocations: &PreparedReferences::empty(),
                data_ranges: &[],
                jumps,
                returns: &NoSummaries,
                call_behavior: &UnknownCallBehavior,
            };
            let memory = WorkingMemory::new(1024 * 1024).unwrap();
            let mut meter = Meter(0);
            research(input, &Jalr, &memory, &mut meter, &mut Discard, None).unwrap();
            meter.0
        };
        // Known jumps at other sites: every search visits all of them.
        let elsewhere: Vec<_> = (1..=1000)
            .map(|i| KnownJump {
                site: 2 * i,
                targets: Vec::new(),
            })
            .collect();
        let at_jump = work([1, 0], &elsewhere) - work([1, 0], &[]);
        let elsewhere_only = work([0, 0], &elsewhere) - work([0, 0], &[]);
        // The graph searches at the jump; the values need no search there,
        // since the jump is unexpanded (their search is tested in `values`).
        assert!(
            at_jump >= elsewhere_only + 1000,
            "the graph's search at the jump is charged: {at_jump} vs {elsewhere_only}"
        );
    }
    #[test]
    fn sizing_the_known_jumps_is_charged_before_the_graph_is_built() {
        let jumps: Vec<_> = (0..4096)
            .map(|i| KnownJump {
                site: 2 * i,
                targets: Vec::new(),
            })
            .collect();
        let input = FunctionInput {
            traps: crate::TrapSemantics::Unknown,
            image: None,
            section: 1,
            extent: CodeRange {
                start: 0,
                length: 4,
            },
            bytes: &[0; 4],
            relocations: &PreparedReferences::empty(),
            data_ranges: &[],
            jumps: &jumps,
            returns: &NoSummaries,
            call_behavior: &UnknownCallBehavior,
        };
        struct Budget(u64);
        impl RunControl for Budget {
            fn checkpoint(&mut self, units: u64) -> Result<()> {
                self.0 = self
                    .0
                    .checked_sub(units)
                    .ok_or_else(|| Error::new(ErrorCode::ResourceLimited, "work budget"))?;
                Ok(())
            }
        }
        let memory = WorkingMemory::new(1024 * 1024).unwrap();
        let error = research(
            input,
            &Unreached,
            &memory,
            &mut Budget(100),
            &mut Discard,
            None,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    }
    #[test]
    fn known_jump_edges_are_admitted_before_the_graph_is_built() {
        let bytes = [0; 4];
        // Far more targets than two edges per instruction leave room for.
        let jumps = [KnownJump {
            site: 0,
            targets: (0..4096).map(|i| i * 2).collect(),
        }];
        let input = FunctionInput {
            traps: crate::TrapSemantics::Unknown,
            image: None,
            section: 1,
            extent: CodeRange {
                start: 0,
                length: 4,
            },
            bytes: &bytes,
            relocations: &PreparedReferences::empty(),
            data_ranges: &[],
            jumps: &jumps,
            returns: &NoSummaries,
            call_behavior: &UnknownCallBehavior,
        };
        // The graph's own capacity fits; the known jumps' edges do not.
        let memory = WorkingMemory::new(8 * 1024).unwrap();
        let error = research(
            input,
            &Unreached,
            &memory,
            &mut || Ok(()),
            &mut Discard,
            None,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    }

    /// Proves a table `{0 -> 4}` at the jump of `[jalr, _, _]` while it
    /// sees the jump, losing it on passes after `lose_after`.
    struct Proves {
        passes: std::cell::Cell<u32>,
        lose_after: Option<u32>,
    }
    impl JumpTableSource for Proves {
        type Table = KnownJump;
        fn same(&self, earlier: &KnownJump, later: &KnownJump) -> bool {
            earlier == later
        }
        fn tables<'m>(
            &self,
            records: &[FunctionRecord],
            _: CodeRange,
            memory: &'m WorkingMemory,
            _: &mut dyn RunControl,
        ) -> Result<ProvenTables<'m, KnownJump>> {
            let pass = self.passes.get() + 1;
            self.passes.set(pass);
            let located = records
                .iter()
                .any(|record| matches!(record, FunctionRecord::Instruction { offset: 0, .. }));
            let mut found = ProvenTables::none(memory);
            if located && self.lose_after.is_none_or(|last| pass <= last) {
                found.tables.push(KnownJump {
                    site: 0,
                    targets: vec![4],
                });
            }
            Ok(found)
        }
        fn jump(&self, table: &KnownJump) -> KnownJump {
            table.clone()
        }
    }

    /// The blocks, proven tables and source passes of researching
    /// `[jalr, _, _]` with `known` jumps and a [`Proves`] source.
    fn follow(known: &[KnownJump], lose_after: Option<u32>, proves: bool) -> (u64, usize, u32) {
        let code = [1, 0, 0, 0, 0, 0];
        let input = FunctionInput {
            traps: crate::TrapSemantics::Unknown,
            image: None,
            section: 1,
            extent: CodeRange {
                start: 0,
                length: 6,
            },
            bytes: &code,
            relocations: &PreparedReferences::empty(),
            data_ranges: &[],
            jumps: known,
            returns: &NoSummaries,
            call_behavior: &UnknownCallBehavior,
        };
        let memory = WorkingMemory::new(1024 * 1024).unwrap();
        let source = Proves {
            passes: std::cell::Cell::new(0),
            lose_after: if proves { lose_after } else { Some(0) },
        };
        let (summary, tables) = research_following_tables(
            input,
            &source,
            &Jalr,
            &memory,
            &mut || Ok(()),
            &mut Discard,
            None,
        )
        .unwrap();
        (summary.blocks, tables.tables.len(), source.passes.get())
    }

    #[test]
    fn a_table_proven_again_is_followed_and_ends_the_search() {
        // The second pass proves the same table: its graph reaches the case.
        assert_eq!(follow(&[], None, true), (2, 1, 2));
    }

    #[test]
    fn a_pass_that_loses_its_table_reports_the_function_without_tables() {
        // The first pass proves the table, the second loses it: the function
        // is reported from a pass that follows none, its jump a gap.
        assert_eq!(follow(&[], Some(1), true), (1, 0, 2));
    }

    #[test]
    fn known_jumps_are_followed_on_every_pass() {
        let known = [KnownJump {
            site: 0,
            targets: vec![4],
        }];
        assert_eq!(follow(&known, None, false), (2, 0, 1));
    }
}
