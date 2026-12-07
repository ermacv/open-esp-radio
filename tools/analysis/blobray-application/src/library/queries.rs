//! Library queries share outcome accounting before projecting function facts.
use super::*;
use crate::{call_arguments, field, parameter_origins, references};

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
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
    visit: &mut Visit<'_>,
) -> Result<QuerySummary> {
    let mut summary = QuerySummary::default();
    summary.limited = analyze_library(inputs, assumptions, decoder, control, &mut |outcome, c| {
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
    offset: i64,
    width: Option<u8>,
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
    emit: &mut Emit<'_, FunctionResult<field::FieldAccessFunction>>,
) -> Result<FieldSummary> {
    let mut unknown_addresses = 0;
    let analysis = query(inputs, assumptions, decoder, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                unknown_addresses += field::unknown_addresses(analyzed.records);
                let facts = FunctionIndex::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                let accesses =
                    field::field_accesses(&facts, offset, width, assumptions.pointer_chains, c)?;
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
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
    emit: &mut Emit<'_, FunctionResult<call_arguments::CallingFunction>>,
) -> Result<QuerySummary> {
    let targets =
        references::Targets::capture(inputs, references::Names::Listed(symbols), control)?;
    query(inputs, assumptions, decoder, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                let facts = FunctionIndex::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                let sites = call_arguments::call_sites(&facts, symbols, &targets, c)?;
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
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
    emit: &mut Emit<'_, CallerResult>,
) -> Result<CallersSummary> {
    let targets =
        references::Targets::capture(inputs, references::Names::Listed(symbols), control)?;
    let mut stored = references::StoredScan::default();
    stored.scan_data(inputs, &targets, control)?;
    let analysis = query(inputs, assumptions, decoder, control, &mut |outcome, c| {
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
}

/// Every origin of parameter `a<parameter>` of `symbol`: one library
/// analysis indexes every direct call and every taken address, then the
/// walk follows the parameter outward ([`parameter_origins::origins`]).
/// With `stores`, also where every function named `symbol` stores the
/// parameter ([`parameter_origins::stores`]).
pub fn parameter_origins(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    question: &ParameterQuestion<'_>,
    decoder: &dyn FunctionSemantics,
    control: &mut Work,
) -> Result<ParameterOrigins> {
    let &ParameterQuestion {
        symbol,
        parameter,
        stores,
    } = question;
    let mut stored_parameter = stores.then(Vec::new);
    let targets = references::Targets::capture(inputs, references::Names::Every, control)?;
    let mut stored = references::StoredScan::default();
    stored.scan_data(inputs, &targets, control)?;
    let mut index = parameter_origins::CallIndex::default();
    let mut blocked = Vec::new();
    let analysis = query(inputs, assumptions, decoder, control, &mut |outcome, c| {
        match outcome {
            LibraryOutcome::Analyzed(analyzed) => {
                let facts = FunctionIndex::new(analyzed.records, RecordPolicy::Dictionary, c)?;
                index.define(analyzed.function);
                if let Some(found) = stored_parameter.as_mut()
                    && analyzed.function.name.as_deref() == Some(symbol.as_bytes())
                {
                    found.extend(parameter_origins::stores(
                        analyzed.function,
                        &facts,
                        parameter,
                        c,
                    )?);
                }
                for reference in
                    references::call_sites(analyzed.records, references::Names::Every, &targets, c)?
                {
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
                                offset: reference.site,
                                kind: reference.kind,
                                arguments: call_arguments::arguments(&facts, reference.site, c)?,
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
                stored.materialized(analyzed.function, analyzed.records, &targets, c)?;
            }
            LibraryOutcome::Blocked { function, .. } => {
                index.define(function);
                blocked.push(function.clone());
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
    let walked = parameter_origins::origins(&index, symbol.as_bytes(), parameter, control)?;
    Ok(ParameterOrigins {
        analysis,
        origins: walked.origins,
        shared: walked.shared,
        stores: stored_parameter,
        blocked,
        scan: stored.summary,
    })
}

#[cfg(test)]
mod tests;
