//! One audit of the prepared address uses, shared by both callback resolvers.
use super::locations::Locations;
use super::{Field, TypeFacts};
use crate::Analysis;
use crate::image::{length, widened};
use oer_portable_address_space::{Address, Image, Offset};
use oer_tools_analysis_riscv_decode::{IntegerOp, Length};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::{ImageFacts, addresses::TargetValue};
use oer_tools_analysis_riscv_program::rv32::Role;
use std::collections::{BTreeMap, BTreeSet};

/// The missing proof for one address use. These are analysis outcomes, not
/// function/address allowlists. A single unknown retains the whole function.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum UnknownUse {
    NonExactAddress,
    UnsupportedRelocation,
    MissingStorageType,
    UnpairedMaterialization,
    ForeignCode,
    UnsupportedMaterialization,
    ControlFlow,
    UnknownWrite,
    EscapedValue,
    IncompleteLifetime,
    NoStorage,
    InvalidPcRelativePair,
    UnresolvedTarget,
    RegisterClobbered,
    IncomingPath,
}

/// Every use has either concrete storage types or one specific unknown reason.
#[derive(Debug)]
pub enum StorageEvidence {
    Typed(BTreeSet<super::FunctionPointerType>),
    Unknown(UnknownUse),
}

/// A result tied to the original ImageFacts::address_uses entry. That entry
/// retains symbol identity, section, addend and raw target arithmetic.
#[derive(Debug)]
pub struct AddressUseAudit {
    pub index: usize,
    pub evidence: StorageEvidence,
    /// Concrete stores encountered before the proof completed or failed.
    pub stores: Vec<TypedStore>,
    /// The use/instruction at which a proof stopped being known.
    pub barrier: Option<Address<Image>>,
}

/// A typed word store observed in the materialized register's lifetime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypedStore {
    pub site: Address<Image>,
    pub base: Reg,
    pub displacement: i32,
    pub field: super::FunctionPointerType,
}

/// The normalizer's result for every original PC-relative low, including
/// pairs whose actual target is data rather than a function. All indexes
/// refer to this audit's original ImageFacts observations.
#[derive(Debug)]
pub struct PcRelativeUse {
    pub low: usize,
    pub high: Option<usize>,
    pub target: Option<Address<Image>>,
    pub functions: BTreeSet<Address<Image>>,
    /// No inferred callback owner exists when a pair/target is unknown.
    /// Such a use conservatively prevents type exclusion for the image.
    pub unknown: Option<UnknownUse>,
}

/// Prepared once for the resolver and diagnostics. Borrowing the image,
/// analysis and types prevents mixing DIE/section identities across ELFs.
pub struct FunctionPointerAudit<'a, 'elf> {
    pub(super) image: &'a ImageFacts<'elf>,
    pub(super) analysis: &'a Analysis,
    pub(super) types: &'a TypeFacts,
    pub(super) uses: BTreeMap<Address<Image>, Vec<AddressUseAudit>>,
    pc_relative: Vec<PcRelativeUse>,
}

#[derive(Clone, Copy)]
struct AddressUse {
    index: usize,
    site: Address<Image>,
    section: oer_tools_analysis_elf::SectionIndex,
    role: Role,
    exact: bool,
}

impl FunctionPointerAudit<'_, '_> {
    /// Per-function results, including every merged symbol's uses. An empty
    /// slice means the address is taken but no storage evidence was found.
    pub fn uses(&self) -> impl Iterator<Item = (Address<Image>, &[AddressUseAudit])> {
        self.uses
            .iter()
            .map(|(&function, uses)| (function, uses.as_slice()))
    }

    pub fn pc_relative_uses(&self) -> &[PcRelativeUse] {
        &self.pc_relative
    }

    /// The shared storage-signature comparison, also available to diagnostic
    /// consumers explaining an exclusion. Unknown type slots agree.
    pub fn compatible_storage(
        &self,
        field: super::FunctionPointerType,
        storage: super::FunctionPointerType,
        control: &mut Work,
    ) -> Result<bool> {
        control.checkpoint(1)?;
        Ok(compatible(self.types, field, storage))
    }

    pub(super) fn owns(&self, entry: Address<Image>) -> bool {
        self.image
            .functions()
            .binary_search_by_key(&entry, |f| f.address)
            .is_ok()
    }

    /// Both resolvers use this exact rule. No evidence and empty evidence
    /// are unknown; every proven storage type participates in the union.
    pub(super) fn candidates(
        &self,
        fields: &BTreeSet<Field>,
        control: &mut Work,
    ) -> Result<BTreeSet<Address<Image>>> {
        let mut targets = BTreeSet::new();
        let unbound = self.pc_relative.iter().any(|use_| use_.unknown.is_some());
        if unbound {
            // An orphan/unresolved pair has no callback target to attach its
            // uncertainty to. No function in the joint catalog may be excluded.
            for &function in self.analysis.functions.keys() {
                control.checkpoint(1)?;
                targets.insert(function);
            }
            return Ok(targets);
        }
        for (&function, uses) in &self.uses {
            control.checkpoint(1)?;
            let mut possible = uses.is_empty();
            for use_ in uses {
                control.checkpoint(1)?;
                match &use_.evidence {
                    StorageEvidence::Unknown(_) => possible = true,
                    StorageEvidence::Typed(stored) => {
                        possible |= stored.is_empty();
                        for &storage in stored {
                            for &field in fields {
                                possible |= self.compatible_storage(field, storage, control)?;
                            }
                        }
                    }
                }
                if possible {
                    break;
                }
            }
            if possible {
                targets.insert(function);
            }
        }
        Ok(targets)
    }
}

/// Audit the existing structural index without revisiting ELF/DWARF or
/// rebuilding their indexes. Optional local locations come from
/// read_locations. Without them, code stores conservatively remain unknown.
pub fn audit_function_addresses<'a, 'elf>(
    image: &'a ImageFacts<'elf>,
    analysis: &'a Analysis,
    types: &'a TypeFacts,
    control: &mut Work,
) -> Result<FunctionPointerAudit<'a, 'elf>> {
    let source = types
        .source
        .as_deref()
        .ok_or_else(|| Error::new(ErrorCode::Incompatible, "type facts have no source ELF"))?;
    if !std::ptr::eq(source, image.bytes()) {
        // Callers may prepare from an identical byte buffer. Charge comparison,
        // and never accept another ELF merely because its DIE offsets agree.
        control.bytes(source.len())?;
        if source != image.bytes() {
            return Err(Error::new(
                ErrorCode::Incompatible,
                "type facts belong to a different ELF",
            ));
        }
    }
    let mut locations = Locations::default();
    locations.read_aliases(image, control)?;
    let mut uses = BTreeMap::new();
    let mut pc_relative = Vec::new();
    let mut paired_highs = BTreeSet::new();
    super::references::visit(image, control, &mut |low, high, normalized, control| {
        let low_index = low.index as usize;
        let mut observation = PcRelativeUse {
            low: low_index,
            high: high.map(|high| high.index as usize),
            target: None,
            functions: BTreeSet::new(),
            unknown: None,
        };
        if let Some(high) = high {
            let high_index = high.index as usize;
            paired_highs.insert(high_index);
            let original = &image.address_uses()[high_index];
            let normalized_value = normalized
                .addend
                .map(|addend| normalized.target.offset.wrapping_add_signed(addend));
            if let TargetValue::Resolved(value) = original.value
                && normalized_value == Some(value)
                && let Ok(target) = Address::of_field("relocation target", value)
            {
                observation.target = Some(target);
                if let Some(projected) = crate::relocations::function_use(original, analysis)? {
                    for function in [projected.function, projected.containing]
                        .into_iter()
                        .flatten()
                    {
                        observation.functions.insert(function);
                    }
                    for &function in &observation.functions {
                        let high_use = AddressUse {
                            index: high_index,
                            site: widened(original.relocation.at),
                            section: original.relocation.section,
                            role: original.role,
                            exact: projected.exact && projected.function == Some(function),
                        };
                        let low_use = AddressUse {
                            index: low_index,
                            site: widened(low.offset),
                            section: oer_tools_analysis_elf::SectionIndex::new(
                                low.section as usize,
                            ),
                            role: Role::PcRelativeLow,
                            exact: high_use.exact,
                        };
                        let proof = if high_use.exact {
                            code_use(
                                image,
                                analysis,
                                types,
                                &locations,
                                function,
                                high_use,
                                low_use,
                                Some(low),
                                control,
                            )?
                        } else {
                            Proof::unknown(UnknownUse::NonExactAddress, high_use.site)
                        };
                        record(&mut uses, function, high_index, &proof, true, control)?;
                        record(&mut uses, function, low_index, &proof, false, control)?;
                    }
                }
            } else {
                observation.unknown = Some(UnknownUse::UnresolvedTarget);
            }
        } else {
            observation.unknown = Some(UnknownUse::InvalidPcRelativePair);
        }
        pc_relative.push(observation);
        Ok(())
    })?;
    let mut entries: BTreeMap<Address<Image>, Vec<AddressUse>> = BTreeMap::new();
    for (index, address_use) in image.address_uses().iter().enumerate() {
        control.checkpoint(1)?;
        // LO12 names the AUIPC label, not a callback. Paired high uses
        // were already audited through the normalizer's actual target.
        if address_use.role == Role::PcRelativeLow || paired_highs.contains(&index) {
            continue;
        }
        // Keep taken functions even when the storage projection has no fact.
        if let Some(function) = crate::relocations::taken_address(address_use)
            && analysis.functions.contains_key(&function)
        {
            uses.entry(function).or_default();
        }
        let Some(projected) = crate::relocations::function_use(address_use, analysis)? else {
            continue;
        };
        // Arithmetic can relate the source symbol and result to different
        // functions. Neither may be silently dropped from the audit.
        let functions = BTreeSet::from_iter(
            [projected.function, projected.containing]
                .into_iter()
                .flatten(),
        );
        for function in functions {
            let into = entries.entry(function).or_default();
            into.push(AddressUse {
                index,
                site: widened(address_use.relocation.at),
                section: address_use.relocation.section,
                role: address_use.role,
                exact: projected.exact && projected.function == Some(function),
            });
        }
    }
    for (function, mut entries) in entries {
        entries.sort_by_key(|entry| (entry.section, entry.site));
        let mut at = 0;
        while let Some(entry) = entries.get(at).copied() {
            control.checkpoint(1)?;
            let low = entries.get(at + 1).copied().filter(|low| {
                entry.role == Role::AbsoluteHigh
                    && low.role == Role::AbsoluteLow
                    && low.section == entry.section
                    && entry.site.checked_add(Offset::from(Length::Bits32)) == Some(low.site)
            });
            let proof = if !entry.exact || low.is_some_and(|low| !low.exact) {
                Proof::unknown(UnknownUse::NonExactAddress, entry.site)
            } else if entry.role == Role::Word {
                match types.field(entry.site) {
                    Some(field) => Proof {
                        fields: BTreeSet::from([field]),
                        ..Proof::default()
                    },
                    None => Proof::unknown(UnknownUse::MissingStorageType, entry.site),
                }
            } else if let Some(low) = low {
                code_use(
                    image, analysis, types, &locations, function, entry, low, None, control,
                )?
            } else if entry.role == Role::Other {
                Proof::unknown(UnknownUse::UnsupportedRelocation, entry.site)
            } else {
                Proof::unknown(UnknownUse::UnpairedMaterialization, entry.site)
            };
            for entry in std::iter::once(entry).chain(low) {
                record(&mut uses, function, entry.index, &proof, false, control)?;
            }
            at += if low.is_some() { 2 } else { 1 };
        }
    }
    Ok(FunctionPointerAudit {
        image,
        analysis,
        types,
        uses,
        pc_relative,
    })
}

#[derive(Default)]
struct Proof {
    fields: BTreeSet<Field>,
    reason: Option<UnknownUse>,
    stores: Vec<TypedStore>,
    barrier: Option<Address<Image>>,
}

impl Proof {
    fn unknown(reason: UnknownUse, site: Address<Image>) -> Self {
        Self::default().stop(reason, site)
    }
    fn stop(mut self, reason: UnknownUse, site: Address<Image>) -> Self {
        self.reason = Some(reason);
        self.barrier = Some(site);
        self
    }
}

fn record(
    uses: &mut BTreeMap<Address<Image>, Vec<AddressUseAudit>>,
    function: Address<Image>,
    index: usize,
    proof: &Proof,
    merge_high: bool,
    control: &mut Work,
) -> Result<()> {
    let records = uses.entry(function).or_default();
    let reason = proof
        .reason
        .or_else(|| proof.fields.is_empty().then_some(UnknownUse::NoStorage));
    // A high relocation can feed multiple lows. Retain it once, and never
    // let a successful low erase an unknown read of the same high value.
    let mut at = None;
    if merge_high {
        for (position, entry) in records.iter().enumerate() {
            control.checkpoint(1)?;
            if entry.index == index {
                at = Some(position);
                break;
            }
        }
    }
    let entry = if let Some(at) = at {
        &mut records[at]
    } else {
        records.push(AddressUseAudit {
            index,
            evidence: StorageEvidence::Typed(BTreeSet::new()),
            stores: Vec::new(),
            barrier: None,
        });
        records.last_mut().unwrap()
    };
    if let Some(reason) = reason {
        if !matches!(entry.evidence, StorageEvidence::Unknown(_)) {
            entry.evidence = StorageEvidence::Unknown(reason);
            entry.barrier = proof.barrier;
        }
    } else if let StorageEvidence::Typed(fields) = &mut entry.evidence {
        for &field in &proof.fields {
            fields.insert(field);
        }
    }
    for &store in &proof.stores {
        if !entry.stores.contains(&store) {
            entry.stores.push(store);
        }
    }
    Ok(())
}

/// The same deliberately small proof for absolute and PC-relative address
/// materializations. Pair identity and base-register provenance are separate:
/// each instruction on the straight-line path must preserve the upper value,
/// and no other incoming path may bypass it or enter its subsequent lifetime.
#[allow(clippy::too_many_arguments)]
fn code_use(
    image: &ImageFacts<'_>,
    analysis: &Analysis,
    types: &TypeFacts,
    locations: &Locations,
    function: Address<Image>,
    high: AddressUse,
    low: AddressUse,
    low_reference: Option<&FunctionRelocation>,
    control: &mut Work,
) -> Result<Proof> {
    let mut proof = Proof::default();
    macro_rules! unknown {
        ($reason:ident, $site:expr) => {
            return Ok(proof.stop(UnknownUse::$reason, $site))
        };
    }
    let Some((_, facts)) = analysis.functions.range(..=high.site).next_back() else {
        unknown!(ForeignCode, high.site);
    };
    let Ok(local) = image
        .functions()
        .binary_search_by_key(&facts.function.address, |f| f.address)
    else {
        unknown!(ForeignCode, high.site);
    };
    let owner = &image.functions()[local];
    if owner.section != high.section || low.section != high.section {
        unknown!(ForeignCode, low.site);
    }
    if let Some(&site) = locations.unclosed.get(&(owner.section, owner.address)) {
        unknown!(ControlFlow, site);
    }
    let incoming = |site| {
        locations.entries.contains(&(owner.section, site))
            || image
                .functions()
                .binary_search_by_key(&site, |f| f.address)
                .is_ok()
    };
    let isa = crate::set::decoder(image)?;
    let code = crate::image::function_bytes(image.file(), owner)?;
    let bytes_at = |site: Address<Image>| {
        site.checked_sub(owner.address)
            .and_then(|offset| code.get(offset.get() as usize..))
    };
    let Some(bytes) = bytes_at(high.site) else {
        unknown!(UnsupportedMaterialization, high.site);
    };
    let Some(first) = isa.decode(bytes) else {
        unknown!(UnsupportedMaterialization, high.site);
    };
    let SemanticOp::Upper {
        dest: high_register,
        value,
        pc_relative,
    } = isa.lift(bytes).operation()
    else {
        unknown!(UnsupportedMaterialization, high.site);
    };
    if first.length != 4
        || high_register == Reg::ZERO
        || pc_relative != (high.role == Role::PcRelativeHigh)
    {
        unknown!(UnsupportedMaterialization, high.site);
    }
    let Some(mut site) = high.site.checked_add(Offset::from(Length::Bits32)) else {
        unknown!(UnsupportedMaterialization, high.site);
    };
    if site > low.site {
        unknown!(UnsupportedMaterialization, low.site);
    }
    while site < low.site {
        control.checkpoint(1)?;
        if incoming(site) {
            unknown!(IncomingPath, site);
        }
        let Some(bytes) = bytes_at(site) else {
            unknown!(UnsupportedMaterialization, site);
        };
        let Some(decoded) = isa.decode(bytes) else {
            unknown!(UnsupportedMaterialization, site);
        };
        let next = length(decoded.length).and_then(|length| site.checked_add(Offset::from(length)));
        if !isa.is_base(bytes) || next.is_none_or(|next| next > low.site) {
            unknown!(UnsupportedMaterialization, site);
        }
        if decoded.flow != InstructionFlow::Next {
            unknown!(ControlFlow, site);
        }
        let op = isa.lift(bytes).operation();
        if op.destination_register() == Some(high_register) {
            unknown!(RegisterClobbered, site);
        }
        if op.reads_register(high_register) {
            unknown!(EscapedValue, site);
        }
        let Some(next) = next else {
            unknown!(UnsupportedMaterialization, site);
        };
        site = next;
    }
    if incoming(low.site) {
        unknown!(IncomingPath, low.site);
    }
    let Some(bytes) = bytes_at(low.site) else {
        unknown!(UnsupportedMaterialization, low.site);
    };
    let Some(second) = isa.decode(bytes) else {
        unknown!(UnsupportedMaterialization, low.site);
    };
    let op = isa.lift(bytes).operation();
    if pc_relative
        && low_reference.is_none_or(|reference| {
            isa.value_relocation(reference, op) != ValueRelocation::LowerPcRelative
        })
    {
        unknown!(UnsupportedMaterialization, low.site);
    }
    let SemanticOp::Integer {
        op: IntegerOp::Add,
        dest: register,
        left: Operand::Register(base),
        right: Operand::Immediate(immediate),
    } = op
    else {
        unknown!(UnsupportedMaterialization, low.site);
    };
    // The materialized word, as the machine computes it.
    let upper = if pc_relative {
        value.wrapping_add(high.site.get())
    } else {
        value
    };
    if base != high_register
        || register != high_register
        || upper.wrapping_add(immediate) != function.get()
    {
        unknown!(UnsupportedMaterialization, low.site);
    }
    let end = lifetime(
        Code {
            isa,
            bytes: code,
            address: owner.address,
        },
        &incoming,
        match length(second.length).and_then(|length| low.site.checked_add(Offset::from(length))) {
            Some(next) => next,
            None => unknown!(UnsupportedMaterialization, low.site),
        },
        register,
        &mut |store, control| {
            let mut field =
                locations.field(types, store.site, store.base, store.displacement, control)?;
            if field.is_none() {
                field =
                    locations.field(types, store.next, store.base, store.displacement, control)?;
            }
            let Some(field) = field else {
                return Ok(false);
            };
            proof.fields.insert(field);
            proof.stores.push(TypedStore {
                site: store.site,
                base: store.base,
                displacement: store.displacement,
                field,
            });
            Ok(true)
        },
        control,
    )?;
    Ok(match end {
        Lifetime::Redefined(site) if proof.fields.is_empty() => {
            proof.stop(UnknownUse::NoStorage, site)
        }
        Lifetime::Redefined(_) => proof,
        Lifetime::Unknown(reason, site) => proof.stop(reason, site),
    })
}

/// How the straight-line lifetime of a materialized register ends.
pub(super) enum Lifetime {
    /// An instruction at this site redefines the register.
    Redefined(Address<Image>),
    /// The proof stops at this site.
    Unknown(UnknownUse, Address<Image>),
}

/// A word store of the materialized register through another base: the
/// storage fields are asked at its site and, failing that, at the next one.
#[derive(Clone, Copy)]
pub(super) struct LifetimeStore {
    pub(super) site: Address<Image>,
    pub(super) next: Address<Image>,
    pub(super) base: Reg,
    pub(super) displacement: i32,
}

/// A function's code, its entry address and the decoder of its image.
#[derive(Clone, Copy)]
pub(super) struct Code<'c> {
    pub(super) isa: RiscvDecoder,
    pub(super) bytes: &'c [u8],
    pub(super) address: Address<Image>,
}

/// Walk the straight-line lifetime of `register` in `code` from `site`. Each word store of it through another base is
/// offered to `store`, which refuses it with `false` (an unknown write); any
/// other read escapes. An `incoming` site, an undecodable or non-base
/// instruction, or control flow ends the proof. The location queries walk
/// the same lifetime with no incoming site and every store accepted, so
/// they reach every store this walk can reach.
pub(super) fn lifetime(
    Code {
        isa,
        bytes: code,
        address,
    }: Code<'_>,
    incoming: &dyn Fn(Address<Image>) -> bool,
    mut site: Address<Image>,
    register: Reg,
    store: &mut dyn FnMut(LifetimeStore, &mut Work) -> Result<bool>,
    control: &mut Work,
) -> Result<Lifetime> {
    while let Some(bytes) = site
        .checked_sub(address)
        .and_then(|offset| code.get(offset.get() as usize..))
    {
        if bytes.is_empty() {
            break;
        }
        control.checkpoint(1)?;
        if incoming(site) {
            return Ok(Lifetime::Unknown(UnknownUse::IncomingPath, site));
        }
        let Some(decoded) = isa.decode(bytes) else {
            return Ok(Lifetime::Unknown(UnknownUse::IncompleteLifetime, site));
        };
        if !isa.is_base(bytes) || decoded.flow != InstructionFlow::Next {
            return Ok(Lifetime::Unknown(UnknownUse::ControlFlow, site));
        }
        let Some(next) =
            length(decoded.length).and_then(|length| site.checked_add(Offset::from(length)))
        else {
            return Ok(Lifetime::Unknown(UnknownUse::IncompleteLifetime, site));
        };
        let op = isa.lift(bytes).operation();
        if op.reads_register(register) {
            match op {
                SemanticOp::Memory {
                    kind: MemoryKind::Store,
                    base,
                    displacement,
                    width: oer_tools_analysis_riscv_decode::Width::Word,
                    source: Some(source),
                    ..
                } if source == register && base != register => {
                    let offered = LifetimeStore {
                        site,
                        next,
                        base,
                        displacement,
                    };
                    if !store(offered, control)? {
                        return Ok(Lifetime::Unknown(UnknownUse::UnknownWrite, site));
                    }
                }
                _ => return Ok(Lifetime::Unknown(UnknownUse::EscapedValue, site)),
            }
        }
        if op.destination_register() == Some(register) {
            return Ok(Lifetime::Redefined(site));
        }
        site = next;
    }
    Ok(Lifetime::Unknown(UnknownUse::IncompleteLifetime, site))
}

fn compatible(types: &TypeFacts, a: Field, b: Field) -> bool {
    let (Some(a_signature), Some(b_signature)) = (
        types.signatures.get(&a.subroutine),
        types.signatures.get(&b.subroutine),
    ) else {
        return true;
    };
    super::shape_matches(
        &types.shape(a_signature),
        &types.shape(b_signature),
        !a.foreign && !b.foreign,
    )
}
