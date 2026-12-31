//! Vendor-use policy for typed register accesses. Expression selection
//! masks are deliberately not evidence of read use.
use super::{DeclaredWord, Function, Region, Target, region_of};
use crate::Result;
use oer_analysis_blobray_application::{
    library::{Assumptions, ParameterRoot},
    parameter_origins::{Leaf, Origin, Site, Stop, Walked},
};
use oer_analysis_blobray_domain::{
    IndexedAddress, ReadPrecision, ReadUses, RegisterAccess, RegisterAccessSummary, RegisterMask,
    RegisterMaskKind, StoredBits, StoredBitsSource,
};
use oer_analysis_riscv_model::{ArtifactId, CallAbi, FunctionRecord, MemoryKind, ReadOnlyWindow};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

mod read_policy;
#[cfg(test)]
mod tests;

/// Evidence retained for one access at one candidate address. Masks here
/// refer to bit positions in the containing MMIO word.
#[derive(Clone, Debug, Serialize)]
pub struct Evidence {
    pub function: Function,
    pub symbol: serde_json::Value,
    pub record: u64,
    pub site: u64,
    pub bits: u32,
    pub reason: String,
}

/// All observations of one word, including uncertainty in any observation.
/// Used and unknown masks may overlap across different observations.
#[derive(Debug, Serialize)]
pub struct Word {
    pub address: u32,
    pub region: String,
    pub registers: Vec<String>,
    pub declared_bits: u32,
    pub opaque_bits: u32,
    pub reserved_bits: u32,
    pub reserved_sources: BTreeMap<String, u32>,
    pub loads: usize,
    pub stores: usize,
    pub indexed: usize,
    pub whole_word: bool,
    pub functions: BTreeSet<Function>,
    pub cited: bool,
    pub observed_bits: u32,
    pub used_bits: u32,
    pub exact_bits: u32,
    pub may_bits: u32,
    pub may_only_bits: u32,
    pub diagnostic_bits: u32,
    pub violation_bits: u32,
    pub reserved_violation_bits: u32,
    pub absent_violation_bits: u32,
    pub unknown_bits: u32,
    /// The bits without a field that only a use of the word whole reaches ([`takes_the_word_whole`]): no violation, for
    /// such a use names no bit.
    pub whole_word_bits: u32,
    /// Observed only as preserved, unused, diagnostic, equal to known reset or by a use of the word whole.
    /// These are relative to this corpus; coverage gaps still apply.
    pub inactive_bits: u32,
    pub uses: Vec<Evidence>,
    pub unknown: Vec<Evidence>,
    pub diagnostics: Vec<Evidence>,
    /// The uses of the word whole.
    pub whole: Vec<Evidence>,
}

/// An address the corpus cannot place, or cannot enumerate completely.
#[derive(Debug, Serialize)]
pub struct AddressLimit {
    pub function: Function,
    pub symbol: serde_json::Value,
    pub record: u64,
    pub target: Option<IndexedAddress>,
    pub compared_addresses: usize,
}

/// An access whose index is not known, bounded or not, and the bits without a field that it would use in the declared words on the
/// way of its progression. It is shown to reach none of those words, so they are no violation. A word that the vendor
/// does reach by such an index is told by its row alone.
#[derive(Debug, Serialize)]
pub struct UnboundIndex {
    pub function: Function,
    pub symbol: serde_json::Value,
    pub record: u64,
    /// The access's offset in its function.
    pub site: u64,
    pub target: IndexedAddress,
    /// The values that its callers give it, where it is a parameter of the function: the words that they reach are
    /// proven, and compared as any other.
    pub known: BTreeSet<u32>,
    /// Why there may be others.
    pub stops: BTreeSet<String>,
    /// The words on its way that no array of the model gives to the progression: each of a small bound, else the
    /// declared ones.
    pub run_words: usize,
    /// Of them those with a used bit that has no field, and the bits.
    pub without_field: BTreeMap<u32, u32>,
}

/// One pinned input, named by its role and the digest of the analyzed bytes.
#[derive(Clone, Debug, Serialize)]
pub struct Input {
    pub role: String,
    pub sha256: ArtifactId,
    /// The ISA string its record reads it by where it declares no
    /// architecture.
    pub isa: Option<String>,
}

/// The inputs and assumptions of the same in-process analysis as its summary.
#[derive(Debug, Serialize)]
pub struct Corpus {
    pub inputs: Vec<Input>,
    pub abi: Option<CallAbi>,
    pub call_summaries: bool,
    pub read_only: Vec<ReadOnlyWindow>,
    pub summary: RegisterAccessSummary,
}

/// The inputs, assumptions and analysis coverage are copied from Blobray,
/// so a list of violations never implies coverage of an entire vendor.
#[derive(Debug, Serialize)]
pub struct Report {
    pub corpus: Corpus,
    pub words: Vec<Word>,
    pub address_limits: Vec<AddressLimit>,
    pub unbound_indices: Vec<UnboundIndex>,
    pub coverage_gaps: Vec<RegisterAccess>,
    pub resolved_indexed_reads: read_policy::Accounting,
    pub all_reads: read_policy::Accounting,
}

/// The native inventory run's name in its report.
pub const PROFILE: &str = "register-inventory";

/// The work the native inventory run may spend: 10¹⁰ units, a bound on a run
/// rather than a measured need.
pub const LIMITS: oer_analysis_riscv_model::OperationLimits =
    oer_analysis_riscv_model::OperationLimits {
        work_units: 10_000_000_000,
    };

/// The chip's IDF function contracts, relative to the repository root, which
/// the native run always loads: `cargo registers signatures` makes them.
pub fn signatures_file(chip: &str) -> String {
    format!("target/register-signatures/{chip}/idf-function-signatures.toml")
}

impl Report {
    /// Keep the inventory's cited-function priority without treating a
    /// citation as evidence of any particular bit's use.
    pub fn prioritize(&mut self, cited: &BTreeSet<Function>) {
        for word in &mut self.words {
            word.cited = word
                .functions
                .iter()
                .any(|function| cited.contains(function));
        }
        self.words.sort_by_key(|word| {
            (
                !word.cited,
                word.violation_bits == 0,
                word.unknown_bits == 0,
                std::cmp::Reverse(word.functions.len()),
                word.address,
            )
        });
    }

    pub fn violations(&self) -> usize {
        self.words
            .iter()
            .filter(|word| word.violation_bits != 0)
            .count()
    }

    pub fn render(&self, chip: &str) -> String {
        let summary = &self.corpus.summary;
        let mut text = format!(
            "Vendor bit-use check of {chip}: {} words with used reserved or absent bits\n  {} compared words; {} words with unknown bits\n  functions {} partial {} blocked {} gaps {} unresolved {} indexed {}\n  register-accesses; ABI {:?}; call_summaries {}\n",
            self.violations(),
            self.words.len(),
            self.words
                .iter()
                .filter(|word| word.unknown_bits != 0)
                .count(),
            summary.functions,
            summary.partial_functions,
            summary.blocked_functions,
            summary.gaps,
            summary.unresolved_addresses,
            summary.indexed_addresses,
            self.corpus.abi,
            self.corpus.call_summaries,
        );
        text.push_str(&format!(
            "  signature-narrowed {} bits; computed-May-narrowed {} bits\n",
            summary.contract_narrowed_bits, summary.contract_may_narrowed_bits
        ));
        text.push_str(&format!(
            "  signature conflicts {} (analysis completed; conflicting results are diagnostic)\n",
            summary.signature_conflicts.len()
        ));
        text.push_str(&format!(
            "  incomplete signature audits {}\n",
            summary.signature_audit_incomplete.len()
        ));
        text.push_str(&format!(
            "  local flow budget functions {}; summaries: available {}, no proof {}, local budget {}\n",
            summary.flow_local_budget_functions,
            summary.summary_outcomes.available,
            summary.summary_outcomes.no_proof,
            summary.summary_outcomes.local_budget,
        ));
        for (name, counts) in [
            (
                "unavailable ROM summaries",
                summary.rom_signature_summary_unavailable_reasons,
            ),
            (
                "incomplete signature audits",
                summary.signature_audit_incomplete_reasons,
            ),
        ] {
            text.push_str(&format!(
                "  {name}: no proof {}; local budget {}\n",
                counts.no_proof, counts.local_budget
            ));
        }
        text.push_str(&format!(
            "  ROM/header diagnostics {} (contracts do not apply to linked bodies; {} unavailable computed ROM summaries)\n",
            summary.rom_signature_diagnostic_count,
            summary.rom_signature_summary_unavailable.len()
        ));
        for failure in &summary.rom_signature_summary_unavailable {
            text.push_str(&format!(
                "  UNAVAILABLE ROM SUMMARY {}: {}\n",
                String::from_utf8_lossy(failure.function.name.as_deref().unwrap_or(b"?")),
                failure.reason
            ));
        }
        for diagnostic in &summary.rom_signature_diagnostics {
            text.push_str(&format!(
                "  ROM/HEADER {}: signature {} ({}), a{} -> {:?}, bits {:#010x}, {:?}\n",
                String::from_utf8_lossy(diagnostic.function.name.as_deref().unwrap_or(b"?")),
                diagnostic.signature,
                diagnostic.declaration,
                diagnostic.register.saturating_sub(10),
                diagnostic.usage.sink,
                diagnostic.usage.bits,
                diagnostic.usage.precision
            ));
        }
        for failure in &summary.signature_audit_incomplete {
            text.push_str(&format!(
                "  INCOMPLETE SIGNATURE AUDIT {}: {}\n",
                String::from_utf8_lossy(failure.function.name.as_deref().unwrap_or(b"?")),
                failure.reason
            ));
        }
        for conflict in &summary.signature_conflicts {
            text.push_str(&format!(
                "  SIGNATURE CONFLICT {}\n",
                conflict.description()
            ));
        }
        text.push_str(&format!(
            "  reserved-used {} words / {} bits; absent-used {} words / {} bits\n",
            self.words
                .iter()
                .filter(|word| word.reserved_violation_bits != 0)
                .count(),
            self.words
                .iter()
                .map(|word| word.reserved_violation_bits.count_ones())
                .sum::<u32>(),
            self.words
                .iter()
                .filter(|word| word.absent_violation_bits != 0)
                .count(),
            self.words
                .iter()
                .map(|word| word.absent_violation_bits.count_ones())
                .sum::<u32>(),
        ));
        text.push_str(&format!(
            "  taken whole, which names no bit and is no violation: {} words\n",
            self.words
                .iter()
                .filter(|word| word.whole_word_bits != 0)
                .count(),
        ));
        text.push_str(&format!(
            "  an index that is not known, which reaches no word for certain and is no violation: {} accesses\n",
            self.unbound_indices.len(),
        ));
        // The name, the limit and the chip's IDF contracts are what the
        // native run used (`inventory::run`).
        let mut command = format!(
            "  Reproduce JSON: cargo blobray --format json register-accesses --analysis-profile {} --max-work-units {} --signatures {}",
            PROFILE,
            LIMITS.work_units,
            signatures_file(chip),
        );
        if let Some(CallAbi::RiscvInteger) = self.corpus.abi {
            command.push_str(" --abi riscv-integer");
        }
        if self.corpus.call_summaries {
            command.push_str(" --call-summaries");
        }
        for window in &self.corpus.read_only {
            command.push_str(&format!(
                " --read-only {:#x}:{:#x}",
                window.start, window.length
            ));
        }
        for input in &self.corpus.inputs {
            command.push_str(&format!(
                " --input {}=pin:{chip}/{}",
                input.role, input.role
            ));
            if let Some(isa) = &input.isa {
                command.push_str(&format!(" --isa {}={isa}", input.role));
            }
        }
        for range in &summary.ranges {
            command.push_str(&format!(" --range {:#x}:{:#x}", range.start, range.length));
        }
        text.push_str(&command);
        text.push('\n');
        text.push_str("  Corpus: every function of the listed pinned vendor binaries; static may-accesses in owned MMIO ranges.\n  Excludes firmware outputs, non-binary sources, accesses outside these ranges, and RAM layouts.\n  Blocked/gap code and unresolved addresses cannot establish absence; large/unbounded indexed accesses compare only the declared array of their stride that holds their base; the other declared words on their way are listed under UNBOUND INDEX.\n  Named diagnostic calls in the cited fixed list do not count as use; all other sinks and Exact/May do. Read-selection does not. A use of more than half of a word at once names no bit and is listed apart. Unknown is neither use nor absence.\n");
        self.resolved_indexed_reads
            .render(&mut text, "resolved/indexed MMIO");
        self.all_reads
            .render(&mut text, "all observations including unresolved");
        for input in &self.corpus.inputs {
            text.push_str(&format!("  input {} sha256 {}\n", input.role, input.sha256));
        }
        for range in &summary.ranges {
            text.push_str(&format!("  range {}\n", serde_json::json!(range)));
        }
        text.push_str(&format!(
            "  partial causes: {}\n",
            serde_json::json!(summary.partial_causes)
        ));
        for word in self.words.iter().filter(|word| word.violation_bits != 0) {
            text.push_str(&format!(
                "\nVIOLATION 0x{:08x} {} [{}] reserved-used 0x{:08x}; absent-used 0x{:08x}; used 0x{:08x} declared 0x{:08x}{}\n",
                word.address, word.region, word.registers.join(", "),
                word.reserved_violation_bits, word.absent_violation_bits, word.used_bits, word.declared_bits, if word.cited { " cited" } else { "" },
            ));
            for (source, mask) in &word.reserved_sources {
                if mask & word.reserved_violation_bits != 0 {
                    text.push_str(&format!(
                        "  RESERVED SOURCE {source} bits {:#010x}\n",
                        mask & word.reserved_violation_bits
                    ));
                }
            }
            for evidence in word
                .uses
                .iter()
                .filter(|e| e.bits & word.violation_bits != 0)
            {
                render_evidence(&mut text, evidence);
            }
        }
        for word in self.words.iter().filter(|word| word.whole_word_bits != 0) {
            text.push_str(&format!(
                "\nWHOLE WORD 0x{:08x} {} [{}] bits without a field 0x{:08x} declared 0x{:08x}{}\n",
                word.address,
                word.region,
                word.registers.join(", "),
                word.whole_word_bits,
                word.declared_bits,
                if word.cited { " cited" } else { "" },
            ));
            for evidence in word
                .whole
                .iter()
                .filter(|e| e.bits & word.whole_word_bits != 0)
            {
                render_evidence(&mut text, evidence);
            }
        }
        for index in &self.unbound_indices {
            text.push_str(&format!(
                "\nUNBOUND INDEX {}::{} record {} site {:#x}: {:#010x} {} {:#x} * {}{}\n    symbol: {}\n",
                index.function.0,
                index.function.1,
                index.record,
                index.site,
                index.target.base,
                if index.target.stride < 0 { '-' } else { '+' },
                index.target.stride.unsigned_abs(),
                index
                    .target
                    .parameter
                    .map_or_else(|| "index".to_owned(), |parameter| format!("a{parameter}")),
                index
                    .target
                    .count
                    .map_or_else(String::new, |count| format!(", below {count}")),
                index.symbol,
            ));
            if !index.known.is_empty() {
                text.push_str(&format!("  known values: {:?}\n", index.known));
            }
            for stop in &index.stops {
                text.push_str(&format!("  not known: {stop}\n"));
            }
            text.push_str(&format!(
                "  {} of the {} words on its way have a used bit without a field:",
                index.without_field.len(),
                index.run_words,
            ));
            for (word, bits) in &index.without_field {
                text.push_str(&format!(" {word:#010x}:{bits:#010x}"));
            }
            text.push('\n');
        }
        for word in self.words.iter().filter(|word| word.may_only_bits != 0) {
            text.push_str(&format!(
                "\nMAY ONLY 0x{:08x} {} [{}] bits 0x{:08x}\n",
                word.address,
                word.region,
                word.registers.join(", "),
                word.may_only_bits
            ));
        }
        for word in self.words.iter().filter(|word| word.unknown_bits != 0) {
            text.push_str(&format!(
                "\nUNKNOWN 0x{:08x} {} [{}] bits 0x{:08x}{}\n",
                word.address,
                word.region,
                word.registers.join(", "),
                word.unknown_bits,
                if word.cited { " cited" } else { "" },
            ));
            for evidence in &word.unknown {
                render_evidence(&mut text, evidence);
            }
        }
        for limit in &self.address_limits {
            text.push_str(&format!(
                "\nADDRESS LIMIT {}::{} record {} {:?}; {} candidate addresses compared\n  symbol: {}\n",
                limit.function.0,
                limit.function.1,
                limit.record,
                limit.target,
                limit.compared_addresses, limit.symbol,
            ));
        }
        for gap in &self.coverage_gaps {
            text.push_str(&format!("\nCOVERAGE GAP {}\n", serde_json::json!(gap)));
        }
        text
    }
}

fn render_evidence(text: &mut String, evidence: &Evidence) {
    text.push_str(&format!(
        "  {}::{} record {} site {:#x} bits {:#010x}: {}\n    symbol: {}\n",
        evidence.function.0,
        evidence.function.1,
        evidence.record,
        evidence.site,
        evidence.bits,
        evidence.reason,
        evidence.symbol,
    ));
}

/// Fold each typed record directly into compared words and coverage limits.
/// The corpus itself is never retained.
pub struct Accumulator<'a> {
    policy: read_policy::Policy,
    inputs: &'a [Input],
    assumptions: Assumptions<'a>,
    regions: &'a [Region],
    declared: &'a BTreeMap<u32, DeclaredWord>,
    arrays: &'a [Vec<u32>],
    words: BTreeMap<u32, Word>,
    address_limits: Vec<AddressLimit>,
    /// Each with its access, until [`Accumulator::settle`].
    unbound_indices: Vec<(RegisterAccess, UnboundIndex)>,
    coverage_gaps: Vec<RegisterAccess>,
    all_reads: read_policy::Accounting,
    resolved_indexed_reads: read_policy::Accounting,
}

impl<'a> Accumulator<'a> {
    pub fn new(
        chip: &str,
        inputs: &'a [Input],
        assumptions: Assumptions<'a>,
        regions: &'a [Region],
        declared: &'a BTreeMap<u32, DeclaredWord>,
        arrays: &'a [Vec<u32>],
    ) -> Result<Self> {
        let policy = read_policy::Policy::for_chip(chip)?;
        if declared
            .values()
            .any(|word| word.reserved.values().any(|mask| mask & word.fields != 0))
        {
            return Err("declared field overlaps cited reserved bits".into());
        }
        Ok(Self {
            policy,
            inputs,
            assumptions,
            regions,
            declared,
            arrays,
            words: BTreeMap::new(),
            address_limits: Vec::new(),
            unbound_indices: Vec::new(),
            coverage_gaps: Vec::new(),
            all_reads: read_policy::Accounting::default(),
            resolved_indexed_reads: read_policy::Accounting::default(),
        })
    }

    /// The parameters whose callers may say what an unbound index is.
    pub fn parameters(&self) -> Vec<ParameterRoot> {
        self.unbound_indices
            .iter()
            .filter_map(|(access, index)| {
                let RegisterAccess::Observation { function, .. } = access else {
                    return None;
                };
                Some((function.name.clone()?, index.target.parameter?))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Tell each unbound index by the values that its callers give it. The word that a value reaches is proven and
    /// compared as any other. An index whose every value is known is unbound no longer.
    pub fn settle(&mut self, origins: &BTreeMap<ParameterRoot, Walked>) -> Result<()> {
        for (access, mut index) in std::mem::take(&mut self.unbound_indices) {
            let walked = match &access {
                RegisterAccess::Observation { function, .. } => function
                    .name
                    .clone()
                    .zip(index.target.parameter)
                    .and_then(|root| origins.get(&root)),
                _ => None,
            };
            match walked {
                None => {
                    index
                        .stops
                        .insert("the index is no parameter of the function".to_owned());
                }
                Some(walked) => {
                    for origin in &walked.origins {
                        match origin {
                            Origin::Value {
                                value: Leaf::Constant { value },
                                ..
                            } => {
                                index.known.insert(*value);
                            }
                            Origin::Value { chain, .. } => {
                                index.stops.insert(stopped(chain, "gives an address"));
                            }
                            Origin::Unknown { chain, stop } => {
                                index.stops.insert(stopped(chain, &reason(stop)));
                            }
                        }
                    }
                }
            }
            let reached: Vec<u32> = index
                .known
                .iter()
                .map(|value| index.target.at(*value).get())
                .collect();
            for address in &reached {
                index.without_field.remove(&(address & !3));
            }
            self.fold(&access, Some(reached))?;
            if !index.stops.is_empty() && !index.without_field.is_empty() {
                self.unbound_indices.push((access, index));
            }
        }
        Ok(())
    }

    pub fn observe(&mut self, access: &RegisterAccess) -> Result<()> {
        self.fold(access, None)
    }

    /// Fold `access` into the words that it reaches, or into those of `settled` alone, where an earlier fold of it has
    /// told the rest.
    fn fold(&mut self, access: &RegisterAccess, settled: Option<Vec<u32>>) -> Result<()> {
        let RegisterAccess::Observation {
            function,
            record,
            fact,
            address,
            indexed,
            mask,
            stored,
            reads,
            ..
        } = access
        else {
            self.coverage_gaps.push(access.clone());
            return Ok(());
        };
        let (offset, load, width) = match fact.as_ref() {
            FunctionRecord::MemoryAccess {
                offset,
                access,
                width,
                ..
            } => (
                *offset,
                match access {
                    MemoryKind::Load | MemoryKind::FloatLoad => true,
                    MemoryKind::Store | MemoryKind::FloatStore => false,
                    _ => return Err("MMIO access without load/store kind".into()),
                },
                *width,
            ),
            _ => return Err("unexpected MMIO fact".into()),
        };
        let input = usize::try_from(function.input)
            .ok()
            .and_then(|i| self.inputs.get(i))
            .ok_or("MMIO function of an unknown input")?;
        let name = function
            .name
            .as_deref()
            .ok_or("MMIO observation of an unnamed function")?;
        let symbol = serde_json::to_value(&function.symbol)?;
        let function = (input.role.clone(), std::str::from_utf8(name)?.to_owned());
        let policy = &self.policy;
        let (regions, declared, arrays) = (self.regions, self.declared, self.arrays);
        let (words, address_limits) = (&mut self.words, &mut self.address_limits);
        let full = width_mask(width)?;
        if load {
            let reads = reads.as_ref().ok_or("load without reads")?;
            validate_reads(reads, full)?;
            if settled.is_none() {
                self.all_reads.observe(reads, full, policy);
                if address.is_some() || indexed.is_some() {
                    self.resolved_indexed_reads.observe(reads, full, policy);
                }
            }
        } else {
            validate_stored(stored.as_deref(), full)?;
        }
        if let Some(mask) = mask
            && mask.bits & !full != 0
        {
            return Err("MMIO mask exceeds access width".into());
        }
        let target = match (*address, *indexed) {
            (Some(address), _) => Some(Target::Address(address)),
            (None, Some(indexed)) if indexed.stride != 0 => Some(Target::Indexed(indexed)),
            (None, Some(_)) => return Err("zero indexed stride".into()),
            (None, None) => None,
        };
        let super::Reached {
            proven: addresses,
            beyond,
        } = match target {
            Some(Target::Address(address)) => super::Reached {
                proven: vec![address],
                beyond: vec![],
            },
            Some(Target::Indexed(indexed)) => super::addresses(indexed, arrays, declared),
            None => super::Reached::default(),
        };
        let first = settled.is_none();
        let (addresses, beyond) = match settled {
            Some(addresses) => (addresses, Vec::new()),
            None => (addresses, beyond),
        };
        if first
            && (target.is_none()
                || matches!(target, Some(Target::Indexed(i)) if !beyond.is_empty() || i.count.is_none_or(|n| n > super::MAX_ENUMERATED_INDICES)))
        {
            address_limits.push(AddressLimit {
                function: function.clone(),
                symbol: symbol.clone(),
                record: *record,
                target: *indexed,
                compared_addresses: addresses.len(),
            });
        }
        let evidence_at = |address: u32| -> Result<Vec<_>> {
            if address.checked_add(u32::from(width) - 1).is_none() {
                return Err("MMIO access wraps address space".into());
            }
            let (reset, known) = access_reset(address, full, declared);
            Ok(if load {
                read_evidence(reads.as_ref().ok_or("load without reads")?, policy)
            } else {
                store_evidence(stored.as_deref(), *mask, full, reset, known)
            })
        };
        if let (Some(Target::Indexed(target)), false) = (target, beyond.is_empty()) {
            let mut without_field: BTreeMap<u32, u32> = BTreeMap::new();
            for address in &beyond {
                for (used, _, kind) in evidence_at(*address)? {
                    let named = matches!(kind, EvidenceKind::Exact | EvidenceKind::May)
                        && !takes_the_word_whole(width, used);
                    if !named {
                        continue;
                    }
                    for (word, bits) in lanes(*address, width, used) {
                        let fields = declared.get(&word).map_or(0, |word| word.fields);
                        if bits & !fields != 0 {
                            *without_field.entry(word).or_default() |= bits & !fields;
                        }
                    }
                }
            }
            if !without_field.is_empty() {
                self.unbound_indices.push((
                    access.clone(),
                    UnboundIndex {
                        function: function.clone(),
                        symbol: symbol.clone(),
                        record: *record,
                        site: offset,
                        target,
                        known: BTreeSet::new(),
                        stops: BTreeSet::new(),
                        run_words: beyond.len(),
                        without_field,
                    },
                ));
            }
        }
        for address in addresses {
            let evidence = evidence_at(address)?;
            let mut previous_word = None;
            for byte in 0..u32::from(width) {
                let byte_address = address + byte;
                let Some(region) = region_of(regions, byte_address) else {
                    continue;
                };
                let word_address = byte_address & !3;
                let declaration = declared.get(&word_address).cloned().unwrap_or_default();
                let word = words.entry(word_address).or_insert_with(|| Word {
                    address: word_address,
                    region: region.to_owned(),
                    registers: declaration.registers.into_iter().collect(),
                    declared_bits: declaration.fields,
                    opaque_bits: declaration.opaque,
                    reserved_bits: declaration
                        .reserved
                        .values()
                        .fold(0, |mask, bits| mask | bits),
                    reserved_sources: declaration.reserved,
                    loads: 0,
                    stores: 0,
                    indexed: 0,
                    whole_word: false,
                    functions: BTreeSet::new(),
                    cited: false,
                    observed_bits: 0,
                    used_bits: 0,
                    exact_bits: 0,
                    may_bits: 0,
                    may_only_bits: 0,
                    diagnostic_bits: 0,
                    violation_bits: 0,
                    reserved_violation_bits: 0,
                    absent_violation_bits: 0,
                    unknown_bits: 0,
                    whole_word_bits: 0,
                    inactive_bits: 0,
                    uses: Vec::new(),
                    unknown: Vec::new(),
                    diagnostics: Vec::new(),
                    whole: Vec::new(),
                });
                let lane = (byte_address & 3) * 8;
                if previous_word.replace(word_address) != Some(word_address) {
                    word.loads += usize::from(load);
                    word.stores += usize::from(!load);
                    word.indexed += usize::from(matches!(target, Some(Target::Indexed(_))));
                }
                word.whole_word |= width == 4 && address & 3 == 0;
                word.functions.insert(function.clone());
                let project = |bits: u32| ((bits >> (byte * 8)) & 0xff) << lane;
                word.observed_bits |= project(full);
                for (used, reason, kind) in &evidence {
                    let bits = project(*used);
                    if bits == 0 {
                        continue;
                    }
                    let entry = Evidence {
                        function: function.clone(),
                        record: *record,
                        symbol: symbol.clone(),
                        site: offset,
                        bits,
                        reason: reason.clone(),
                    };
                    match kind {
                        EvidenceKind::Unknown => {
                            word.unknown_bits |= bits;
                            word.unknown.push(entry);
                        }
                        EvidenceKind::Diagnostic => {
                            word.diagnostic_bits |= bits;
                            word.diagnostics.push(entry);
                        }
                        EvidenceKind::Exact | EvidenceKind::May
                            if takes_the_word_whole(width, *used) =>
                        {
                            word.whole_word_bits |= bits;
                            word.whole.push(entry);
                        }
                        EvidenceKind::Exact | EvidenceKind::May => {
                            word.used_bits |= bits;
                            if matches!(kind, EvidenceKind::Exact) {
                                word.exact_bits |= bits;
                            } else {
                                word.may_bits |= bits;
                            }
                            word.uses.push(entry);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn finish(mut self, summary: RegisterAccessSummary) -> Report {
        let Self {
            words,
            all_reads,
            resolved_indexed_reads,
            policy,
            ..
        } = &mut self;
        for word in words.values_mut() {
            word.may_only_bits = word.may_bits & !word.exact_bits;
            merge_evidence(&mut word.diagnostics);
            word.reserved_violation_bits = word.used_bits & word.reserved_bits;
            word.absent_violation_bits =
                word.used_bits & !(word.declared_bits | word.reserved_bits);
            word.violation_bits = word.reserved_violation_bits | word.absent_violation_bits;
            word.inactive_bits = word.observed_bits & !(word.used_bits | word.unknown_bits);
            merge_evidence(&mut word.uses);
            merge_evidence(&mut word.unknown);
            word.whole_word_bits &= !(word.declared_bits | word.violation_bits);
            merge_evidence(&mut word.whole);
        }
        all_reads.finish(policy);
        resolved_indexed_reads.finish(policy);
        Report {
            corpus: Corpus {
                inputs: self.inputs.to_vec(),
                abi: self.assumptions.abi,
                call_summaries: self.assumptions.call_summaries,
                read_only: self.assumptions.read_only.to_vec(),
                summary,
            },
            words: self.words.into_values().collect(),
            address_limits: self.address_limits,
            unbound_indices: self
                .unbound_indices
                .into_iter()
                .map(|(_, index)| index)
                .collect(),
            coverage_gaps: self.coverage_gaps,
            all_reads: self.all_reads,
            resolved_indexed_reads: self.resolved_indexed_reads,
        }
    }
}

fn merge_evidence(evidence: &mut Vec<Evidence>) {
    let mut merged = BTreeMap::new();
    for entry in evidence.drain(..) {
        let group = merged
            .entry((
                entry.function,
                entry.symbol.to_string(),
                entry.record,
                entry.site,
                entry.reason,
            ))
            .or_insert((0u32, entry.symbol));
        group.0 |= entry.bits;
    }
    *evidence = merged
        .into_iter()
        .map(
            |((function, _, record, site, reason), (bits, symbol))| Evidence {
                function,
                symbol,
                record,
                site,
                bits,
                reason,
            },
        )
        .collect();
}

/// Whether a use of `bits` by an access of `width` octets takes the word whole and names no bit of it: it reaches more
/// than half of the word at once, as a word compared with zero does, one handed on, one stored anew, and what is left
/// of a word whose one field was cut out. A register with a wider field that the model lacks would be told as such a
/// use too, so the report lists each.
const fn takes_the_word_whole(width: u8, bits: u32) -> bool {
    width == 4 && bits.count_ones() > u32::BITS / 2
}

/// `why`, and the call at which the chain of callers ended.
fn stopped(chain: &[Site], why: &str) -> String {
    match chain.last() {
        None => why.to_owned(),
        Some(site) => format!(
            "{}+{:#x} {why}",
            String::from_utf8_lossy(site.caller.name.as_deref().unwrap_or(b"?")),
            site.offset
        ),
    }
}

/// Why a chain of callers says no value.
fn reason(stop: &Stop) -> String {
    match stop {
        Stop::Expression { cause } => format!("gives a value that is not known ({cause:?})"),
        Stop::EntryStack { .. } => "gives an address on its stack".to_owned(),
        Stop::EntryRegister { register } => {
            format!("gives its entry's register x{register}")
        }
        Stop::NoRegisterState => "has no state of its registers there".to_owned(),
        Stop::UnnamedCaller => "has no name".to_owned(),
        Stop::NoCaller => "has no caller in the binaries".to_owned(),
        Stop::AddressTaken { references } => {
            format!("has its address taken, {} times", references.len())
        }
        Stop::Cycle => "is reached from itself".to_owned(),
    }
}

/// The bits of an access of `width` octets at `address`, by the word each lies in.
fn lanes(address: u32, width: u8, bits: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..u32::from(width)).map(move |byte| {
        let place = address + byte;
        (
            place & !3,
            ((bits >> (byte * 8)) & 0xff) << ((place & 3) * 8),
        )
    })
}

fn width_mask(width: u8) -> Result<u32> {
    match width {
        1 => Ok(0xff),
        2 => Ok(0xffff),
        4 => Ok(u32::MAX),
        _ => Err(format!("unsupported MMIO access width {width}").into()),
    }
}

fn access_reset(address: u32, full: u32, declared: &BTreeMap<u32, DeclaredWord>) -> (u32, u32) {
    let mut reset = 0;
    let mut known = 0;
    for bit in 0..32 {
        if full & (1 << bit) == 0 {
            continue;
        }
        let byte_address = address + bit / 8;
        let source = 1 << ((byte_address & 3) * 8 + bit % 8);
        if let Some(word) = declared.get(&(byte_address & !3)) {
            if word.reset_known & source != 0 {
                known |= 1 << bit;
            }
            if word.reset_value & source != 0 {
                reset |= 1 << bit;
            }
        }
    }
    (reset, known)
}

fn validate_reads(reads: &ReadUses, full: u32) -> Result<()> {
    let used = reads.uses.iter().fold(0, |bits, item| bits | item.bits);
    let unknown = reads.unknown.iter().fold(0, |bits, item| bits | item.bits);
    let mut covered = 0;
    for class in [used, unknown, reads.preserved, reads.unused] {
        if class & covered != 0 {
            return Err("ReadUses classes overlap".into());
        }
        covered |= class;
    }
    if covered != full {
        return Err("ReadUses does not partition the access width".into());
    }
    Ok(())
}

fn validate_stored(stored: Option<&[StoredBits]>, full: u32) -> Result<()> {
    let Some(stored) = stored else {
        return Ok(());
    };
    let mut covered = 0u32;
    for run in stored {
        if run.width == 0 || u32::from(run.low) + u32::from(run.width) > full.count_ones() {
            return Err("stored run exceeds access width".into());
        }
        let mask = (u32::MAX >> (32 - run.width)) << run.low;
        if covered & mask != 0 {
            return Err("overlapping stored runs".into());
        }
        if let StoredBitsSource::Constant { value } = run.source
            && value & !(u32::MAX >> (32 - run.width)) != 0
        {
            return Err("stored constant exceeds run width".into());
        }
        match run.source {
            StoredBitsSource::Load { width, low, .. }
                if u32::from(low) + u32::from(run.width) > width_mask(width)?.count_ones() =>
            {
                return Err("stored run exceeds source load width".into());
            }
            StoredBitsSource::EntryRegister { low, .. }
                if u32::from(low) + u32::from(run.width) > 32 =>
            {
                return Err("stored run exceeds source register width".into());
            }
            _ => {}
        }
        covered |= mask;
    }
    if covered != full {
        return Err("stored runs do not cover access width".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum EvidenceKind {
    Exact,
    May,
    Diagnostic,
    Unknown,
}
/// Bits in the accessed value, their source reason and policy classification.
type BitEvidence = (u32, String, EvidenceKind);

fn read_evidence(reads: &ReadUses, policy: &read_policy::Policy) -> Vec<BitEvidence> {
    reads
        .uses
        .iter()
        .map(|used| {
            (
                used.bits,
                format!("read {:?} {:?}", used.precision, used.sink),
                if policy.diagnostic(&used.sink) {
                    EvidenceKind::Diagnostic
                } else if used.precision == ReadPrecision::May {
                    EvidenceKind::May
                } else {
                    EvidenceKind::Exact
                },
            )
        })
        .chain(reads.unknown.iter().map(|unknown| {
            (
                unknown.bits,
                format!("read {:?}", unknown.limit),
                EvidenceKind::Unknown,
            )
        }))
        .collect()
}

fn store_evidence(
    stored: Option<&[StoredBits]>,
    mask: Option<RegisterMask>,
    full: u32,
    reset: u32,
    known: u32,
) -> Vec<BitEvidence> {
    let explicit = mask
        .filter(|mask| mask.kind == RegisterMaskKind::WriteReplacement)
        .map_or(0, |mask| mask.bits);
    let mut evidence = vec![(
        explicit,
        "explicit write-replacement".into(),
        EvidenceKind::Exact,
    )];
    let Some(stored) = stored else {
        evidence.push((
            full & !explicit,
            "store without stored-bit provenance".into(),
            EvidenceKind::Unknown,
        ));
        return evidence;
    };
    for run in stored {
        let bits = ((u32::MAX >> (32 - run.width)) << run.low) & !explicit;
        match run.source {
            StoredBitsSource::Constant { value } => {
                evidence.push((
                    bits & known & ((value << run.low) ^ reset),
                    "write differs from known reset".into(),
                    EvidenceKind::Exact,
                ));
                evidence.push((bits & !known, "unknown reset".into(), EvidenceKind::Unknown));
            }
            StoredBitsSource::Load {
                same_word: true,
                low,
                width,
                ..
            } if low == run.low && width_mask(width).ok() == Some(full) => {}
            _ => evidence.push((
                bits,
                "unresolved stored value".into(),
                EvidenceKind::Unknown,
            )),
        }
    }
    evidence
}
