//! References selected from captured symbols and already proven function facts.
//! No instruction decoding, inferred callback edges or interprocedural expansion.
use crate::{captured, data, in_process::Executable};
use oer_tools_analysis_blobray_domain::{DataRequest, DataSelector, LibraryFunction, SymbolRecord};
use oer_tools_analysis_elf::{SymbolKind, classify as elf};
use oer_tools_analysis_riscv_model::{
    AbstractValue, Error, ErrorCode, FunctionRecord, MemoryKind, ReferenceKind, Reg, Result,
    ValueAlternative, Work,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One exact named target in one executable input. Equal addresses in different
/// inputs remain distinct; symbol-table aliases of the same target do not.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub address: u64,
    pub input: u64,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
    pub name: Vec<u8>,
}

/// Which names a search selects: the listed ones, or every one.
#[derive(Clone, Copy, Debug)]
pub enum Names<'a> {
    Listed(&'a [String]),
    /// The names the parameter walk reached and has not indexed yet.
    Reached(&'a BTreeSet<Vec<u8>>),
}

impl Names<'_> {
    fn hold(self, name: &[u8]) -> bool {
        match self {
            Names::Listed(names) => names.iter().any(|wanted| wanted.as_bytes() == name),
            Names::Reached(names) => names.contains(name),
        }
    }
}

/// Sorted, cross-input address lookup.
pub struct Targets {
    entries: Vec<Target>,
}
impl Targets {
    pub fn capture(inputs: &[Executable], names: Names<'_>, c: &mut Work) -> Result<Self> {
        let mut entries = Vec::new();
        for (input, executable) in inputs.iter().enumerate() {
            let mut position = c.position();
            position.input = Some(input as u64);
            c.set_position(position);
            let inventory = captured::inventory(executable, c)?;
            for object in &inventory.objects {
                let Some(elf) = object.executable() else {
                    continue;
                };
                for symbol in &elf.symbols {
                    c.checkpoint(1)?;
                    if !symbol.place.is_defined()
                        || (SymbolKind::of_type(symbol.symbol_type) != SymbolKind::Text
                            && symbol.place
                                != oer_tools_analysis_blobray_domain::SymbolPlace::Absolute)
                    {
                        continue;
                    }
                    let Some(name) = symbol.name.as_ref().filter(|name| names.hold(name)) else {
                        continue;
                    };
                    entries
                        .try_reserve_exact(1)
                        .map_err(|_| allocation_error())?;
                    entries.push(Target {
                        address: symbol.value,
                        input: input as u64,
                        name: name.clone(),
                    });
                }
            }
        }
        c.checkpoint(sort_work(entries.len()))?;
        entries.sort_unstable();
        entries.dedup();
        Ok(Self { entries })
    }

    /// Build a target index from already captured named addresses.
    pub fn new(entries: impl IntoIterator<Item = Target>, c: &mut Work) -> Result<Self> {
        let mut targets = Vec::new();
        for target in entries {
            c.checkpoint(1)?;
            targets
                .try_reserve_exact(1)
                .map_err(|_| allocation_error())?;
            targets.push(target);
        }
        c.checkpoint(sort_work(targets.len()))?;
        targets.sort_unstable();
        targets.dedup();
        Ok(Self { entries: targets })
    }

    pub fn entries(&self) -> &[Target] {
        &self.entries
    }

    fn at(&self, address: u64, c: &mut Work) -> Result<&[Target]> {
        c.checkpoint(2 * (self.entries.len().max(1).ilog2() as u64 + 1))?;
        let start = self
            .entries
            .partition_point(|target| target.address < address);
        let end = self
            .entries
            .partition_point(|target| target.address <= address);
        // INVARIANT: both bounds are partition points of the same sorted
        // table, so `start <= end <= len`. Removed by a range type made only
        // from such points.
        self.entries.get(start..end).ok_or_else(|| {
            oer_tools_analysis_riscv_model::Error::new(
                oer_tools_analysis_riscv_model::ErrorCode::Invariant,
                "invalid target index range",
            )
        })
    }
}

fn allocation_error() -> oer_tools_analysis_riscv_model::Error {
    oer_tools_analysis_riscv_model::Error::new(
        oer_tools_analysis_riscv_model::ErrorCode::ResourceLimited,
        "reference allocation refused",
    )
}

fn sort_work(len: usize) -> u64 {
    len as u64 * (len.max(1).ilog2() as u64 + 1)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Relocation,
    Transfer,
    TransferMay,
    StoredWord,
    Materialized,
}

/// A relocation or an exact/may transfer. Relocations retain their
/// original offset and classification; `site` identifies the transfer's inputs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub offset: u64,
    pub site: u64,
    pub kind: Kind,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
    pub target: Vec<u8>,
    pub destination: Option<Target>,
    pub relocation_kind: Option<ReferenceKind>,
    pub alternatives: Option<usize>,
}

/// The shared reference search used by both CLI commands. Address and other
/// relocations retain their classification; the arguments view selects only
/// Call/Branch relocations. A transfer record
/// already means a call or an out-of-function jump (including a tail call).
pub fn call_sites(
    records: &[FunctionRecord],
    names: Names<'_>,
    targets: &Targets,
    c: &mut Work,
) -> Result<Vec<Reference>> {
    let mut found = Vec::new();
    for record in records {
        c.checkpoint(1)?;
        match record {
            FunctionRecord::Reference {
                raw,
                reference_kind: kind,
                target,
                ..
            } if names.hold(&target.name) => {
                found.push(Reference {
                    offset: raw.offset,
                    site: raw.offset + if *kind == ReferenceKind::Call { 4 } else { 0 },
                    kind: Kind::Relocation,
                    target: target.name.clone(),
                    destination: None,
                    relocation_kind: Some(*kind),
                    alternatives: None,
                });
            }
            FunctionRecord::Transfer { offset, target, .. } => match target {
                AbstractValue::ImageAddress { address } => {
                    transfer(&mut found, *offset, *address, None, targets, c)?;
                }
                AbstractValue::Alternatives { values } => {
                    for alternative in values.values() {
                        c.checkpoint(1)?;
                        if let ValueAlternative::ImageAddress { address } = alternative {
                            transfer(
                                &mut found,
                                *offset,
                                *address,
                                Some(values.values().len()),
                                targets,
                                c,
                            )?;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    c.checkpoint(sort_work(found.len()))?;
    found.sort_unstable_by(|a, b| {
        (
            a.offset,
            a.kind as u8,
            &a.target,
            &a.destination,
            a.relocation_kind.map(|kind| kind as u8),
            a.alternatives,
        )
            .cmp(&(
                b.offset,
                b.kind as u8,
                &b.target,
                &b.destination,
                b.relocation_kind.map(|kind| kind as u8),
                b.alternatives,
            ))
    });
    found.dedup();
    Ok(found)
}

fn transfer(
    found: &mut Vec<Reference>,
    offset: u64,
    address: u32,
    alternatives: Option<usize>,
    targets: &Targets,
    c: &mut Work,
) -> Result<()> {
    for target in targets.at(u64::from(address), c)? {
        c.checkpoint(1)?;
        found.push(Reference {
            offset,
            site: offset,
            kind: if alternatives.is_some() {
                Kind::TransferMay
            } else {
                Kind::Transfer
            },
            target: target.name.clone(),
            destination: Some(target.clone()),
            relocation_kind: None,
            alternatives,
        });
    }
    Ok(())
}

/// Candidate pointer storage; neither variant proves an indirect call.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Stored {
    StoredWord {
        input: u64,
        section: u32,
        #[serde(with = "oer_tools_analysis_riscv_model::symbol_name::option")]
        section_name: Option<Vec<u8>>,
        address: u64,
        owners: Vec<SymbolRecord>,
        destination: Target,
    },
    Materialized {
        function: LibraryFunction,
        offset: u64,
        register: u8,
        destination: Target,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSummary {
    pub sections: u64,
    pub words: u64,
    /// NOBITS has no captured words. Runtime-populated data is unknown.
    pub nobits_sections: u64,
    pub incomplete_inventories: u64,
}

/// Keeps the candidate outputs until the document is emitted.
#[derive(Default)]
pub struct StoredScan {
    pub references: Vec<Stored>,
    pub summary: ScanSummary,
}
impl StoredScan {
    pub fn scan_data(
        &mut self,
        inputs: &[Executable],
        targets: &Targets,
        c: &mut Work,
    ) -> Result<()> {
        for (input, executable) in inputs.iter().enumerate() {
            let mut position = c.position();
            position.input = Some(input as u64);
            c.set_position(position);
            let inventory = captured::inventory(executable, c)?;
            // Classification, symbols and section metadata all come from the
            // artifact parser's captured inventory, including for archive inputs.
            if !inventory
                .objects
                .iter()
                .any(|object| object.executable().is_some())
            {
                continue;
            }
            self.summary.incomplete_inventories += u64::from(!inventory.complete());
            for object in &inventory.objects {
                let Some(elf) = object.executable() else {
                    continue;
                };
                // An executable outside the profile refuses the scan, as the
                // export of its data does; inside it, words are little-endian.
                oer_tools_analysis_blobray_artifacts::profile(elf).map_err(|outside| {
                    oer_tools_analysis_riscv_model::Error::new(
                        oer_tools_analysis_riscv_model::ErrorCode::Incompatible,
                        outside.to_string(),
                    )
                })?;
                for section in &elf.sections {
                    c.checkpoint(1)?;
                    if !elf::SectionFlags(section.flags).allocated()
                        || elf::SectionFlags(section.flags).executable()
                        || section.size == 0
                    {
                        continue;
                    }
                    if oer_tools_analysis_elf::SectionKind::of(section.section_type)
                        == oer_tools_analysis_elf::SectionKind::NoBits
                    {
                        self.summary.nobits_sections += 1;
                        continue;
                    }
                    let mut position = c.position();
                    position.table = Some(u64::from(section.index));
                    position.entry = None;
                    c.set_position(position);
                    let export = data::export(
                        &DataRequest {
                            object: object.id.clone(),
                            symbol: None,
                            ranges: vec![DataSelector::Section {
                                section: section.index,
                                offset: 0,
                                length: section.size,
                            }],
                        },
                        inputs,
                        c,
                    )?;
                    self.summary.sections += 1;
                    // INVARIANT: the inventory gives each section of an
                    // executable its address. Removed by an executable's
                    // inventory whose sections are linked records.
                    let base = section.address.ok_or_else(|| {
                        oer_tools_analysis_riscv_model::Error::new(
                            oer_tools_analysis_riscv_model::ErrorCode::Invariant,
                            "an executable's section without address",
                        )
                    })?;
                    let first = usize::try_from((4 - base % 4) % 4).map_err(|_| {
                        oer_tools_analysis_riscv_model::Error::new(
                            oer_tools_analysis_riscv_model::ErrorCode::Invariant,
                            "a word offset beyond usize",
                        )
                    })?;
                    for (word, bytes) in export
                        .bytes
                        .get(first..)
                        .unwrap_or_default()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .enumerate()
                    {
                        let mut position = c.position();
                        position.phase = oer_tools_analysis_riscv_model::RunPhase::Materialize;
                        position.table = Some(u64::from(section.index));
                        position.entry = Some(word as u64);
                        c.set_position(position);
                        c.checkpoint(1)?;
                        self.summary.words += 1;
                        let value = u32::from_le_bytes(*bytes);
                        let address = base + first as u64 + word as u64 * 4;
                        for target in targets.at(u64::from(value), c)? {
                            let mut owners = Vec::new();
                            for symbol in &elf.symbols {
                                c.checkpoint(1)?;
                                let index = symbol.place.section();
                                if SymbolKind::of_type(symbol.symbol_type) == SymbolKind::Data
                                    && index == Some(section.index)
                                    && symbol.value <= address
                                    && address - symbol.value < symbol.size
                                    && symbol.size - (address - symbol.value) >= 4
                                {
                                    owners
                                        .try_reserve_exact(1)
                                        .map_err(|_| allocation_error())?;
                                    owners.push(symbol.clone());
                                }
                            }
                            self.references.push(Stored::StoredWord {
                                input: input as u64,
                                section: section.index,
                                section_name: section.name.clone(),
                                address,
                                owners,
                                destination: target.clone(),
                            });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn materialized(
        &mut self,
        function: &LibraryFunction,
        records: &[FunctionRecord],
        targets: &Targets,
        c: &mut Work,
    ) -> Result<()> {
        let mut candidates = Vec::new();
        for record in records {
            c.checkpoint(1)?;
            let FunctionRecord::Value {
                offset,
                register,
                value,
                ..
            } = record
            else {
                continue;
            };
            let register = record_register(*register)?;
            if register == Reg::ZERO {
                continue;
            }
            let address = match value {
                AbstractValue::Constant { value } => *value,
                AbstractValue::ImageAddress { address } => *address,
                _ => continue,
            };
            let selected = targets.at(u64::from(address), c)?;
            if !selected.is_empty() {
                candidates.push((*offset, register, address, selected));
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let flow = Flow::of(records, c)?;
        let ends = flow.block_ends(candidates.iter().map(|&(offset, ..)| offset), c)?;
        for ((offset, register, address, selected), end) in candidates.into_iter().zip(ends) {
            if flow.feeds_transfer(offset, register, address, end, c)? {
                continue;
            }
            for target in selected {
                self.references.push(Stored::Materialized {
                    function: function.clone(),
                    offset,
                    register: register.number(),
                    destination: target.clone(),
                });
            }
        }
        Ok(())
    }
}

/// What decides whether a value feeds a following indirect transfer, read
/// from one function's records in one pass, each record charged once.
struct Flow {
    /// Every block, `(start, end)`, by start.
    blocks: Vec<(u64, u64)>,
    /// The offsets of the values each register takes, ascending.
    writes: BTreeMap<Reg, Vec<u64>>,
    /// Every instruction that does not fall through, by offset, with the
    /// base of an indirect transfer through `base + 0`.
    flows: Vec<(u64, Option<Reg>)>,
    /// The offsets of the stores of each constant or image address,
    /// ascending.
    stores: BTreeMap<u32, Vec<u64>>,
    /// Every transfer to an image address: `(offset, address)`.
    transfers: BTreeSet<(u64, u32)>,
}

/// The register a value record names by its number, one step inside.
fn record_register(number: u8) -> Result<Reg> {
    Reg::of_number(number)
        .map_err(|_| Error::new(ErrorCode::Integrity, "a value record names no register"))
}

impl Flow {
    fn of(records: &[FunctionRecord], c: &mut Work) -> Result<Self> {
        let mut flow = Self {
            blocks: Vec::new(),
            writes: BTreeMap::new(),
            flows: Vec::new(),
            stores: BTreeMap::new(),
            transfers: BTreeSet::new(),
        };
        for record in records {
            c.checkpoint(1)?;
            match record {
                FunctionRecord::Block { start, end, .. } => flow.blocks.push((*start, *end)),
                FunctionRecord::Value {
                    offset, register, ..
                } => flow
                    .writes
                    .entry(record_register(*register)?)
                    .or_default()
                    .push(*offset),
                FunctionRecord::Instruction {
                    offset, decoded, ..
                } => match decoded.flow {
                    oer_tools_analysis_riscv_model::InstructionFlow::Next => {}
                    oer_tools_analysis_riscv_model::InstructionFlow::Indirect {
                        base,
                        offset: 0,
                        ..
                    } => flow.flows.push((*offset, Some(base))),
                    _ => flow.flows.push((*offset, None)),
                },
                FunctionRecord::MemoryAccess {
                    offset,
                    access: MemoryKind::Store | MemoryKind::StoreConditional,
                    value: Some(value),
                    ..
                } => {
                    let stored = match value {
                        AbstractValue::Constant { value } => Some(*value),
                        AbstractValue::ImageAddress { address } => Some(*address),
                        _ => None,
                    };
                    if let Some(stored) = stored {
                        flow.stores.entry(stored).or_default().push(*offset);
                    }
                }
                FunctionRecord::Transfer {
                    offset,
                    target: AbstractValue::ImageAddress { address },
                    ..
                } => {
                    flow.transfers.insert((*offset, *address));
                }
                _ => {}
            }
        }
        c.checkpoint(sort_work(flow.blocks.len()) + sort_work(flow.flows.len()))?;
        flow.blocks.sort_unstable();
        flow.flows.sort_unstable();
        for offsets in flow.writes.values_mut().chain(flow.stores.values_mut()) {
            c.checkpoint(sort_work(offsets.len()))?;
            offsets.sort_unstable();
        }
        Ok(flow)
    }

    /// The least end of the blocks that hold each of `offsets` (`u64::MAX`
    /// where none does), in their order: one sweep over the blocks by start.
    fn block_ends(&self, offsets: impl Iterator<Item = u64>, c: &mut Work) -> Result<Vec<u64>> {
        let offsets: Vec<u64> = offsets.collect();
        let mut order: Vec<usize> = (0..offsets.len()).collect();
        c.checkpoint(sort_work(order.len()))?;
        order.sort_unstable_by_key(|&index| offsets[index]);
        let mut ends = vec![u64::MAX; offsets.len()];
        let mut open = std::collections::BinaryHeap::new();
        let mut next = 0;
        for index in order {
            let offset = offsets[index];
            while let Some(&(start, end)) = self.blocks.get(next)
                && start <= offset
            {
                c.checkpoint(1)?;
                open.push(std::cmp::Reverse(end));
                next += 1;
            }
            while let Some(&std::cmp::Reverse(end)) = open.peek()
                && end <= offset
            {
                c.checkpoint(1)?;
                open.pop();
            }
            if let Some(&std::cmp::Reverse(end)) = open.peek() {
                ends[index] = end;
            }
        }
        Ok(ends)
    }

    /// Whether the value `address` that `register` takes at `offset` is
    /// used as a following indirect transfer's base before that register is
    /// overwritten. A stored value remains a candidate even if called later.
    /// The transfer is the first instruction after `offset` that does not
    /// fall through, through `register + 0`, at or before the end of the
    /// value's block (`end`) and the register's next value, with no store
    /// of the address before it, and the analysis resolved it to `address`.
    /// All evidence comes from emitted records and decoded flow metadata.
    fn feeds_transfer(
        &self,
        offset: u64,
        register: Reg,
        address: u32,
        end: u64,
        c: &mut Work,
    ) -> Result<bool> {
        c.checkpoint(1)?;
        let first = |offsets: &[u64], after: u64| {
            offsets
                .get(offsets.partition_point(|&at| at <= after))
                .copied()
        };
        let at = self.flows.partition_point(|&(at, _)| at <= offset);
        // Do not infer register use across a different control transfer.
        let Some(&(site, Some(base))) = self.flows.get(at) else {
            return Ok(false);
        };
        if base != register || site > end {
            return Ok(false);
        }
        if let Some(write) = self
            .writes
            .get(&register)
            .and_then(|writes| first(writes, offset))
            && site > write
        {
            return Ok(false);
        }
        let stores = self.stores.get(&address).map_or(&[][..], Vec::as_slice);
        if let Some(store) = stores.get(stores.partition_point(|&at| at < offset))
            && *store <= site
        {
            return Ok(false);
        }
        Ok(self.transfers.contains(&(site, address)))
    }
}

/// One function's references to the requested symbols.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    pub function: LibraryFunction,
    pub references: Vec<crate::references::Reference>,
}

#[cfg(test)]
pub(crate) mod tests;
