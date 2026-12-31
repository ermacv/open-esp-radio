//! Every function captured libraries define, analyzed in process.
use crate::captured::{Member, visit_members};
use crate::in_process::Executable;
use crate::*;
use oer_analysis_blobray_analysis::navigation::Facts;
use oer_analysis_blobray_artifacts::PreparedKind;
use oer_analysis_blobray_domain::ElfKind;
use oer_analysis_elf::{SymbolKind, classify as elf};
use std::collections::BTreeSet;
#[cfg(test)]
mod blocked_tests;
mod queries;
#[cfg(test)]
mod selection_tests;
mod summaries;
#[cfg(test)]
mod wait_tests;
pub use queries::{
    CallerResult, CallersSummary, FieldSummary, FunctionResult, ParameterOrigins,
    ParameterQuestion, ParameterRoot, QuerySummary, call_arguments, callers, field_accesses,
    origins_of_parameters, parameter_origins,
};

/// One analyzed function with its records, borrowed for a visit.
pub struct AnalyzedFunction<'a> {
    pub limits: FunctionLimits,
    /// The function's first byte in its file's space: which space its
    /// records' positions are.
    pub start: CodeStart,
    pub function: &'a LibraryFunction,
    /// The name of the archive member that defines it; none for an object
    /// that is no member or a member without a name.
    pub member: Option<&'a [u8]>,
    pub records: &'a [FunctionRecord],
    pub coverage: FunctionCoverage,
    pub semantics: SemanticSummary,
    /// Ordered tables or complete target sets the analysis followed.
    pub jump_tables: &'a [JumpDispatch],
    /// The decoder of the function's file, made for the set the file is
    /// read by.
    pub decoder: &'a dyn FunctionSemantics,
    /// The shared callee port used for these final records.
    pub summaries: &'a dyn CallSummaries,
    pub conflicts: &'a [SignatureConflict],
    pub rom_signature_diagnostics: &'a [RomSignatureDiagnostic],
    pub summary_outcome: Option<SummaryOutcome<()>>,
    pub rom_signature_summary_outcome: Option<SummaryOutcome<()>>,
    pub signature_audit_outcome: Option<SummaryOutcome<()>>,
}
impl AnalyzedFunction<'_> {
    /// Coverage and value semantics are complete.
    pub fn complete(&self) -> bool {
        self.coverage.complete() && self.semantics.complete
    }

    /// This function's causes of being partial, each 0 or 1, all 0 when it
    /// is complete: its coverage, and the reasons of its semantic gaps, each
    /// visited record charged to `c`.
    pub fn partial_causes(&self, c: &mut Work) -> Result<PartialCauses> {
        if self.complete() {
            return Ok(PartialCauses::default());
        }
        let mut causes = PartialCauses {
            decoding: u64::from(!self.coverage.decoding),
            control_flow: u64::from(!self.coverage.control_flow),
            references: u64::from(!self.coverage.references),
            ..PartialCauses::default()
        };
        for record in self.records {
            c.checkpoint(1)?;
            let FunctionRecord::SemanticGap { reason, .. } = record else {
                continue;
            };
            let cause = match reason {
                SemanticGapReason::UnsupportedInstruction | SemanticGapReason::WaitMemory => {
                    &mut causes.decoding
                }
                SemanticGapReason::UnexpandedControlFlow
                | SemanticGapReason::ConflictingBoundary => &mut causes.control_flow,
                SemanticGapReason::UnresolvedRelocation => &mut causes.references,
                SemanticGapReason::OpaqueCall => &mut causes.opaque_calls,
                SemanticGapReason::AlternativeLimit => &mut causes.value_limits,
                SemanticGapReason::ExpressionLimit => &mut causes.expression_limits,
            };
            *cause = 1;
        }
        if causes == PartialCauses::default() {
            causes.other = 1;
        }
        Ok(causes)
    }
}

/// One outcome of a library analysis. With summaries, analyzed functions
/// arrive in callee-first SCC order; otherwise in input, object and symbol order.
pub enum LibraryOutcome<'a> {
    /// Boxed: the outcome of a blocked function or a gap is a few words.
    Analyzed(Box<AnalyzedFunction<'a>>),
    /// A function that cannot be analyzed; its behavior is unknown.
    Blocked {
        function: &'a LibraryFunction,
        /// As [`AnalyzedFunction::member`].
        member: Option<&'a [u8]>,
        reason: FunctionBlock,
    },
    /// Code no function is selected or analyzed from.
    Gap {
        input: u64,
        object: Option<&'a ObjectId>,
        reason: &'a str,
    },
}

type Visit<'v> = dyn FnMut(LibraryOutcome<'_>, &mut Work) -> Result<()> + 'v;

/// Analyze every captured function. With call summaries, the first analysis
/// records the direct-call graph; the second emits final records in callee-first
/// SCC order and publishes each callee's result/argument contract once.
pub fn analyze_library(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    visit: &mut Visit<'_>,
) -> Result<AnalysisLimited> {
    let mut limited = AnalysisLimited::default();
    let mut counted_visit = |outcome: LibraryOutcome<'_>, c: &mut Work| {
        if let LibraryOutcome::Analyzed(a) = &outcome {
            limited.function(&a.limits);
        }
        let selected = match &outcome {
            LibraryOutcome::Analyzed(a) => assumptions.selects(a.function.name.as_deref()),
            LibraryOutcome::Blocked { function, .. } => {
                assumptions.selects(function.name.as_deref())
            }
            LibraryOutcome::Gap { .. } => true,
        };
        if selected { visit(outcome, c) } else { Ok(()) }
    };
    assumptions.validate()?;
    if assumptions.call_summaries {
        let catalog = crate::registers::Callees::capture(inputs, control)?;
        let mut conflict_count = 0;
        let mut first_conflict = None;
        summaries::analyze(
            inputs,
            assumptions,
            &catalog,
            decoders,
            control,
            &mut |outcome, c| {
                if let LibraryOutcome::Analyzed(a) = &outcome {
                    conflict_count += a.conflicts.len();
                    if first_conflict.is_none() {
                        first_conflict = a.conflicts.first().map(SignatureConflict::description);
                    }
                }
                counted_visit(outcome, c)
            },
        )?;
        if conflict_count != 0 {
            return Err(Error::new(
                ErrorCode::Conflict,
                format!(
                    "{conflict_count} signature conflicts; {}",
                    first_conflict.unwrap_or_default()
                ),
            ));
        }
        Ok(limited)
    } else {
        analyze_without_summaries(inputs, assumptions, decoders, control, &mut counted_visit)?;
        Ok(limited)
    }
}

fn analyze_without_summaries(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    visit: &mut Visit<'_>,
) -> Result<()> {
    for (index, executable) in inputs.iter().enumerate() {
        let input = index as u64;
        let mut position = RunPosition {
            input: Some(input),
            ..RunPosition::default()
        };
        position.artifact(executable.id());
        control.set_position(position);
        let container = visit_members(executable, control, &mut |member, c| {
            analyze_object(
                input,
                member,
                assumptions.abi,
                assumptions.constants(),
                assumptions.functions,
                assumptions.pointer_chains,
                &NoSummaries,
                executable.undeclared(),
                decoders,
                c,
                visit,
            )
        })?;
        for reason in [
            container
                .framing
                .is_some()
                .then_some("archive member enumeration incomplete"),
            (container.kind == ContainerKind::Unsupported).then_some("unsupported input format"),
        ]
        .into_iter()
        .flatten()
        {
            visit(
                LibraryOutcome::Gap {
                    input,
                    object: None,
                    reason,
                },
                control,
            )?;
        }
    }
    Ok(())
}

/// Attach the physical function identity where the library owns it; the
/// shared index reports the conflicting class, site and original records.
fn function_facts<'a, S>(
    function: &LibraryFunction,
    records: &'a [FunctionRecord],
    control: &mut Work,
) -> Result<Facts<'a, S>> {
    Facts::new(records, control).map_err(|mut error| {
        if error.code == ErrorCode::Invariant {
            error.message = format!(
                "function {:?}, name {:?}: {}",
                function.symbol,
                function
                    .name
                    .as_ref()
                    .map(|name| name.escape_ascii().to_string()),
                error.message
            );
        }
        error
    })
}

/// The constants a complete function's `records` leave in `a0` and `a1` at
/// every return; none for a register any return leaves something else in,
/// and none at all when the function has no return or leaves other than by
/// a return.
fn returned_constants(
    records: &[FunctionRecord],
    calls: &dyn CallSummaries,
    links: &crate::registers::CallLinks,
    c: &mut Work,
) -> Result<[Option<BTreeSet<u32>>; 2]> {
    let mut results: [Option<BTreeSet<u32>>; 2] = [Some(BTreeSet::new()), Some(BTreeSet::new())];
    let mut returns = 0;
    for record in records {
        c.checkpoint(1)?;
        match record {
            FunctionRecord::ReturnValue { low, high, .. } => {
                returns += 1;
                for (slot, value) in results.iter_mut().zip([low, high]) {
                    if let Some(set) = slot
                        && !constants(value, set)
                    {
                        *slot = None;
                    }
                }
            }
            // A tail call, or any other transfer out but a call, leaves
            // through the code it reaches: its results are not this
            // function's.
            FunctionRecord::Transfer {
                offset,
                call: false,
                ..
            }
            | FunctionRecord::Edge {
                from: offset,
                relation: EdgeKind::Jump,
                external: true,
                ..
            } => {
                returns += 1;
                let summary = links
                    .callee(*offset)
                    .and_then(|callee| calls.summary(callee));
                for (index, slot) in results.iter_mut().enumerate() {
                    if let Some(values) = summary
                        .and_then(|s| s.results.get(index))
                        .and_then(Option::as_deref)
                    {
                        if let Some(set) = slot {
                            set.extend(values.iter().copied());
                            if set.len() > MAX_VALUE_ALTERNATIVES {
                                *slot = None;
                            }
                        }
                    } else {
                        *slot = None;
                    }
                }
            }
            FunctionRecord::Edge {
                relation,
                external: true,
                ..
            } if !matches!(
                relation,
                EdgeKind::Call | EdgeKind::PossibleContinuation | EdgeKind::Return | EdgeKind::Jump
            ) =>
            {
                return Ok([None, None]);
            }
            _ => {}
        }
    }
    Ok(if returns == 0 { [None, None] } else { results })
}

/// Whether `value` is constants only, added to `set`.
fn constants(value: &AbstractValue, set: &mut BTreeSet<u32>) -> bool {
    match value {
        AbstractValue::Constant { value } => {
            set.insert(*value);
            set.len() <= MAX_VALUE_ALTERNATIVES
        }
        AbstractValue::Alternatives { values } => values.values().iter().all(|value| match value {
            ValueAlternative::Constant { value } => {
                set.insert(*value);
                set.len() <= MAX_VALUE_ALTERNATIVES
            }
            _ => false,
        }),
        _ => false,
    }
}
/// The explicit assumptions of a library analysis; none by default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Assumptions<'a> {
    /// Exact function names to analyze; empty selects every definition.
    /// With call summaries, the selected functions also need their transitive
    /// callees' summaries, but only selected outcomes are presented to the caller.
    pub functions: &'a [String],
    /// Also expose stored-bit provenance for symbolic addresses. Numeric
    /// ranges and indexed candidates keep their usual behavior without it.
    pub symbolic_stores: bool,
    /// Retain symbolic relocated loads and fields reached through pointers
    /// loaded from absolute addresses. Disabled by default.
    pub pointer_chains: bool,
    /// With it, a call the analysis cannot follow keeps the registers this
    /// calling convention preserves; without it, every register is unknown
    /// after such a call.
    pub abi: Option<oer_analysis_riscv_model::CallAbi>,
    /// Compute the direct-call graph without summaries, then analyze every
    /// function in callee-first order with shared result/argument contracts.
    /// Constants propagate through any acyclic call depth in two analyses.
    pub call_summaries: bool,
    pub signatures: Option<&'a crate::signatures::Signatures>,
    /// Names whose call-result words become read-use sources. Empty keeps load-only output.
    pub call_results: &'a [String],
    /// Address ranges read-only at run time whatever a linked image's
    /// section flags say, such as flash mapped for reading: constants are
    /// read from the file-backed bytes inside them.
    pub read_only: &'a [ReadOnlyWindow],
    /// The caller's declarations of constant words and ranges, read before
    /// the file's bytes: its claim, checked only against the stores seen.
    pub declarations: &'a [Declaration],
}

impl<'a> Assumptions<'a> {
    /// What the image's memory holds constant under these assumptions.
    pub fn constants(self) -> ConstantMemory<'a> {
        ConstantMemory {
            read_only: self.read_only,
            declarations: self.declarations,
        }
    }

    fn selects(self, name: Option<&[u8]>) -> bool {
        self.functions.is_empty()
            || name.is_some_and(|name| {
                self.functions
                    .iter()
                    .any(|wanted| wanted.as_bytes() == name)
            })
    }

    fn validate(self) -> Result<()> {
        if self.signatures.is_some() && !self.call_summaries {
            return Err(Error::new(
                ErrorCode::InvalidRequest,
                "signatures require call summaries",
            ));
        }
        Ok(())
    }
}

/// The sections and function symbols of one object.
#[derive(Default)]
struct Selection {
    /// Indices of nonempty executable sections, sorted.
    executable: Vec<u32>,
    functions: Vec<SymbolRecord>,
    diagnostics: Vec<Diagnostic>,
}
impl ElfSink for Selection {
    fn section(&mut self, r: &SectionRecord, c: &mut Work) -> Result<()> {
        if elf::SectionFlags(r.flags).executable() && r.size != 0 {
            match self.executable.binary_search(&r.index) {
                // INVARIANT: the ELF reader gives each section its own
                // index. Removed by a section index type that reader issues
                // once per section.
                Ok(_) => return Err(Error::new(ErrorCode::Invariant, "duplicate section index")),
                Err(i) => self.executable.insert(i, r.index),
            }
        }
        c.checkpoint(1)
    }
    fn symbol(&mut self, r: &SymbolRecord, _: &mut Work) -> Result<()> {
        let section = r.place.section();
        if SymbolKind::of_type(r.symbol_type) == SymbolKind::Text
            && section.is_some_and(|s| self.executable.binary_search(&s).is_ok())
        {
            self.functions.push(r.clone());
        }
        Ok(())
    }
    fn diagnostic(&mut self, r: &Diagnostic, _: &mut Work) -> Result<()> {
        self.diagnostics.push(r.clone());
        Ok(())
    }
}

/// One function's research: its summary, the tables it followed and where
/// its code starts, which names the space of its records' positions.
type Researched = (
    oer_analysis_riscv_analysis::AnalysisSummary,
    oer_analysis_riscv_analysis::ProvenTables<JumpDispatch>,
    CodeStart,
);

/// Research the function `symbol` defines in the prepared `object` into
/// `sink`. `references` keeps each section's prepared relocations for the
/// object's other functions. A fact of the function that blocks its
/// analysis is the inner refusal; every error ends the operation.
#[expect(
    clippy::too_many_arguments,
    reason = "one function's research: its object, its symbol and the question's assumptions"
)]
fn research_function(
    object: &mut oer_analysis_blobray_artifacts::PreparedObject<'_>,
    references: &mut Vec<(u32, oer_analysis_riscv_analysis::PreparedReferences)>,
    symbol: &SymbolId,
    input: u64,
    payload: &ArtifactId,
    abi: Option<oer_analysis_riscv_model::CallAbi>,
    pointer_chains: bool,
    returns: &dyn CallSummaries,
    tables: &dyn TableEntries,
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
    sink: &mut dyn FunctionSink,
) -> Result<std::result::Result<Researched, FunctionBlock>> {
    let mut position = RunPosition {
        phase: RunPhase::AnalyzeFunction,
        input: Some(input),
        member: match symbol.object.location {
            ObjectLocation::Standalone => None,
            ObjectLocation::ArchiveMember { ordinal } => Some(ordinal),
        },
        ..Default::default()
    };
    position.artifact(payload);
    control.set_position(position);
    control.checkpoint(0)?;
    object.with_function(symbol, control, |view, control| {
        let start = view.start;
        let index = if let Some(index) = references
            .iter()
            .position(|(section, _)| *section == view.section)
        {
            index
        } else {
            let prepared = oer_analysis_riscv_analysis::PreparedReferences::new(
                view.relocations,
                view.section,
                decoder,
                control,
            )?;
            references.push((view.section, prepared));
            references.len() - 1
        };
        oer_analysis_riscv_analysis::research_following_tables_with_options(
            oer_analysis_riscv_analysis::FunctionInput {
                traps: oer_analysis_riscv_analysis::TrapSemantics::Unknown,
                image: view.image,
                section: view.section,
                // The analysis holds positions as numbers of either space.
                extent: CodeRange {
                    start: u64::from(view.start.get()),
                    length: view.length,
                },
                bytes: view.code,
                relocations: &references[index].1,
                data_ranges: view.data_ranges,
                jumps: &[],
                returns,
                call_behavior: &UnknownCallBehavior,
            },
            &oer_analysis_riscv_analysis::RecognizedTables {
                entries: tables,
                section: view.section,
            },
            decoder,
            control,
            sink,
            oer_analysis_riscv_analysis::ResearchOptions {
                abi,
                relocated_loads: pointer_chains,
                ..Default::default()
            },
        )
        .map(|(summary, tables)| (summary, tables, start))
    })
}

/// Collects one function's records.
struct Records<'a>(&'a mut Vec<FunctionRecord>);
impl FunctionSink for Records<'_> {
    fn record(&mut self, record: &FunctionRecord, control: &mut Work) -> Result<()> {
        control.checkpoint(1)?;
        self.0.push(record.clone());
        Ok(())
    }
}

/// The gap of an object outside the profile.
const OUTSIDE_PROFILE: &str =
    "object is not a supported ELF32 little-endian RISC-V relocatable or executable";

/// The profile of an inspected member: none without an ELF inventory (its
/// bytes are no ELF file), else its header's.
fn in_profile(
    elf: Option<&ElfInventory>,
) -> std::result::Result<oer_analysis_riscv_program::rv32::Rv32, OutsideProfile> {
    elf.ok_or(OutsideProfile::NotRv32Object)
        .and_then(oer_analysis_blobray_artifacts::profile)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one object's analysis: its member, its assumptions and what it fills"
)]
fn analyze_object(
    input: u64,
    member: Member<'_, '_>,
    abi: Option<oer_analysis_riscv_model::CallAbi>,
    constants: ConstantMemory<'_>,
    names: &[String],
    pointer_chains: bool,
    returns: &dyn CallSummaries,
    undeclared: &crate::sets::Undeclared,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    visit: &mut Visit<'_>,
) -> Result<()> {
    let object = member.id;
    let defined = member.name;
    let mut selection = Selection::default();
    let (bytes, payload, elf) = match member.bytes {
        Ok(bytes) => {
            let (payload, elf) = inspect_source(&bytes, &object, control, &mut selection)?;
            (Some(bytes), Some(payload), elf)
        }
        Err(diagnostic) => {
            selection.diagnostics.push(diagnostic);
            (None, None, None)
        }
    };
    let mut gap = |reason: &str, c: &mut Work| {
        visit(
            LibraryOutcome::Gap {
                input,
                object: Some(&object),
                reason,
            },
            c,
        )
    };
    if payload.is_none() {
        gap("object payload unavailable", control)?;
    }
    if in_profile(elf.as_ref()).is_err() {
        gap(OUTSIDE_PROFILE, control)?;
    }
    for d in &selection.diagnostics {
        gap(
            &format!("{:?}: {}: {}", d.code, d.context, d.message),
            control,
        )?;
    }
    if selection.functions.is_empty()
        && (!selection.executable.is_empty()
            || elf
                .as_ref()
                .is_some_and(|e| matches!(e.kind, ElfKind::Executable)))
    {
        gap(
            "executable sections have no selected function symbols",
            control,
        )?;
    }
    let (Some(bytes), Some(payload)) = (bytes, payload) else {
        return Ok(());
    };
    // A relocatable object's relocations prove its jump tables; a static
    // image's facts (the words an `--emit-relocs` link kept, its `.LJTI*`
    // labels and sized read-only objects) prove its own.
    let functions: Vec<LibraryFunction> = selection
        .functions
        .into_iter()
        .filter(|r| {
            names.is_empty()
                || r.name
                    .as_deref()
                    .is_some_and(|name| names.iter().any(|wanted| wanted.as_bytes() == name))
        })
        .map(|r| LibraryFunction {
            input,
            symbol: r.id,
            name: r.name,
        })
        .collect();
    if functions.is_empty() {
        return Ok(());
    }
    let prepared = oer_analysis_blobray_artifacts::with_prepared_object(
        &bytes,
        &payload,
        constants,
        control,
        |prepared, c| {
            let set = crate::sets::set_of(prepared.contents(), undeclared, &|| {
                crate::sets::object_name(input, defined)
            })?;
            let decoder = decoders.decoder(set);
            let bytes = prepared.bytes();
            let mut unreadable = |error: Error, c: &mut Work| {
                if error.code != ErrorCode::Integrity {
                    return Err(error);
                }
                visit(
                    LibraryOutcome::Gap {
                        input,
                        object: Some(&object),
                        reason: &format!("jump-table facts unreadable: {}", error.message),
                    },
                    c,
                )
            };
            let mut object_tables = None;
            let mut image_facts = None;
            match prepared.kind() {
                PreparedKind::Object => {
                    match oer_analysis_riscv_program::tables::ObjectTables::new(bytes, c) {
                        Ok(tables) => object_tables = Some(tables),
                        Err(error) => unreadable(error, c)?,
                    }
                }
                PreparedKind::Executable => {
                    match oer_analysis_riscv_program::facts::ImageFacts::new(
                        bytes,
                        constants.read_only,
                        c,
                    ) {
                        Ok(facts) => image_facts = Some(facts),
                        Err(error) => unreadable(error, c)?,
                    }
                }
            }
            let image_tables = image_facts
                .as_ref()
                .map(|image| oer_analysis_riscv_program::tables::ImageTables { image });
            let tables: &dyn TableEntries = match (&object_tables, &image_tables) {
                (Some(tables), _) => tables,
                (None, Some(tables)) => tables,
                (None, None) => &NoTables,
            };
            let mut references = Vec::new();
            for function in &functions {
                let mut records = Vec::new();
                let mut sink = Records(&mut records);
                let researched = research_function(
                    prepared,
                    &mut references,
                    &function.symbol,
                    input,
                    &payload,
                    abi,
                    pointer_chains,
                    returns,
                    tables,
                    &*decoder,
                    c,
                    &mut sink,
                );
                match researched? {
                    Ok((summary, found, start)) => visit(
                        LibraryOutcome::Analyzed(Box::new(AnalyzedFunction {
                            limits: FunctionLimits::value_events(summary.limit_events),
                            start,
                            function,
                            member: defined,
                            records: &records,
                            coverage: summary.coverage,
                            semantics: summary.semantics,
                            jump_tables: &found.tables,
                            decoder: &*decoder,
                            summaries: returns,
                            conflicts: &[],
                            rom_signature_diagnostics: &[],
                            summary_outcome: None,
                            rom_signature_summary_outcome: None,
                            signature_audit_outcome: None,
                        })),
                        c,
                    )?,
                    Err(reason) => visit(
                        LibraryOutcome::Blocked {
                            function,
                            member: defined,
                            reason,
                        },
                        c,
                    )?,
                }
            }
            Ok(())
        },
    )?;
    // An object outside the profile blocks each of its functions.
    if let Err(outside) = prepared {
        for function in &functions {
            visit(
                LibraryOutcome::Blocked {
                    function,
                    member: defined,
                    reason: FunctionBlock::Object(outside),
                },
                control,
            )?;
        }
    }
    Ok(())
}

fn summary_failure(
    function: &LibraryFunction,
    outcome: SummaryOutcome<()>,
    unavailable: &str,
    audit: bool,
) -> Option<SignatureAuditIncomplete> {
    let reason = match outcome {
        SummaryOutcome::Available(()) => return None,
        SummaryOutcome::LocalBudgetExceeded(budget) if audit => Error::new(
            ErrorCode::LocalBudgetExceeded(budget),
            "read-use function work budget exhausted",
        ),
        _ => Error::new(ErrorCode::Unavailable, unavailable),
    };
    Some(SignatureAuditIncomplete {
        function: function.clone(),
        reason,
    })
}

pub fn register_limit_reason(record: &RegisterAccess) -> Option<LimitReason> {
    let reads = match record {
        RegisterAccess::Observation { reads, .. } => reads.as_ref(),
        RegisterAccess::CallResult { reads, .. } => Some(reads),
        _ => None,
    };
    if reads.is_some_and(|r| {
        r.unknown
            .iter()
            .any(|r| r.limit == ReadLimitKind::WorkLimit)
    }) {
        Some(LimitReason::LocalBudget(LocalBudgetScope::ReadFlow))
    } else {
        None
    }
}

/// Every candidate memory address the functions `inputs` define access,
/// inside `ranges` when it is nonempty, with blocked functions and gaps.
pub fn register_accesses(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    ranges: &[ImageRegion],
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    emit: &mut dyn FnMut(&RegisterAccess, &mut Work) -> Result<()>,
) -> Result<(RegisterAccessSummary, AnalysisLimited)> {
    crate::registers::validate_ranges(ranges)?;
    let callees = crate::registers::Callees::capture(inputs, control)?;
    let mut input_limits = vec![AnalysisLimited::default(); inputs.len()];
    let mut summary = RegisterAccessSummary {
        flow_local_budget_functions: 0,
        summary_outcomes: SummaryOutcomeCounts::default(),
        rom_signature_summary_unavailable_reasons: SummaryUnavailableCounts::default(),
        signature_audit_incomplete_reasons: SummaryUnavailableCounts::default(),
        contract_narrowed_bits: 0,
        contract_may_narrowed_bits: 0,
        signature_conflicts: Vec::new(),
        rom_signature_diagnostics: Vec::new(),
        rom_signature_diagnostic_count: 0,
        rom_signature_summary_unavailable: Vec::new(),
        signature_audit_incomplete: Vec::new(),
        ranges: ranges.to_vec(),
        functions: 0,
        partial_functions: 0,
        partial_causes: PartialCauses::default(),
        blocked_functions: 0,
        gaps: 0,
        observations: 0,
        unresolved_addresses: 0,
        indexed_addresses: 0,
        summary_failure_results: AnalysisLimited::default(),
    };
    let mut visit = |outcome: LibraryOutcome<'_>, c: &mut Work| match outcome {
        LibraryOutcome::Analyzed(analyzed) => {
            if !assumptions.selects(analyzed.function.name.as_deref()) {
                input_limits
                    .get_mut(analyzed.function.input as usize)
                    // INVARIANT: an outcome's input is the position the
                    // analysis itself enumerated. Removed by an outcome that
                    // carries its input's limits.
                    .ok_or_else(|| {
                        Error::new(ErrorCode::Invariant, "analyzed function has no input")
                    })?
                    .function(&analyzed.limits);
                return Ok(());
            }
            let mut function_limits = analyzed.limits.clone();
            if let Some(outcome) = analyzed.summary_outcome {
                summary.summary_outcomes.record(outcome);
            }
            for (outcome, counts) in [
                (
                    analyzed.rom_signature_summary_outcome,
                    &mut summary.rom_signature_summary_unavailable_reasons,
                ),
                (
                    analyzed.signature_audit_outcome,
                    &mut summary.signature_audit_incomplete_reasons,
                ),
            ] {
                if let Some(outcome) = outcome {
                    counts.record(outcome);
                }
            }
            for (outcome, failures, reason, audit) in [
                (
                    analyzed.signature_audit_outcome,
                    &mut summary.signature_audit_incomplete,
                    "signature audit did not finish within its per-function budget",
                    true,
                ),
                (
                    analyzed.rom_signature_summary_outcome,
                    &mut summary.rom_signature_summary_unavailable,
                    "computed summary of an executable input unavailable within the original per-function budget",
                    false,
                ),
            ] {
                let Some(failure) = outcome
                    .and_then(|outcome| summary_failure(analyzed.function, outcome, reason, audit))
                else {
                    continue;
                };
                if let Some(SummaryOutcome::LocalBudgetExceeded(budget)) = outcome {
                    function_limits.result(&[LimitReason::LocalBudget(budget.scope)]);
                    summary
                        .summary_failure_results
                        .result(LimitReason::LocalBudget(budget.scope));
                }
                failures.push(failure);
            }
            for conflict in analyzed.conflicts {
                summary.signature_conflicts.push(conflict.clone());
            }
            for diagnostic in analyzed.rom_signature_diagnostics {
                summary.rom_signature_diagnostics.push(diagnostic.clone());
                summary.rom_signature_diagnostic_count += 1;
            }
            summary.functions += 1;
            summary.partial_functions += u64::from(!analyzed.complete());
            summary.partial_causes.add(analyzed.partial_causes(c)?);
            c.phase(RunPhase::AnalyzeValues)?;
            in_space!(analyzed.start, S => {
            let facts = function_facts::<S>(analyzed.function, analyzed.records, c)?;
            let mut reads = crate::registers::ReadObservations::new(
                &facts,
                analyzed.decoder,
                ranges,
                assumptions.abi,
                &callees,
                analyzed.function,
                analyzed.summaries,
                assumptions.call_results,
                assumptions.symbolic_stores,
            );
            crate::registers::observe(analyzed.records, &facts, ranges, c, &mut |o, c| {
                let stored = reads.stored(&o, c)?;
                let mask = o.mask.or_else(|| {
                    let FunctionRecord::MemoryAccess { .. } = o.fact else {
                        return None;
                    };
                    stored.as_deref().and_then(|stored| {
                        oer_analysis_blobray_analysis::registers::write_mask(o.width, stored)
                    })
                });
                summary.observations += 1;
                summary.unresolved_addresses += u64::from(o.address.is_none());
                summary.indexed_addresses += u64::from(o.indexed.is_some());
                let observation = RegisterAccess::Observation {
                    function: analyzed.function.clone(),
                    record: o.record,
                    fact: Box::new(o.fact.clone()),
                    address: o.address.map(oer_portable_values_address_space::Address::get),
                    alternative: o.alternative,
                    indexed: o.indexed,
                    mask,
                    stored,
                    reads: reads.reads(&o, c)?,
                };
                if let Some(reason) = register_limit_reason(&observation) {
                    function_limits.result(&[reason]);
                }
                emit(&observation, c)
            })?;
            reads.call_results(c, &mut |observation, c| {
                summary.observations += 1;
                if let Some(reason) = register_limit_reason(observation) {
                    function_limits.result(&[reason]);
                }
                emit(observation, c)
            })?;
            let [read_limit, stored_limit] = reads.local_budget_exhaustion();
            summary.flow_local_budget_functions += u64::from(read_limit || stored_limit);
            for exhausted in [read_limit, stored_limit] {
                if exhausted {
                    function_limits.event(LimitReason::LocalBudget(LocalBudgetScope::ReadFlow));
                }
            }
            input_limits
                .get_mut(analyzed.function.input as usize)
                // INVARIANT: as above, the input is one the analysis enumerated.
                .ok_or_else(|| Error::new(ErrorCode::Invariant, "analyzed function has no input"))?
                .function(&function_limits);
            let [direct, may] = reads.contract_narrowed_bits();
            summary.contract_narrowed_bits += direct;
            summary.contract_may_narrowed_bits += may;
            });
            Ok(())
        }
        LibraryOutcome::Blocked {
            function, reason, ..
        } => {
            if !assumptions.selects(function.name.as_deref()) {
                return Ok(());
            }
            summary.blocked_functions += 1;
            emit(
                &RegisterAccess::Blocked {
                    function: function.clone(),
                    reason,
                },
                c,
            )
        }
        LibraryOutcome::Gap {
            input,
            object,
            reason,
        } => {
            summary.gaps += 1;
            emit(
                &RegisterAccess::Gap {
                    input,
                    object: object.cloned(),
                    reason: reason.to_owned(),
                },
                c,
            )
        }
    };
    assumptions.validate()?;
    if assumptions.call_summaries {
        summaries::analyze(inputs, assumptions, &callees, decoders, control, &mut visit)?;
    } else {
        analyze_without_summaries(inputs, assumptions, decoders, control, &mut visit)?;
    }
    let mut limited = AnalysisLimited::default();
    for input in input_limits {
        // Function identities in separate inputs are disjoint. Summaries still
        // see the whole corpus; only their existing counters are folded here.
        limited.merge(&input);
    }
    Ok((summary, limited))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function() -> LibraryFunction {
        LibraryFunction {
            input: 0,
            symbol: SymbolId {
                object: ObjectId {
                    artifact: ArtifactId::of_bytes(b"object"),
                    location: ObjectLocation::Standalone,
                },
                table: SymbolTableKind::Static,
                table_section: 1,
                index: 1,
            },
            name: None,
        }
    }

    #[test]
    fn expression_limit_counts_round_trip_and_zero_keeps_existing_reports() {
        let mut causes = PartialCauses::default();
        let old = serde_json::to_value(causes).unwrap();
        assert!(old.get("expression_limits").is_none());
        assert_eq!(
            serde_json::from_value::<PartialCauses>(old).unwrap(),
            causes
        );
        causes.add(PartialCauses {
            expression_limits: 2,
            ..Default::default()
        });
        let encoded = serde_json::to_value(causes).unwrap();
        assert_eq!(encoded["expression_limits"], 2);
        assert_eq!(
            serde_json::from_value::<PartialCauses>(encoded).unwrap(),
            causes
        );
        assert_eq!(
            serde_json::to_value(SemanticGapReason::ExpressionLimit).unwrap(),
            "expression-limit"
        );
    }

    #[test]
    fn navigation_invariant_errors_name_the_physical_function_and_records() {
        let mut function = function();
        function.name = Some(b"mixed_targets".to_vec());
        let records = [1, 2].map(|value| FunctionRecord::CallInputs {
            offset: 0x40,
            registers: vec![AbstractValue::Constant { value }],
        });
        let error = match function_facts::<oer_portable_values_address_space::Section>(
            &function,
            &records,
            &mut Work::new(u64::MAX),
        ) {
            Err(error) => error,
            Ok(_) => panic!("duplicate inputs must fail"),
        };
        assert_eq!(error.code, ErrorCode::Invariant);
        for expected in [
            format!("function {:?}", function.symbol),
            "mixed_targets".into(),
            "class=call-inputs offset=0x40".into(),
            format!("first record[0]={:?}", records[0]),
            format!("second record[1]={:?}", records[1]),
        ] {
            assert!(error.message.contains(&expected), "{error}");
        }
    }

    fn causes(
        coverage: FunctionCoverage,
        complete: bool,
        records: &[FunctionRecord],
        c: &mut Work,
    ) -> Result<PartialCauses> {
        let function = function();
        AnalyzedFunction {
            limits: FunctionLimits::default(),
            start: CodeStart::Section(oer_portable_values_address_space::Address::new(0)),
            function: &function,
            member: None,
            records,
            decoder: &crate::sets::every_decoder(),
            coverage,
            semantics: SemanticSummary {
                complete,
                ..SemanticSummary::default()
            },
            jump_tables: &[],
            summaries: &NoSummaries,
            conflicts: &[],
            rom_signature_diagnostics: &[],
            summary_outcome: None,
            rom_signature_summary_outcome: None,
            signature_audit_outcome: None,
        }
        .partial_causes(c)
    }

    #[test]
    fn incomplete_audit_record_preserves_the_local_budget_reason() {
        let function = function();
        let budget = LocalBudgetExceeded {
            limit: 123_456,
            scope: LocalBudgetScope::SignatureAudit,
        };
        let failure = summary_failure(
            &function,
            SummaryOutcome::LocalBudgetExceeded(budget),
            "audit unavailable",
            true,
        )
        .expect("incomplete audit record");
        let encoded = serde_json::to_vec(&failure).expect("serialize report record");
        let recorded: SignatureAuditIncomplete =
            serde_json::from_slice(&encoded).expect("deserialize report record");
        assert_eq!(recorded.function, function);
        assert_eq!(
            recorded.reason,
            Error::new(
                ErrorCode::LocalBudgetExceeded(budget),
                "read-use function work budget exhausted",
            )
        );
    }

    #[test]
    fn each_semantic_gap_reason_names_its_cause_and_none_is_other() {
        let gap = |reason| FunctionRecord::SemanticGap { offset: 0, reason };
        let full = FunctionCoverage::default();
        assert_eq!(
            causes(full, true, &[], &mut Work::new(u64::MAX)).unwrap(),
            PartialCauses::default(),
            "a complete function has no cause"
        );
        assert_eq!(
            causes(
                full,
                false,
                &[
                    gap(SemanticGapReason::AlternativeLimit),
                    gap(SemanticGapReason::AlternativeLimit),
                    gap(SemanticGapReason::ExpressionLimit),
                    gap(SemanticGapReason::ExpressionLimit),
                    gap(SemanticGapReason::UnsupportedInstruction),
                ],
                &mut Work::new(u64::MAX)
            )
            .unwrap(),
            PartialCauses {
                value_limits: 1,
                expression_limits: 1,
                decoding: 1,
                ..PartialCauses::default()
            },
            "two gaps of one reason count the function once"
        );
        assert_eq!(
            causes(full, false, &[], &mut Work::new(u64::MAX)).unwrap(),
            PartialCauses {
                other: 1,
                ..PartialCauses::default()
            },
            "a partial function no named cause explains is never uncounted"
        );
        let exhausted = causes(
            full,
            false,
            &[gap(SemanticGapReason::OpaqueCall)],
            &mut crate::exhausted(),
        )
        .err()
        .unwrap();
        assert_eq!(exhausted.code, ErrorCode::ResourceLimited);
    }
}
