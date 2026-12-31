//! Candidate memory addresses one analyzed function accesses.
use crate::*;
use oer_analysis_blobray_analysis::navigation::Facts;
use oer_analysis_riscv_decode::Width;
use oer_portable_values_address_space::{Address, Image};
mod arguments;
mod callees;
pub(crate) use arguments::{CallKey, CallLinks, Calls};
pub(crate) use callees::{CallSites, Callees};

fn invalid(s: &str) -> Error {
    Error::new(ErrorCode::InvalidRequest, s)
}
/// One candidate address a function's record accesses.
pub(crate) struct Candidate<'a> {
    pub record: u64,
    pub fact: &'a FunctionRecord,
    /// The access's width, as the function's index holds it.
    pub width: Width,
    /// The exact data address the access reaches, where one is known.
    pub address: Option<Address<Image>>,
    pub alternative: Option<u8>,
    /// The progression of an unresolved address computed from one index.
    pub indexed: Option<IndexedAddress>,
    pub mask: Option<RegisterMask>,
}

/// Two lazy domains of one CFG engine supply selected read uses and stored
/// provenance, with independent function budgets.
pub(crate) struct ReadObservations<'f, 'a, S> {
    evaluator: oer_analysis_blobray_analysis::registers::ReadUsesEvaluator<'f, 'a, S>,
    provenance: oer_analysis_blobray_analysis::registers::StoredProvenanceEvaluator<'f, 'a, S>,
    facts: &'f Facts<'a, S>,
    decoder: &'f dyn FunctionSemantics,
    ranges: &'f [ImageRegion],
    abi: Option<CallAbi>,
    calls: callees::CallSites<'f, 'a, S>,
    callees: &'f Callees,
    function: &'f LibraryFunction,
    summaries: &'f dyn CallSummaries,
    links: Option<CallLinks>,
    result_names: &'f [String],
    result_sources: Vec<(u64, Reg)>,
    symbolic_stores: bool,
}

impl<'f, 'a, S> ReadObservations<'f, 'a, S> {
    #[expect(
        clippy::too_many_arguments,
        reason = "one function's facts and what names its registers"
    )]
    pub fn new(
        facts: &'f Facts<'a, S>,
        decoder: &'f dyn FunctionSemantics,
        ranges: &'f [ImageRegion],
        abi: Option<CallAbi>,
        callees: &'f Callees,
        function: &'f LibraryFunction,
        summaries: &'f dyn CallSummaries,
        result_names: &'f [String],
        symbolic_stores: bool,
    ) -> Self {
        Self {
            evaluator: oer_analysis_blobray_analysis::registers::ReadUsesEvaluator::new(facts),
            provenance: oer_analysis_blobray_analysis::registers::StoredProvenanceEvaluator::new(
                facts,
            ),
            facts,
            decoder,
            ranges,
            abi,
            calls: callees::CallSites::new(facts),
            callees,
            function,
            summaries,
            links: None,
            result_names,
            result_sources: Vec::new(),
            symbolic_stores,
        }
    }

    pub fn local_budget_exhaustion(&self) -> [bool; 2] {
        [
            self.evaluator.work_limited(),
            self.provenance.work_limited(),
        ]
    }
    pub fn contract_narrowed_bits(&self) -> [u64; 2] {
        self.evaluator.contract_narrowed_bits()
    }
    pub fn reads(&mut self, candidate: &Candidate<'_>, c: &mut Work) -> Result<Option<ReadUses>> {
        let fact = candidate.fact;
        if let FunctionRecord::MemoryAccess {
            offset,
            access:
                access @ (MemoryKind::Load
                | MemoryKind::LoadReserved
                | MemoryKind::FloatLoad
                | MemoryKind::Atomic),
            address,
            ..
        } = fact
        {
            self.analyze_reads(c)?;
            let mut reads = self.evaluator.reads(
                Address::of_field("memory access offset", *offset)?,
                address,
                candidate.width,
                *access,
                c,
            )?;
            for usage in &mut reads.uses {
                if let ReadSink::CallArgument { site, callee, .. } = &mut usage.sink {
                    *callee = self.calls.at(*site, self.function, self.callees, c)?;
                }
            }
            Ok(Some(reads))
        } else {
            Ok(None)
        }
    }
    fn prepare_links(&mut self, c: &mut Work) -> Result<()> {
        if self.links.is_none() {
            self.links = Some(CallLinks::new(self.facts, self.function, self.callees, c)?);
            if !self.result_names.is_empty() {
                for record in self.facts.records() {
                    c.checkpoint(1 + self.result_names.len() as u64)?;
                    if let FunctionRecord::CallInputs { offset, .. } = record
                        && let Some(callee) =
                            self.calls.at(*offset, self.function, self.callees, c)?
                        && callee
                            .name
                            .as_ref()
                            .is_some_and(|name| self.result_names.contains(name))
                    {
                        let contract = self
                            .links
                            .as_ref()
                            .and_then(|links| links.callee(*offset))
                            .and_then(|callee| self.summaries.summary(callee))
                            .and_then(|summary| summary.contract);
                        let words = contract.map_or(1, |contract| contract.results);
                        for register in result_registers(words) {
                            self.result_sources.push((*offset, register));
                        }
                    }
                }
                let len = self.result_sources.len();
                c.checkpoint(len as u64 * u64::from(len.max(1).ilog2() + 1))?;
                self.result_sources.sort_unstable();
            }
        }
        Ok(())
    }
    fn analyze_reads(&mut self, c: &mut Work) -> Result<()> {
        self.prepare_links(c)?;
        let links = self
            .links
            .as_ref()
            .ok_or_else(|| Error::new(ErrorCode::Integrity, "missing call links"))?;
        let summaries = self.summaries;
        self.evaluator.analyze(
            self.abi,
            self.decoder,
            &mut |address, width, c| selected_read(address, width, self.ranges, c),
            &SelectedCalls {
                calls: Calls { links, summaries },
                sources: &self.result_sources,
            },
            c,
        )?;
        Ok(())
    }
    pub fn call_results(
        &mut self,
        c: &mut Work,
        emit: &mut dyn FnMut(&RegisterAccess, &mut Work) -> Result<()>,
    ) -> Result<()> {
        if self.result_names.is_empty() {
            return Ok(());
        }
        self.prepare_links(c)?;
        if self.result_sources.is_empty() {
            return Ok(());
        }
        self.analyze_reads(c)?;
        for &(site, register) in self.result_sources.iter() {
            c.checkpoint(1)?;
            let callee = self
                .calls
                .at(site, self.function, self.callees, c)?
                .ok_or_else(|| Error::new(ErrorCode::Integrity, "missing selected callee"))?;
            let mut reads =
                self.evaluator
                    .result_reads(Address::of_field("call site", site)?, register, c)?;
            for usage in &mut reads.uses {
                if let ReadSink::CallArgument { site, callee, .. } = &mut usage.sink {
                    *callee = self.calls.at(*site, self.function, self.callees, c)?;
                }
            }
            emit(
                &RegisterAccess::CallResult {
                    function: self.function.clone(),
                    site,
                    callee: Box::new(callee),
                    register: register.number(),
                    arguments: crate::call_arguments::arguments(
                        self.facts,
                        Address::of_field("call site", site)?,
                        c,
                    )?,
                    reads,
                },
                c,
            )?;
        }
        Ok(())
    }
    pub fn stored(
        &mut self,
        candidate: &Candidate<'_>,
        c: &mut Work,
    ) -> Result<Option<Vec<StoredBits>>> {
        if !self.symbolic_stores && candidate.address.is_none() && candidate.indexed.is_none() {
            return Ok(None);
        }
        if let FunctionRecord::MemoryAccess {
            offset,
            access: MemoryKind::Store,
            address,
            value,
            ..
        } = candidate.fact
        {
            self.prepare_links(c)?;
            let links = self
                .links
                .as_ref()
                .ok_or_else(|| Error::new(ErrorCode::Integrity, "missing call links"))?;
            let summaries = self.summaries;
            self.provenance
                .analyze(self.abi, self.decoder, &Calls { links, summaries }, c)?;
            let mut stored = self.provenance.stored(
                Address::of_field("memory access offset", *offset)?,
                address,
                candidate.width,
                value.as_ref(),
                c,
            )?;
            // A same-word source follows the selected address alternative of
            // this store, even when its abstract address names several words.
            for run in &mut stored {
                if let StoredBitsSource::Load {
                    address,
                    same_word: true,
                    ..
                } = &mut run.source
                    && address.is_none()
                {
                    *address = candidate.address.map(Address::get);
                }
            }
            Ok(Some(stored))
        } else {
            Ok(None)
        }
    }
}

fn selected_read(
    address: &AbstractValue,
    width: u8,
    ranges: &[ImageRegion],
    c: &mut Work,
) -> Result<bool> {
    let mut selected = false;
    candidates(address, c, &mut |address, _, c| {
        c.checkpoint(ranges.len() as u64 + 1)?;
        selected |= address.is_none_or(|address| {
            ranges.is_empty()
                || ranges.iter().any(|range| {
                    u64::from(address) < range.end().unwrap_or(0)
                        && u64::from(range.start) < u64::from(address) + u64::from(width)
                })
        });
        Ok(())
    })?;
    Ok(selected)
}

type Observer<'a> = dyn FnMut(Candidate<'_>, &mut Work) -> Result<()> + 'a;

/// Every candidate address the analyzed function `records` access: memory
/// accesses with load dependencies and stored provenance supplied separately.
/// A resolved address outside every range of nonempty `ranges` is skipped.
/// An unresolved address is always kept; it carries its indexed progression
/// when it has one and, with nonempty `ranges`, the progression may reach a
/// range: its base lies in one, or its bounded index reaches one.
pub(crate) fn observe<'a, S>(
    records: &'a [FunctionRecord],
    facts: &Facts<'a, S>,
    ranges: &[ImageRegion],
    c: &mut Work,
    emit: &mut Observer<'_>,
) -> Result<()> {
    let mut indexed_addresses =
        oer_analysis_blobray_analysis::registers::IndexedAddresses::new(facts.expressions());
    let mut observe = |record: u64,
                       width: Width,
                       address: &'a AbstractValue,
                       mask: Option<RegisterMask>,
                       c: &mut Work| {
        let fact = &records[record as usize];
        let indexed = match indexed_addresses.address(address, c)? {
            Some(indexed) if in_ranges(&indexed, width, ranges, c)? => Some(indexed),
            _ => None,
        };
        candidates(address, c, &mut |resolved, alternative, c| {
            c.checkpoint(ranges.len() as u64 + 1)?;
            if let Some(resolved) = resolved
                && !ranges.is_empty()
                && !ranges.iter().any(|r| {
                    u64::from(resolved) < r.end().unwrap_or(0)
                        && u64::from(r.start) < u64::from(resolved) + u64::from(width.bytes())
                })
            {
                return Ok(());
            }
            emit(
                Candidate {
                    record,
                    fact,
                    width,
                    // The access's exact value, an address where it is used.
                    address: resolved.map(Address::new),
                    alternative,
                    indexed: if resolved.is_none() { indexed } else { None },
                    mask,
                },
                c,
            )
        })
    };
    facts.accesses(c, &mut |access, c| {
        observe(access.record, access.width, access.address, None, c)
    })?;
    Ok(())
}

/// Index values of a bounded progression checked against the ranges; a
/// longer bound is judged by its base alone.
const MAX_CHECKED_INDICES: u32 = 4096;

/// Whether the `width`-byte accesses of `indexed` may reach a range of
/// nonempty `ranges`: its base does, or, for a bound up to
/// [`MAX_CHECKED_INDICES`], the address at some index does.
fn in_ranges(
    indexed: &IndexedAddress,
    width: Width,
    ranges: &[ImageRegion],
    c: &mut Work,
) -> Result<bool> {
    let hits = |address: u32| {
        ranges.iter().any(|r| {
            u64::from(address) < r.end().unwrap_or(0)
                && u64::from(r.start) < u64::from(address) + u64::from(width.bytes())
        })
    };
    if ranges.is_empty() || hits(indexed.base) {
        return Ok(true);
    }
    match indexed.count {
        Some(count) if count <= MAX_CHECKED_INDICES => {
            c.checkpoint(u64::from(count) * (ranges.len() as u64 + 1))?;
            Ok((1..count).any(|i| hits(indexed.at(i).get())))
        }
        _ => Ok(false),
    }
}

/// Validate explicit candidate intervals: at most 256, each nonempty and
/// inside the address space.
pub(crate) fn validate_ranges(ranges: &[ImageRegion]) -> Result<()> {
    if ranges.len() > 256 || ranges.iter().any(|r| r.length == 0 || r.end().is_none()) {
        return Err(invalid(
            "register query requires at most 256 valid address intervals",
        ));
    }
    Ok(())
}

type CandidateSink<'a> = dyn FnMut(Option<u32>, Option<u8>, &mut Work) -> Result<()> + 'a;
fn candidates(value: &AbstractValue, c: &mut Work, emit: &mut CandidateSink<'_>) -> Result<()> {
    match value {
        AbstractValue::Constant { value } | AbstractValue::ImageAddress { address: value } => {
            emit(Some(*value), None, c)
        }
        AbstractValue::Alternatives { values } => {
            for (i, value) in values.values().iter().enumerate() {
                let address = match value {
                    ValueAlternative::Constant { value }
                    | ValueAlternative::ImageAddress { address: value } => Some(*value),
                    _ => None,
                };
                emit(address, Some(i as u8), c)?;
            }
            Ok(())
        }
        _ => emit(None, None, c),
    }
}

/// Query source selection wraps the same callee port; summaries remain unchanged.
struct SelectedCalls<'s> {
    calls: Calls<'s>,
    sources: &'s [(u64, Reg)],
}
impl<'s> oer_analysis_blobray_analysis::registers::CallAt<'s> for SelectedCalls<'s> {
    fn summary(&self, site: u64) -> Option<&'s CallSummary> {
        oer_analysis_blobray_analysis::registers::CallAt::summary(&self.calls, site)
    }
    fn current(&self) -> Option<&'s CallSummary> {
        oer_analysis_blobray_analysis::registers::CallAt::current(&self.calls)
    }
    fn result_sources(&self) -> &[(u64, Reg)] {
        self.sources
    }
}

/// The registers of a call's `words` result words, `a0` on: past the two the
/// ABI returns, a register the read flow refuses as no result.
fn result_registers(words: u8) -> impl Iterator<Item = Reg> {
    CallAbi::RiscvInteger
        .arguments()
        .into_iter()
        .take(usize::from(words))
}

#[cfg(test)]
mod result_tests {
    use super::*;

    #[test]
    fn a_call_s_result_words_are_its_registers_from_a0() {
        assert_eq!(result_registers(0).count(), 0);
        assert_eq!(result_registers(1).collect::<Vec<_>>(), [Reg::A0]);
        assert_eq!(result_registers(2).collect::<Vec<_>>(), [Reg::A0, Reg::A1]);
        assert_eq!(
            result_registers(3).map(Reg::number).collect::<Vec<_>>(),
            [10, 11, 12]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_analysis_riscv_decode::IntegerOp;

    const NODES: u32 = 40;

    /// `x0 = a0; x(i+1) = x(i) + x(i)` and a store of `value` to 0x20000.
    fn records(value: AbstractValue) -> Vec<FunctionRecord> {
        let mut records: Vec<FunctionRecord> = (0..NODES)
            .map(|id| FunctionRecord::Expression {
                id,
                offset: 0,
                expression: if id == 0 {
                    Expression::EntryRegister { register: 10 }
                } else {
                    Expression::Integer {
                        op: IntegerOp::Add,
                        left: AbstractValue::Expression { id: id - 1 },
                        right: AbstractValue::Expression { id: id - 1 },
                    }
                },
            })
            .collect();
        records.push(FunctionRecord::MemoryAccess {
            offset: 4,
            access: MemoryKind::Store,
            width: 4,
            address: AbstractValue::Constant { value: 0x20000 },
            value: Some(value),
            relocation: None,
        });
        records
    }

    /// The work `observe` spends over `records` with `ranges`.
    fn work(records: &[FunctionRecord], ranges: &[ImageRegion]) -> u64 {
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            records,
            &mut Work::new(u64::MAX),
        )
        .unwrap();
        let mut spent = Work::new(u64::MAX);
        observe(records, &facts, ranges, &mut spent, &mut |_, _| Ok(())).unwrap();
        spent.spent()
    }

    #[test]
    fn a_store_outside_the_ranges_evaluates_no_stored_bits() {
        let deep = records(AbstractValue::Expression { id: NODES - 1 });
        let flat = records(AbstractValue::Constant { value: 3 });
        let outside = [ImageRegion {
            start: 0x40000,
            length: 4,
        }];
        assert_eq!(
            work(&deep, &outside),
            work(&flat, &outside),
            "an excluded store's value is never walked"
        );
        let inside = [ImageRegion {
            start: 0x20000,
            length: 4,
        }];
        assert!(
            work(&deep, &inside) == work(&flat, &inside),
            "candidate discovery never evaluates stored expressions"
        );
    }

    /// The `(address, indexed)` of every candidate `observe` emits for a
    /// store to `(a0 & mask) << 4 + base` (no mask: `a0 << 4 + base`) and a
    /// store to the constant 0x20000, with `ranges`.
    fn indexed_candidates(
        mask: Option<u32>,
        base: u32,
        ranges: &[ImageRegion],
    ) -> Vec<(Option<u32>, Option<IndexedAddress>)> {
        let mut expressions = vec![Expression::EntryRegister { register: 10 }];
        if let Some(mask) = mask {
            expressions.push(Expression::Integer {
                op: IntegerOp::And,
                left: AbstractValue::Expression { id: 0 },
                right: AbstractValue::Constant { value: mask },
            });
        }
        let index = expressions.len() as u32 - 1;
        expressions.push(Expression::Integer {
            op: IntegerOp::Shl,
            left: AbstractValue::Expression { id: index },
            right: AbstractValue::Constant { value: 4 },
        });
        expressions.push(Expression::Integer {
            op: IntegerOp::Add,
            left: AbstractValue::Expression { id: index + 1 },
            right: AbstractValue::Constant { value: base },
        });
        let address = AbstractValue::Expression { id: index + 2 };
        let mut records: Vec<FunctionRecord> = expressions
            .into_iter()
            .enumerate()
            .map(|(id, expression)| FunctionRecord::Expression {
                id: id as u32,
                offset: 0,
                expression,
            })
            .collect();
        for address in [address, AbstractValue::Constant { value: 0x20000 }] {
            records.push(FunctionRecord::MemoryAccess {
                offset: 4,
                access: MemoryKind::Store,
                width: 4,
                address,
                value: Some(AbstractValue::Constant { value: 1 }),
                relocation: None,
            });
        }
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .unwrap();
        let mut candidates = Vec::new();
        observe(
            &records,
            &facts,
            ranges,
            &mut Work::new(u64::MAX),
            &mut |c, _| {
                candidates.push((c.address.map(Address::get), c.indexed));
                Ok(())
            },
        )
        .unwrap();
        candidates
    }

    #[test]
    fn ranges_keep_a_progression_that_may_reach_them_and_never_drop_its_access() {
        let element_one = [ImageRegion {
            start: 0x2010_f410,
            length: 4,
        }];
        let progression = |count| IndexedAddress {
            base: 0x2010_f400,
            stride: 0x10,
            count,
            parameter: count.is_none().then_some(0),
        };
        // A bounded index reaches the range at index one though its base
        // lies outside; the constant store outside the range is skipped.
        assert_eq!(
            indexed_candidates(Some(7), 0x2010_f400, &element_one),
            [(None, Some(progression(Some(8))))]
        );
        // An unbounded index is judged by its base: outside, the access stays
        // a plain unresolved one.
        assert_eq!(
            indexed_candidates(None, 0x2010_f400, &element_one),
            [(None, None)]
        );
        let base = [ImageRegion {
            start: 0x2010_f400,
            length: 4,
        }];
        assert_eq!(
            indexed_candidates(None, 0x2010_f400, &base),
            [(None, Some(progression(None)))]
        );
        // A bound beyond the checked indices is judged by its base too.
        assert_eq!(
            indexed_candidates(Some(0x1fff), 0x2010_f400, &element_one),
            [(None, None)]
        );
        // Without ranges every progression is kept; a resolved address never
        // carries one.
        assert_eq!(
            indexed_candidates(Some(7), 0x2010_f400, &[]),
            [(None, Some(progression(Some(8)))), (Some(0x20000), None)]
        );
    }
}
