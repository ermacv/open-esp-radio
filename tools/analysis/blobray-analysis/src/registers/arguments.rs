//! Argument summaries use the load-use CFG engine, with entry-register sources.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct ReturnedDependency {
    pub(super) register: u8,
    pub(super) dependency: ReadDependency,
}

/// Site resolution returns the shared model port's contract; this callback
/// does not produce or own callee facts.
pub trait CallAt<'s> {
    fn summary(&self, site: u64) -> Option<&'s CallSummary>;
    /// Explicit query sources, independent of callee summary production.
    fn result_sources(&self) -> &[(u64, u8)] {
        &[]
    }
    fn current(&self) -> Option<&'s CallSummary> {
        None
    }
}
impl<'s, F: Fn(u64) -> Option<&'s CallSummary>> CallAt<'s> for F {
    fn summary(&self, site: u64) -> Option<&'s CallSummary> {
        self(site)
    }
}

/// Origin of a contract audit, kept separate from the summary's ABI wiring.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArgumentSource {
    Entry(u8),
    MissingResult { site: u64, register: u8 },
}
type ObserveArgument<'v> = dyn FnMut(ArgumentSource, &ReadUse, &mut Work) -> Result<()> + 'v;

/// A compact, owned recipe for the same CFG pass. Capture drops borrowed
/// expression/address facts and keeps only lifted operations, stack/constant
/// atoms, edges and dispatch producers. No instruction bytes or records persist.
pub struct ArgumentProgram {
    instructions: Vec<ReadInstruction<'static>>,
    edges: Vec<ReadEdge>,
    dispatches: Vec<ReadDispatch>,
}
impl ArgumentProgram {
    pub fn capture(
        facts: &Facts<'_>,
        decoder: &dyn FunctionSemantics,
        c: &mut Work,
    ) -> Result<Self> {
        let mut evaluator = FlowEngine::<Reads>::new(facts);
        evaluator.prepare(decoder, &mut |_, _, _| Ok(false), c)?;
        let mut instructions = Vec::new();
        for node in evaluator.nodes.iter() {
            c.checkpoint(1)?;
            // The address is needed only for load/store identity, which is
            // irrelevant to entry sources. Its stack atom remains available.
            instructions.push(ReadInstruction {
                address: None,
                ..node.instruction
            });
        }
        Ok(Self {
            instructions,
            edges: evaluator.edges,
            dispatches: evaluator.dispatches,
        })
    }

    pub fn summarize(
        self,
        calls: &dyn CallAt<'_>,
        c: &mut Work,
    ) -> Result<SummaryOutcome<ArgumentSummary>> {
        let (limit, scope) = self.allowance(false);
        c.within(limit, scope, Counted::Charges, |work| {
            self.summarize_inner(calls, work, None, false, u32::MAX)
        })
    }

    pub fn summarize_observed(
        self,
        calls: &dyn CallAt<'_>,
        c: &mut Work,
        observe: &mut ObserveArgument<'_>,
    ) -> Result<SummaryOutcome<ArgumentSummary>> {
        let (limit, scope) = self.allowance(false);
        c.within(limit, scope, Counted::Charges, |work| {
            self.summarize_inner(calls, work, Some(observe), false, u32::MAX)
        })
    }

    /// A separate bounded audit tracks only the invalid entry words and absent
    /// results. Ordinary #317 summary production retains all eight entry sources.
    pub fn audit(
        self,
        calls: &dyn CallAt<'_>,
        c: &mut Work,
        observe: &mut ObserveArgument<'_>,
        entry_registers: u32,
    ) -> Result<SummaryOutcome<ArgumentSummary>> {
        let (limit, scope) = self.allowance(true);
        c.within(limit, scope, Counted::Charges, |work| {
            self.summarize_inner(calls, work, Some(observe), true, entry_registers)
        })
    }

    /// The allowance of one summary or audit, taken from its caller's work:
    /// its limit and the scope it names when it runs out.
    fn allowance(&self, audit: bool) -> (u64, LocalBudgetScope) {
        let scope = if audit {
            LocalBudgetScope::SignatureAudit
        } else {
            LocalBudgetScope::ArgumentSummary
        };
        (
            LocalLimit::of(scope).limit(self.instructions.len() as u64),
            scope,
        )
    }

    fn summarize_inner(
        self,
        calls: &dyn CallAt<'_>,
        work: &mut Work,
        mut observe: Option<&mut ObserveArgument<'_>>,
        audit_results: bool,
        entry_registers: u32,
    ) -> Result<SummaryOutcome<ArgumentSummary>> {
        if self.instructions.is_empty() {
            return Ok(SummaryOutcome::NoProof);
        }
        // Reading the facts is the operation's work, outside this allowance.
        let facts = work.outside(|operation| Facts::new(&[], operation))?;
        let mut evaluator = FlowEngine::<Reads>::new(&facts);
        evaluator.summary_mode = true;
        evaluator.audit_results = audit_results;
        evaluator.entry_registers = entry_registers;
        evaluator.edges = self.edges;
        evaluator.dispatches = self.dispatches;

        let result = (|| {
            for instruction in self.instructions.iter().copied() {
                work.checkpoint(1)?;
                evaluator.nodes.push(ReadNode {
                    instruction,
                    input: None,
                    queued: false,
                    unsettled: false,
                });
            }
            evaluator.solve(Some(CallAbi::RiscvInteger), calls, work)?;
            let mut consumed = [ArgumentConsumption::default(); 8];
            for source in evaluator.sources.iter() {
                let origin = match source.origin {
                    ReadOrigin::Entry(register) => ArgumentSource::Entry(register),
                    ReadOrigin::MissingResult { site, register } => {
                        ArgumentSource::MissingResult { site, register }
                    }
                    ReadOrigin::Load { .. } | ReadOrigin::CallResult { .. } => {
                        return Err(read_invariant());
                    }
                };
                let mut value = ArgumentConsumption::default();
                let mut event = source.event;
                while event != 0 {
                    work.checkpoint(1)?;
                    let entry = evaluator
                        .domain
                        .events
                        .get(event - 1)
                        .ok_or_else(read_invariant)?;
                    if let Some(observe) = observe.as_deref_mut() {
                        observe(origin, &entry.usage, work)?;
                    }
                    match entry.usage.precision {
                        ReadPrecision::Exact => value.exact |= entry.usage.bits,
                        ReadPrecision::May => value.may |= entry.usage.bits,
                    }
                    event = entry.next;
                }
                // Stack escape/unsupported dataflow remains consumption, never
                // a proof of an unused input. Structural gaps reject the recipe
                // in application before capture.
                value.may |= source.limits.iter().fold(0, |a, b| a | b);
                value.exact &= !value.may;
                if let ArgumentSource::Entry(register) = origin {
                    *consumed
                        .get_mut(usize::from(register - 10))
                        .ok_or_else(read_invariant)? = value;
                }
            }
            let mut returned = Vec::new();
            for item in evaluator.domain.returned.iter() {
                work.checkpoint(1)?;
                let ReadOrigin::Entry(argument) = evaluator
                    .sources
                    .get(item.dependency.source)
                    .ok_or_else(read_invariant)?
                    .origin
                else {
                    continue;
                };
                returned.push(ReturnedArgument {
                    argument,
                    register: item.register,
                    exact: item.dependency.exact,
                    may: item.dependency.may,
                    inverted: item.dependency.inverted,
                });
            }
            returned.sort_unstable_by_key(|r| (r.argument, r.register));
            Ok(ArgumentSummary { consumed, returned })
        })();
        match result {
            Ok(summary) => Ok(SummaryOutcome::Available(summary)),
            Err(Error {
                code: ErrorCode::LocalBudgetExceeded(reason),
                ..
            }) => Ok(SummaryOutcome::LocalBudgetExceeded(reason)),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_and_audit_apply_the_reported_formulas() {
        let report = AnalysisResources::new(
            AnalysisProfile::BlobrayCli,
            AnalysisProfile::BlobrayCli.limits(),
            AnalysisUsage::default(),
            AnalysisLimited::default(),
        );
        for instructions in [0, 1, 195, 196, 8192] {
            let mut program = returning();
            let instruction = *program.instructions.first().expect("return instruction");
            program.instructions.clear();
            for _ in 0..instructions {
                program.instructions.push(instruction);
            }
            for audit in [false, true] {
                let (limit, scope) = program.allowance(audit);
                let formula = report
                    .limits
                    .local
                    .iter()
                    .find(|limit| limit.scope == scope)
                    .expect("reported budget");
                assert_eq!(limit, formula.limit(instructions as u64));
            }
        }
    }

    fn returning() -> ArgumentProgram {
        let instructions = vec![ReadInstruction {
            site: 0,
            opaque: 0,
            operation: SemanticOp::None,
            branch: None,
            flow: InstructionFlow::Return { base: 1 },
            address: None,
            value: None,
            address_atom: ReadAtom::Unknown,
            source: None,
            arguments: false,
            call: false,
            dispatch: false,
            edge_start: 0,
            edge_end: 0,
        }];
        ArgumentProgram {
            instructions,
            edges: Vec::new(),
            dispatches: Vec::new(),
        }
    }

    #[test]
    fn return_contract_keeps_positions_without_consuming_entry_bits() {
        let SummaryOutcome::Available(summary) = returning()
            .summarize(&|_| None, &mut Work::new(u64::MAX))
            .expect("summary")
        else {
            panic!("complete summary")
        };
        assert!(summary.consumed.iter().all(|c| c.exact == 0 && c.may == 0));
        assert_eq!(summary.returned.len(), 2);
        for returned in summary.returned.iter() {
            assert_eq!(returned.argument, returned.register);
            assert_eq!(returned.exact, std::array::from_fn(|i| 1 << i));
            assert_eq!(returned.may, [0; 32]);
        }
        drop(summary);
    }

    #[test]
    fn a_failed_summary_s_work_releases_the_recipe() {
        let result = returning()
            .summarize(&|_| None, &mut Work::new(3))
            .expect_err("operation failure");
        assert_eq!(result.code, ErrorCode::ResourceLimited);
        let error = returning()
            .summarize(&|_| None, &mut crate::exhausted())
            .expect_err("cancellation propagates");
        assert_eq!(error.code, ErrorCode::ResourceLimited);
    }
    #[test]
    fn local_summary_and_audit_exhaustion_are_distinct_from_no_proof() {
        for audit in [false, true] {
            let program = returning();
            let mut caller = Work::new(u64::MAX);
            let (_, scope) = program.allowance(audit);
            let reason = LocalBudgetExceeded { limit: 1, scope };
            let outcome = caller
                .within(1, scope, Counted::Charges, |work| {
                    program.summarize_inner(&|_| None, work, None, audit, u32::MAX)
                })
                .expect("local degradation");
            assert_eq!(
                outcome.status(),
                SummaryOutcome::LocalBudgetExceeded(reason)
            );
            drop(outcome);
            assert!(matches!(
                returning()
                    .summarize(&|_| None, &mut caller)
                    .expect("next function"),
                SummaryOutcome::Available(_)
            ));
        }
        let empty = ArgumentProgram {
            instructions: Vec::new(),
            edges: Vec::new(),
            dispatches: Vec::new(),
        };
        assert_eq!(
            empty
                .summarize(&|_| None, &mut Work::new(u64::MAX))
                .expect("empty recipe")
                .status(),
            SummaryOutcome::NoProof
        );
    }

    #[test]
    fn parent_failures_inside_summary_and_audit_are_unchanged() {
        for audit in [false, true] {
            let mut c = Work::new(3);
            let program = returning();
            let result = if audit {
                program.audit(&|_| None, &mut c, &mut |_, _, _| Ok(()), u32::MAX)
            } else {
                program.summarize(&|_| None, &mut c)
            };
            assert_eq!(
                result.expect_err("parent failure").code,
                ErrorCode::ResourceLimited
            );
        }
    }
}
