//! Library queries share outcome accounting before projecting function facts.
use super::*;
use crate::{call_arguments, field, parameter_origins, references};
use oer_analysis_riscv_decode::Width;
use oer_portable_values_address_space::{Address, Offset};

type Emit<'e, T> = dyn FnMut(&T, &mut Work) -> Result<()> + 'e;

/// Coverage of the whole query, independent of which functions matched.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QuerySummary {
    pub limited: AnalysisLimited,
    pub functions: u64,
    pub partial: u64,
    pub partial_causes: PartialCauses,
    pub blocked: u64,
    pub gaps: u64,
}

/// One selected function, or a function whose unknown behavior stays visible.
#[derive(Clone, Debug)]
pub enum FunctionResult<T> {
    Matched(T),
    Blocked {
        function: LibraryFunction,
        reason: FunctionBlock,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FieldSummary {
    pub analysis: QuerySummary,
    pub unknown_addresses: u64,
}

/// References from a function or candidate pointer storage. Neither storage
/// variant proves a call. All results are borrowed only during emission.
#[derive(Clone, Debug)]
pub enum CallerResult {
    Function(FunctionResult<references::Caller>),
    Stored(references::Stored),
}

#[derive(Clone, Debug, Default)]
pub struct CallersSummary {
    pub analysis: QuerySummary,
    pub scan: references::ScanSummary,
}

/// Count every outcome once, including functions with no selected result.
fn query(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    visit: &mut Visit<'_>,
) -> Result<QuerySummary> {
    let mut summary = QuerySummary::default();
    summary.limited =
        analyze_library(inputs, assumptions, decoders, control, &mut |outcome, c| {
            match &outcome {
                LibraryOutcome::Analyzed(analyzed) => {
                    summary.functions += 1;
                    summary.partial += u64::from(!analyzed.complete());
                    summary.partial_causes.add(analyzed.partial_causes(c)?);
                }
                LibraryOutcome::Blocked { .. } => summary.blocked += 1,
                LibraryOutcome::Gap { .. } => summary.gaps += 1,
            }
            visit(outcome, c)
        })?;
    Ok(summary)
}

/// Accesses whose root/path ends at `offset`, optionally selecting the width.
#[allow(clippy::too_many_arguments)]
pub fn field_accesses(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    offset: oer_portable_values_address_space::Displacement,
    width: Option<Width>,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    emit: &mut Emit<'_, FunctionResult<field::FieldAccessFunction>>,
) -> Result<FieldSummary> {
    let mut unknown_addresses = 0;
    let analysis = query(inputs, assumptions, decoders, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                unknown_addresses += field::unknown_addresses(analyzed.records);
                let accesses = in_space!(analyzed.start, S => {
                    let facts =
                        FunctionIndex::<S>::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                    field::field_accesses(&facts, offset, width, assumptions.pointer_chains, c)?
                });
                if !accesses.is_empty() {
                    emit(
                        &FunctionResult::Matched(field::FieldAccessFunction {
                            function: analyzed.function.clone(),
                            accesses,
                        }),
                        c,
                    )?;
                }
            }
            LibraryOutcome::Blocked {
                function, reason, ..
            } => emit(
                &FunctionResult::Blocked {
                    function: function.clone(),
                    reason,
                },
                c,
            )?,
            LibraryOutcome::Gap { .. } => {}
        }
        Ok(())
    })?;
    Ok(FieldSummary {
        analysis,
        unknown_addresses,
    })
}

/// Integer argument values at exact and may call sites of `symbols`.
#[allow(clippy::too_many_arguments)]
pub fn call_arguments(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    symbols: &[String],
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    emit: &mut Emit<'_, FunctionResult<call_arguments::CallingFunction>>,
) -> Result<QuerySummary> {
    let targets =
        references::Targets::capture(inputs, references::Names::Listed(symbols), control)?;
    query(inputs, assumptions, decoders, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                let sites = in_space!(analyzed.start, S => {
                    let facts =
                        FunctionIndex::<S>::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                    call_arguments::call_sites(&facts, symbols, &targets, c)?
                });
                if !sites.is_empty() {
                    emit(
                        &FunctionResult::Matched(call_arguments::CallingFunction {
                            function: analyzed.function.clone(),
                            sites,
                        }),
                        c,
                    )?;
                }
            }
            LibraryOutcome::Blocked {
                function, reason, ..
            } => emit(
                &FunctionResult::Blocked {
                    function: function.clone(),
                    reason,
                },
                c,
            )?,
            LibraryOutcome::Gap { .. } => {}
        }
        Ok(())
    })
}

/// Relocations, exact/may transfers and candidate pointer storage for `symbols`.
#[allow(clippy::too_many_arguments)]
pub fn callers(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    symbols: &[String],
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
    emit: &mut Emit<'_, CallerResult>,
) -> Result<CallersSummary> {
    let targets =
        references::Targets::capture(inputs, references::Names::Listed(symbols), control)?;
    let mut stored = references::StoredScan::default();
    stored.scan_data(inputs, &targets, control)?;
    let analysis = query(inputs, assumptions, decoders, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                let references = references::call_sites(
                    analyzed.records,
                    references::Names::Listed(symbols),
                    &targets,
                    c,
                )?;
                stored.materialized(analyzed.function, analyzed.records, &targets, c)?;
                if !references.is_empty() {
                    emit(
                        &CallerResult::Function(FunctionResult::Matched(references::Caller {
                            function: analyzed.function.clone(),
                            references,
                        })),
                        c,
                    )?;
                }
            }
            LibraryOutcome::Blocked {
                function, reason, ..
            } => emit(
                &CallerResult::Function(FunctionResult::Blocked {
                    function: function.clone(),
                    reason,
                }),
                c,
            )?,
            LibraryOutcome::Gap { .. } => {}
        }
        Ok(())
    })?;
    for reference in stored.references {
        emit(&CallerResult::Stored(reference), control)?;
    }
    Ok(CallersSummary {
        analysis,
        scan: stored.summary,
    })
}

/// What `parameter-origins` asks: parameter `a<parameter>` of `symbol`,
/// and whether the function's own stores of it are wanted.
#[derive(Clone, Copy, Debug)]
pub struct ParameterQuestion<'a> {
    pub symbol: &'a str,
    pub parameter: u8,
    pub stores: bool,
}

/// The origins of one parameter of one function, and what the analysis
/// could not see.
#[derive(Clone, Debug)]
pub struct ParameterOrigins {
    pub analysis: QuerySummary,
    pub origins: Vec<parameter_origins::Origin>,
    /// The names the walk joined that several functions define.
    pub shared: Vec<parameter_origins::SharedName>,
    /// The stores of the parameter in the function's own body, when asked.
    pub stores: Option<Vec<parameter_origins::Store>>,
    /// Functions that cannot be analyzed: their calls are unknown, so they
    /// may hold further sites.
    pub blocked: Vec<LibraryFunction>,
    pub scan: references::ScanSummary,
    /// Every declaration, with the stores seen that agree with it.
    pub declarations: Vec<crate::declarations::Checked>,
}

/// Every origin of parameter `a<parameter>` of `symbol`. The walk follows
/// the parameter outward ([`parameter_origins::origins`]) over an index of
/// the direct calls and taken addresses of the names it reached: each
/// library analysis indexes the names the walk last needed, starting with
/// `symbol`, until the walk needs none. The first analysis also names every
/// function's definition and the blocked functions, and, with `stores`,
/// where every function named `symbol` stores the parameter
/// ([`parameter_origins::stores`]); the coverage reported is its own.
pub fn parameter_origins(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    question: &ParameterQuestion<'_>,
    decoders: &dyn crate::sets::Decoders,
    control: &mut Work,
) -> Result<ParameterOrigins> {
    let &ParameterQuestion {
        symbol,
        parameter,
        stores,
    } = question;
    let mut index = parameter_origins::CallIndex::default();
    let mut blocked = Vec::new();
    let mut stored_parameter = stores.then(Vec::new);
    let mut names = BTreeSet::from([symbol.as_bytes().to_vec()]);
    let mut checks = crate::declarations::Checks::new(assumptions.declarations);
    let (analysis, scan) = index_pass(
        inputs,
        assumptions,
        decoders,
        &names,
        &mut index,
        Pass::First {
            symbol,
            parameter,
            blocked: &mut blocked,
            stores: stored_parameter.as_mut(),
            checks: &mut checks,
        },
        control,
    )?;
    // A declaration the image's stores contradict refuses the answer.
    let declarations = checks.finish()?;
    loop {
        index.indexed(core::mem::take(&mut names));
        match parameter_origins::origins(&index, symbol.as_bytes(), parameter, control)? {
            parameter_origins::Reach::Walked(walked) => {
                return Ok(ParameterOrigins {
                    analysis,
                    origins: walked.origins,
                    shared: walked.shared,
                    stores: stored_parameter,
                    blocked,
                    scan,
                    declarations,
                });
            }
            parameter_origins::Reach::Needs(needed) => names = needed,
        }
        index_pass(
            inputs,
            assumptions,
            decoders,
            &names,
            &mut index,
            Pass::Later,
            control,
        )?;
    }
}

/// What one indexing analysis gathers beside the calls of its names.
enum Pass<'p, 'd> {
    /// The first: every definition, the blocked functions and the stores.
    First {
        symbol: &'p str,
        parameter: u8,
        blocked: &'p mut Vec<LibraryFunction>,
        stores: Option<&'p mut Vec<parameter_origins::Store>>,
        checks: &'p mut crate::declarations::Checks<'d>,
    },
    Later,
}

/// One library analysis that indexes every direct call and taken address
/// of `names`.
fn index_pass(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    decoders: &dyn crate::sets::Decoders,
    names: &BTreeSet<Vec<u8>>,
    index: &mut parameter_origins::CallIndex,
    mut pass: Pass<'_, '_>,
    control: &mut Work,
) -> Result<(QuerySummary, references::ScanSummary)> {
    let reached = references::Names::Reached(names);
    let targets = references::Targets::capture(inputs, reached, control)?;
    let mut stored = references::StoredScan::default();
    stored.scan_data(inputs, &targets, control)?;
    let analysis = query(inputs, assumptions, decoders, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                in_space!(analyzed.start, S => {
                let facts = FunctionIndex::<S>::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                let read = crate::declarations::read(analyzed.records, c)?;
                if let Pass::First {
                    symbol,
                    parameter,
                    stores,
                    checks,
                    ..
                } = &mut pass
                {
                    index.define(analyzed.function);
                    checks.function(analyzed.function, analyzed.records, &facts, c)?;
                    if let Some(found) = stores
                        && analyzed.function.name.as_deref() == Some(symbol.as_bytes())
                    {
                        found.extend(parameter_origins::stores(
                            analyzed.function,
                            &facts,
                            *parameter,
                            c,
                        )?);
                    }
                }
                for reference in references::call_sites(analyzed.records, reached, &targets, c)? {
                    let call = match reference.kind {
                        references::Kind::Transfer | references::Kind::TransferMay => true,
                        references::Kind::Relocation => matches!(
                            reference.relocation_kind,
                            Some(ReferenceKind::Call | ReferenceKind::Branch)
                        ),
                        references::Kind::StoredWord | references::Kind::Materialized => false,
                    };
                    if call {
                        index.call(
                            reference.target,
                            parameter_origins::Edge {
                                caller: analyzed.function.clone(),
                                offset: Offset::of_field("call site", reference.site)?,
                                kind: reference.kind,
                                arguments: call_arguments::arguments(
                                    &facts,
                                    Address::of_field("call site", reference.site)?,
                                    c,
                                )?,
                                declarations: read.clone(),
                            },
                        );
                    } else {
                        index.take(
                            reference.target,
                            parameter_origins::Taken::Relocation {
                                function: analyzed.function.clone(),
                                offset: reference.offset,
                            },
                        );
                    }
                }
                });
                stored.materialized(analyzed.function, analyzed.records, &targets, c)?;
            }
            LibraryOutcome::Blocked { function, .. } => {
                if let Pass::First { blocked, .. } = &mut pass {
                    index.define(function);
                    blocked.push(function.clone());
                }
            }
            LibraryOutcome::Gap { .. } => {}
        }
        Ok(())
    })?;
    for reference in stored.references {
        let name = match &reference {
            references::Stored::StoredWord { destination, .. }
            | references::Stored::Materialized { destination, .. } => destination.name.clone(),
        };
        index.take(name, parameter_origins::Taken::Stored { stored: reference });
    }
    Ok((analysis, stored.summary))
}

#[cfg(test)]
mod tests;
