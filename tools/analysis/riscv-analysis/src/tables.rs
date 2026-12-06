//! One research driver for indirect jumps through tables, shared by every
//! consumer of the value analysis.
//!
//! A first pass over a function locates its dispatches; a
//! [`JumpTableSource`] proves the entries of each table it can from the
//! build's facts, and the function is analyzed again following them, which
//! can reach a dispatch only a table's case leads to (a nested `switch`). A
//! pass is kept only while its own records prove again every table it
//! followed, unchanged, and more: then the records it emits are exactly
//! those the reported tables' jumps produced. A pass that proves the same
//! tables ends the search; one that loses or changes a table (a case label
//! jumping back into its dispatch block) means no table is proven, and the
//! function is reported from a pass that follows none, its dispatches
//! indirect gaps. Passes end within the function's dispatch count, every
//! pass charged to the same control.
use crate::{AnalysisSummary, FunctionInput, KnownJump, ResearchOptions, research_with_options};
use oer_tools_analysis_riscv_model::*;

/// The tables one pass over a function proves.
pub struct ProvenTables<T> {
    pub tables: Vec<T>,
}

impl<T> ProvenTables<T> {
    pub fn none() -> Self {
        Self { tables: Vec::new() }
    }
}

/// Where the entries of a function's jump tables come from: the facts of
/// one build, such as an object's relocations or an image's relocated
/// words and jump-table labels.
pub trait JumpTableSource {
    /// What the source proves of one table.
    type Table;

    /// Whether `earlier` and `later` prove the same table: the same jump
    /// through the same entries. What a table reports beyond them, such as
    /// a case value only a known index shows, may differ between passes.
    fn same(&self, earlier: &Self::Table, later: &Self::Table) -> bool;

    /// The tables the `records` of one pass over the function at `extent`
    /// prove: each a dispatch the records locate whose every followed entry
    /// the source proves and which lands inside `extent`.
    fn tables(
        &self,
        records: &[FunctionRecord],
        extent: CodeRange,
        control: &mut dyn RunControl,
    ) -> Result<ProvenTables<Self::Table>>;

    /// The jump the control-flow graph follows for `table`: its site and
    /// its distinct targets in ascending order.
    fn jump(&self, table: &Self::Table) -> KnownJump;
}

/// Collects one pass's records.
pub(crate) struct Buffer<'a>(pub(crate) &'a mut Vec<FunctionRecord>);

impl FunctionSink for Buffer<'_> {
    fn record(&mut self, record: &FunctionRecord, control: &mut dyn RunControl) -> Result<()> {
        control.checkpoint(1)?;
        self.0.push(record.clone());
        Ok(())
    }
}

/// [`crate::research`] of `input` following the jump tables `source` proves, as
/// the module describes. `input.jumps` are followed on every pass, such as
/// the dispatches a caller located otherwise; the source proves the rest.
/// Returns the summary of the reported pass and the tables it followed.
#[allow(clippy::too_many_arguments)]
pub fn research_following_tables<S: JumpTableSource + ?Sized>(
    input: FunctionInput<'_>,
    source: &S,
    decoder: &dyn FunctionSemantics,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    abi: Option<CallAbi>,
) -> Result<(AnalysisSummary, ProvenTables<S::Table>)> {
    research_following_tables_with_options(
        input,
        source,
        decoder,
        control,
        sink,
        ResearchOptions {
            abi,
            symbolic_spills: false,
            relocated_loads: false,
        },
    )
}

/// The same table-following driver with an explicit value-proof profile.
#[allow(clippy::too_many_arguments)]
pub fn research_following_tables_with_options<S: JumpTableSource + ?Sized>(
    input: FunctionInput<'_>,
    source: &S,
    decoder: &dyn FunctionSemantics,
    control: &mut dyn RunControl,
    sink: &mut dyn FunctionSink,
    options: ResearchOptions,
) -> Result<(AnalysisSummary, ProvenTables<S::Table>)> {
    let known = input.jumps;
    let pass = |jumps: &[KnownJump], control: &mut dyn RunControl, sink: &mut dyn FunctionSink| {
        research_with_options(
            FunctionInput { jumps, ..input },
            decoder,
            control,
            sink,
            options,
        )
    };
    let mut followed = ProvenTables::none();
    let mut records = Vec::new();
    let mut summary = pass(known, control, &mut Buffer(&mut records))?;
    let mut events = summary.limit_events;
    loop {
        let found = source.tables(&records, input.extent, control)?;
        let keeps = followed
            .tables
            .iter()
            .all(|table| found.tables.iter().any(|other| source.same(table, other)));
        if keeps && found.tables.len() == followed.tables.len() {
            for record in records.iter() {
                sink.record(record, control)?;
            }
            summary.limit_events = events;
            return Ok((summary, followed));
        }
        if !keeps {
            drop(records);
            let mut summary = pass(known, control, sink)?;
            for (total, new) in events.iter_mut().zip(summary.limit_events) {
                *total += new;
            }
            summary.limit_events = events;
            return Ok((summary, ProvenTables::none()));
        }
        // The pass's jumps: the caller's and the source's tables'.
        let mut jumps = Vec::new();
        jumps
            .try_reserve_exact(known.len() + found.tables.len())
            .map_err(|_| Error::new(ErrorCode::ResourceLimited, "jump allocation refused"))?;
        jumps.extend_from_slice(known);
        jumps.extend(found.tables.iter().map(|table| source.jump(table)));
        followed = found;
        records = Vec::new();
        summary = pass(&jumps, control, &mut Buffer(&mut records))?;
        for (total, new) in events.iter_mut().zip(summary.limit_events) {
            *total += new;
        }
    }
}
