//! Ownership: the owner type of every part, the divisions that let parts
//! of one instance observe or split each other's words, the partitions and
//! the one claim of the PAC root.

use oer_portable_address_space::Offset;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use oer_tools_registers_shape::{
    Error,
    mmio::{
        bits,
        render::{Call, Mode, Template, TypePlan, clean, render_methods, render_split_triggers},
    },
    names::{self, push_doc},
};

use super::{controls, irreducible};
use crate::{
    chip_model::{ChipModel, Location},
    chip_policy::{ChipPolicy, Claim, Holder, Part, PartId},
};

/// The words one part reaches, as byte offsets from its instance's base.
pub(super) struct PartWords {
    pub(super) owned: BTreeSet<Offset>,
    pub(super) observed: BTreeSet<Offset>,
    /// Words of write-trigger fields split by field: the part's fields.
    pub(super) triggers: BTreeMap<Offset, BTreeSet<String>>,
    /// Which of the owned and observed offsets are byte registers (8-bit
    /// registers of their own inside a word): listed apart, reached by
    /// byte accesses.
    pub(super) bytes: BTreeSet<Offset>,
    /// Byte registers of a shared part of the same instance the part only
    /// reads: no division joins them, and the shared part's block claims
    /// them.
    pub(super) observed_shared: BTreeSet<Offset>,
}

impl PartWords {
    /// The owned 32-bit words.
    fn owned_words(&self) -> BTreeSet<Offset> {
        self.owned.difference(&self.bytes).copied().collect()
    }
    /// The owned byte registers.
    fn owned_bytes(&self) -> BTreeSet<Offset> {
        self.owned.intersection(&self.bytes).copied().collect()
    }
    /// The observed 32-bit words.
    fn observed_words(&self) -> BTreeSet<Offset> {
        self.observed.difference(&self.bytes).copied().collect()
    }
    /// The observed byte registers.
    fn observed_bytes(&self) -> BTreeSet<Offset> {
        self.observed.intersection(&self.bytes).copied().collect()
    }
}

/// One part and where it lives.
pub(super) struct Owner<'p> {
    pub(super) id: PartId,
    pub(super) part: &'p Part,
    pub(super) partition: &'p str,
    pub(super) type_name: String,
    pub(super) base: u64,
    pub(super) words: PartWords,
    /// The division the part is a member of, if its instance's parts
    /// observe or split each other's words.
    pub(super) division: Option<usize>,
    /// The interrupt sources the policy names for the part.
    pub(super) sources: Vec<u16>,
    /// Whether each hart reaches its own copy of the part's words.
    pub(super) hart_local: bool,
}

impl Owner<'_> {
    pub(super) fn name(&self) -> &str {
        &self.part.name
    }

    fn mode(&self) -> Mode {
        if self.part.shared {
            Mode::Shared
        } else if self.part.read_only {
            Mode::Read
        } else {
            Mode::Owned
        }
    }

    /// The bits the part writes of a split trigger word at `offset`.
    pub(super) fn trigger_mask(&self, template: &Template<'_>, offset: Offset) -> u32 {
        self.words.triggers.get(&offset).map_or(0, |fields| {
            template
                .fields
                .iter()
                .filter(|field| fields.contains(&field.field.name))
                .fold(0, |mask, field| mask | field.mask())
        })
    }

    /// The part's own words as its block lists them: held words and, for a
    /// part alone on its block, the split trigger words it is the only
    /// part to hold fields of.
    fn listed(&self) -> BTreeSet<Offset> {
        let mut words = self.words.owned.clone();
        if self.division.is_none() {
            words.extend(self.words.triggers.keys());
        }
        words
    }
}

/// Parts of one instance that one block divides.
pub(super) struct Division {
    pub(super) instance: String,
    pub(super) type_name: String,
    /// Owner indices, in part order.
    pub(super) members: Vec<usize>,
    /// Whether each hart reaches its own copy of the divided words.
    pub(super) hart_local: bool,
}

impl Division {
    fn words(&self, owners: &[Owner<'_>]) -> BTreeSet<Offset> {
        let mut words = BTreeSet::new();
        for owner in self.members.iter().filter_map(|member| owners.get(*member)) {
            words.extend(&owner.words.owned);
            words.extend(owner.words.triggers.keys());
        }
        words
    }

    /// The byte registers of the divided block.
    fn bytes(&self, owners: &[Owner<'_>]) -> BTreeSet<Offset> {
        let mut bytes = BTreeSet::new();
        for owner in self.members.iter().filter_map(|member| owners.get(*member)) {
            bytes.extend(owner.words.owned_bytes());
        }
        bytes
    }

    /// The bytes of a shared part the divided block's parts observe.
    fn observed_shared(&self, owners: &[Owner<'_>]) -> BTreeSet<Offset> {
        let mut bytes = BTreeSet::new();
        for owner in self.members.iter().filter_map(|member| owners.get(*member)) {
            bytes.extend(&owner.words.observed_shared);
        }
        bytes
    }

    fn camel(&self) -> String {
        format!("{}Division", names::camel(&self.instance))
    }

    fn snake(&self) -> String {
        names::snake(&self.instance)
    }
}

/// Every part's words and divisions.
pub(super) struct Ownership<'p> {
    pub(super) owners: Vec<Owner<'p>>,
    pub(super) divisions: Vec<Division>,
    /// The hart count: the claims of a hart-local part or division.
    pub(super) harts: u32,
}

pub(super) fn plan<'p>(model: &ChipModel, policy: &'p ChipPolicy) -> Result<Ownership<'p>, Error> {
    let instances = model
        .instances()
        .iter()
        .map(|instance| (instance.name.as_str(), instance))
        .collect::<BTreeMap<_, _>>();
    // Each MMIO word's instance and offset.
    let mut words = BTreeMap::new();
    for register in model.registers() {
        let Location::Mmio { address } = register.location else {
            continue;
        };
        let Some(instance) = instances.get(register.instance.as_str()) else {
            continue;
        };
        words.insert(
            register.identity.as_str(),
            (
                register,
                offset_in(address, instance.base, &register.identity)?,
            ),
        );
    }
    let mut owners = Vec::new();
    let mut index = BTreeMap::new();
    for (partition_position, partition) in policy.partitions().iter().enumerate() {
        for (part_position, part) in partition.parts.iter().enumerate() {
            let id = PartId {
                partition: partition_position,
                part: part_position,
            };
            let entity = format!("{}.{}", partition.name, part.name);
            let instance = instances.get(part.instance.as_str()).ok_or_else(|| {
                Error::new(
                    &entity,
                    format!("instance {} is no MMIO instance", part.instance),
                )
            })?;
            let hart_local = instance.hart_local.is_some();
            match (hart_local && part.shared, part.hart_proof.is_some()) {
                (true, false) => {
                    return Err(Error::new(
                        &entity,
                        "a shared part is reached from every context of every hart; on a hart-local instance, whose words are each hart's own, it names the hart's proof each store takes (`hart-proof`)",
                    ));
                }
                (false, true) => {
                    return Err(Error::new(
                        &entity,
                        "a hart's proof belongs to a shared part on a hart-local instance",
                    ));
                }
                _ => {}
            }
            // The policy names each part's interrupts; its loader checked
            // each source is bound to the part's instance.
            let sources = part
                .interrupt
                .iter()
                .filter_map(|name| {
                    model
                        .interrupts()
                        .iter()
                        .find(|interrupt| interrupt.name == *name)
                        .map(|interrupt| interrupt.source)
                })
                .collect();
            index.insert(id, owners.len());
            owners.push(Owner {
                id,
                part,
                partition: &partition.name,
                type_name: instance.block_type.clone(),
                base: instance.base,
                words: PartWords {
                    owned: BTreeSet::new(),
                    observed: BTreeSet::new(),
                    triggers: BTreeMap::new(),
                    bytes: BTreeSet::new(),
                    observed_shared: BTreeSet::new(),
                },
                division: None,
                sources,
                hart_local,
            });
        }
    }
    // The words each part holds whole or by field.
    let mut splits: BTreeMap<(String, Offset), BTreeSet<usize>> = BTreeMap::new();
    for (identity, claim) in policy.claims() {
        let Some((register, offset)) = words.get(identity.as_str()) else {
            continue;
        };
        match claim {
            Claim::Whole(Holder::Part(id)) => {
                if let Some(owner) = index.get(id).and_then(|position| owners.get_mut(*position)) {
                    owner.words.owned.insert(*offset);
                    if bits(register.width) == 8 {
                        owner.words.bytes.insert(*offset);
                    }
                }
            }
            Claim::Whole(Holder::Unclaimed(_)) => {}
            Claim::Fields(fields) => {
                for (field, holder) in fields {
                    let Holder::Part(id) = holder else {
                        continue;
                    };
                    if let Some(position) = index.get(id)
                        && let Some(owner) = owners.get_mut(*position)
                    {
                        owner
                            .words
                            .triggers
                            .entry(*offset)
                            .or_default()
                            .insert(field.clone());
                        splits
                            .entry((register.instance.clone(), *offset))
                            .or_default()
                            .insert(*position);
                    }
                }
            }
        }
    }
    // What each part observes, and which parts must share one division.
    let holders = owners
        .iter()
        .enumerate()
        .flat_map(|(position, owner)| {
            owner
                .words
                .owned
                .iter()
                .map(move |offset| ((owner.part.instance.clone(), *offset), position))
        })
        .collect::<BTreeMap<_, _>>();
    let shared = owners
        .iter()
        .map(|owner| owner.part.shared)
        .collect::<Vec<_>>();
    let mut links = Vec::new();
    for (position, owner) in owners.iter_mut().enumerate() {
        let entity = format!("{}.{}", owner.partition, owner.part.name);
        for observed in &owner.part.observes {
            let mut found = false;
            for register in model.registers().iter().filter(|register| {
                register.instance == owner.part.instance
                    && (register.key == *observed
                        || register.identity == format!("{}.{observed}", owner.part.instance))
            }) {
                let Some((_, offset)) = words.get(register.identity.as_str()) else {
                    continue;
                };
                found = true;
                let holder = holders
                    .get(&(owner.part.instance.clone(), *offset))
                    .ok_or_else(|| {
                        Error::new(
                            &entity,
                            format!("observes {}, which no part holds", register.identity),
                        )
                    })?;
                // A shared part's register is reached from every context:
                // its observer reads it without a division (the policy
                // admits only a side-effect-free read of the instance's
                // own registers). Only its byte registers are observed so.
                if shared.get(*holder).copied().unwrap_or(false) {
                    if bits(register.width) != 8 {
                        return Err(Error::new(
                            &entity,
                            format!(
                                "observes {}, a shared part's {}-bit word; only a shared part's byte registers are observed apart",
                                register.identity,
                                bits(register.width)
                            ),
                        ));
                    }
                    owner.words.observed_shared.insert(*offset);
                    continue;
                }
                owner.words.observed.insert(*offset);
                if bits(register.width) == 8 {
                    owner.words.bytes.insert(*offset);
                }
                links.push((position, *holder));
            }
            if !found {
                return Err(Error::new(
                    &entity,
                    format!("observes {observed}, which is no word"),
                ));
            }
        }
    }
    for members in splits.values() {
        let mut members = members.iter();
        if let Some(first) = members.next() {
            for other in members {
                links.push((*first, *other));
            }
        }
    }
    // Connected parts form one division.
    let mut root = (0..owners.len()).collect::<Vec<_>>();
    fn find(root: &mut [usize], mut node: usize) -> usize {
        while let Some(&parent) = root.get(node) {
            if parent == node {
                break;
            }
            node = parent;
        }
        node
    }
    for (a, b) in links {
        let (a, b) = (find(&mut root, a), find(&mut root, b));
        if a != b
            && let Some(slot) = root.get_mut(a.max(b))
        {
            *slot = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for position in 0..owners.len() {
        groups
            .entry(find(&mut root, position))
            .or_default()
            .push(position);
    }
    let mut divisions = Vec::new();
    for members in groups.into_values().filter(|members| members.len() > 1) {
        let Some(first) = members.first().and_then(|first| owners.get(*first)) else {
            continue;
        };
        let instance = first.part.instance.clone();
        if members.len() > 4 {
            return Err(Error::new(
                &instance,
                format!(
                    "{} parts observe or split each other's words; one block divides into at most four",
                    members.len()
                ),
            ));
        }
        if let Some(shared) = members
            .iter()
            .filter_map(|member| owners.get(*member))
            .find(|owner| owner.part.shared)
        {
            return Err(Error::new(
                &format!("{}.{}", shared.partition, shared.part.name),
                "a shared part is alone on its block: no part observes or splits its words",
            ));
        }
        let division = Division {
            instance,
            type_name: first.type_name.clone(),
            members: members.clone(),
            hart_local: first.hart_local,
        };
        for member in &members {
            if let Some(owner) = owners.get_mut(*member) {
                owner.division = Some(divisions.len());
            }
        }
        divisions.push(division);
    }
    Ok(Ownership {
        owners,
        divisions,
        harts: model.hart_geometry.map_or(1, |geometry| geometry.harts),
    })
}

/// The owner items of the parts on instances of `plan`'s type, inside its
/// type module.
pub(super) fn render_type_owners(
    output: &mut String,
    plan: &TypePlan<'_>,
    ownership: &Ownership<'_>,
    model: &ChipModel,
    policy: &ChipPolicy,
) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    let mut claim = |name: String, entity: &str| -> Result<(), Error> {
        if names.insert(name.clone()) {
            Ok(())
        } else {
            Err(Error::new(
                entity,
                format!("its item `{name}` is another part's or division's"),
            ))
        }
    };
    for owner in ownership
        .owners
        .iter()
        .filter(|owner| owner.type_name == plan.name)
    {
        let entity = format!("{}.{}", owner.partition, owner.name());
        claim(owner.name().to_owned(), &entity)?;
        claim(format!("{}Words", owner.name()), &entity)?;
        claim(format!("{}Claim", owner.name()), &entity)?;
        render_owner(output, plan, ownership, owner, model, policy)?;
    }
    for division in ownership
        .divisions
        .iter()
        .filter(|division| division.type_name == plan.name)
    {
        claim(division.camel(), &division.instance)?;
        claim(format!("{}Claim", division.camel()), &division.instance)?;
        render_division(output, division, &ownership.owners);
    }
    Ok(())
}

/// The offset of the register at `address` from its instance's `base`.
///
/// # Errors
///
/// The register lies before its instance or past 32 bits of it.
pub(super) fn offset_in(address: u64, base: u64, entity: &str) -> Result<Offset, Error> {
    address
        .checked_sub(base)
        .and_then(|offset| u32::try_from(offset).ok())
        .map(Offset::new)
        .ok_or_else(|| Error::new(entity, "lies outside its instance's 32-bit offsets"))
}

fn list(words: impl IntoIterator<Item = Offset>) -> String {
    words
        .into_iter()
        .map(|word| format!("0x{word:x}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The instance `name`'s type, as a type's module sees it.
fn instance_path(name: &str) -> String {
    format!("super::instances::{}", names::camel(name))
}

/// The device registers of the instance `name`.
fn place(name: &str) -> String {
    format!("oer_portable_mmio::At<{}>", instance_path(name))
}

/// The base of the instance `name`, by its type.
fn base(name: &str) -> String {
    format!(
        "<{} as oer_portable_mmio::Instance>::BASE",
        instance_path(name)
    )
}

/// A byte-register list constant, or nothing for none.
fn byte_list(name: &str, bytes: &BTreeSet<Offset>) -> String {
    if bytes.is_empty() {
        String::new()
    } else {
        format!(
            "const {name}: &'static [usize] = &[{}];\n",
            list(bytes.iter().copied())
        )
    }
}

fn render_owner(
    output: &mut String,
    plan: &TypePlan<'_>,
    ownership: &Ownership<'_>,
    owner: &Owner<'_>,
    model: &ChipModel,
    policy: &ChipPolicy,
) -> Result<(), Error> {
    let name = owner.name();
    let entity = format!("{}.{}", owner.partition, name);
    let place = place(&owner.part.instance);
    let words = format!("{name}Words");
    let copy = owner.part.read_only && owner.part.copy;
    let registers = match owner.division {
        Some(division) => ownership
            .divisions
            .get(division)
            .map_or_else(String::new, Division::camel),
        None => words.clone(),
    };
    let inner = match (owner.division, copy) {
        (_, true) => format!("oer_portable_mmio::Reader<P, {registers}, {words}>"),
        (None, false) => format!("oer_portable_mmio::Block<P, {words}>"),
        (Some(_), false) => format!("oer_portable_mmio::Part<P, {registers}, {words}>"),
    };
    // Every word the part reaches is a 32-bit word its block lists.
    for offset in owner
        .listed()
        .iter()
        .chain(&owner.words.observed)
        .chain(&owner.words.observed_shared)
        .chain(owner.words.triggers.keys())
    {
        let Some((template, element)) = plan.element(*offset) else {
            return Err(Error::new(
                &entity,
                format!("no register lies at 0x{offset:x}"),
            ));
        };
        // A byte register is reached by its own byte accesses; a 16-bit
        // register by none yet: nothing uses one.
        if template.narrow()
            && (bits(template.width) != 8 || owner.words.triggers.contains_key(offset))
        {
            return Err(Error::new(
                &entity,
                format!(
                    "it reaches the {}-bit word {}; an owner reaches 32-bit words and whole byte registers",
                    bits(template.width),
                    element.name
                ),
            ));
        }
    }
    let _ = writeln!(
        output,
        "/// The `{}` part of `{}`.",
        name, owner.part.instance
    );
    if let Some(description) = &owner.part.description {
        output.push_str("///\n");
        push_doc(output, &clean(description), "");
    }
    if !owner.part.sources.is_empty() {
        let _ = writeln!(
            output,
            "///\n/// SOURCE: {}.",
            owner.part.sources.join(", ")
        );
    }
    let must_use = if copy {
        ""
    } else {
        "#[must_use = \"dropping a register owner permanently loses its register authority\"]\n"
    };
    // A shared part with a hart's proof is one type a hart: its stores take
    // that hart's proof.
    let (hart, hart_use) = if owner.part.hart_proof.is_some() {
        ("const H: u8, ", "H, ")
    } else {
        ("", "")
    };
    let _ = writeln!(
        output,
        "{must_use}pub struct {name}<{hart}P: oer_portable_mmio::Placement = {place}>({inner});\n"
    );
    if copy {
        let _ = writeln!(
            output,
            "impl<P: oer_portable_mmio::Placement> Clone for {name}<P> {{\nfn clone(&self) -> Self {{\n*self\n}}\n}}\n\n\
             impl<P: oer_portable_mmio::Placement> Copy for {name}<P> {{}}\n"
        );
    }
    // The word lists and the policy marker that derives their sharing.
    let sharing = if owner.part.shared { "Shared" } else { "Owned" };
    let listed = owner.listed();
    match owner.division {
        None => {
            let _ = writeln!(
                output,
                "/// The words [`{name}`] holds, as byte offsets from its instance's base.\n\
                 pub struct {words};\n\n\
                 impl oer_portable_mmio::Registers for {words} {{\ntype Sharing = oer_portable_mmio::sharing::{sharing};\nconst WORDS: &'static [usize] = &[{}];\n{bytes}{shared_bytes}}}\n\n\
                 impl oer_portable_mmio::Words for {words} {{\nconst OWNED: &'static [usize] = &[{}];\nconst OBSERVED: &'static [usize] = &[];\n{owned_bytes}{shared_bytes}}}\n",
                list(listed.difference(&owner.words.bytes).copied()),
                list(listed.difference(&owner.words.bytes).copied()),
                bytes = byte_list("BYTES", &owner.words.owned_bytes()),
                owned_bytes = byte_list("OWNED_BYTES", &owner.words.owned_bytes()),
                shared_bytes = byte_list("OBSERVED_SHARED_BYTES", &owner.words.observed_shared),
            );
            if owner.part.shared {
                let _ = writeln!(
                    output,
                    "// SOURCE: {}. The shared part's words are side-effect-free reads,\n\
                     // write-trigger strobes and one-field words stored whole.\n\
                     // The sharing marker grants SharedRegisters and derives Sync.\n",
                    owner.part.sources.join(", ")
                );
            }
            let _ = writeln!(
                output,
                "/// The part's device registers, as the PAC root claims them.\n\
                 pub type {name}Claim = oer_portable_mmio::Block<{place}, {words}>;\n"
            );
            let (wrap, wrap_host) = if copy {
                (
                    "Self(block.into_reader())".to_owned(),
                    "oer_portable_mmio::Block::host(words).map(|block| Self(block.into_reader()))",
                )
            } else {
                (
                    "Self(block)".to_owned(),
                    "oer_portable_mmio::Block::host(words).map(Self)",
                )
            };
            let _ = writeln!(
                output,
                "impl<{hart}P: oer_portable_mmio::Placement> {name}<{hart_use}P> {{\n\
                 /// The owner of the part's words: the PAC root's claim of its device\n\
                 /// registers, or a block over a test's memory.\n\
                 #[inline]\npub fn new(block: oer_portable_mmio::Block<P, {words}>) -> Self {{\n{wrap}\n}}\n}}\n\n\
                 impl<'a, {hart}> {name}<{hart_use}oer_portable_mmio::Host<'a>> {{\n\
                 /// The part over host memory, for tests of its accessors.\n\
                 pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_mmio::HostTooSmall> {{\n{wrap_host}\n}}\n}}\n"
            );
        }
        Some(_) => {
            let triggers = owner
                .words
                .triggers
                .keys()
                .map(|offset| {
                    let mask = plan
                        .element(*offset)
                        .map_or(0, |(template, _)| owner.trigger_mask(template, *offset));
                    format!("(0x{offset:x}, 0x{mask:08x})")
                })
                .collect::<Vec<_>>();
            let triggers = if triggers.is_empty() {
                String::new()
            } else {
                format!(
                    "const TRIGGERS: &'static [(usize, u32)] = &[{}];\n",
                    triggers.join(", ")
                )
            };
            let _ = writeln!(
                output,
                "/// The words [`{name}`] holds, observes and shares by field.\n\
                 pub struct {words};\n\n\
                 impl oer_portable_mmio::Words for {words} {{\n\
                 const OWNED: &'static [usize] = &[{}];\n\
                 const OBSERVED: &'static [usize] = &[{}];\n{triggers}{owned_bytes}{observed_bytes}{shared_bytes}}}\n",
                list(owner.words.owned_words().into_iter()),
                list(owner.words.observed_words().into_iter()),
                owned_bytes = byte_list("OWNED_BYTES", &owner.words.owned_bytes()),
                observed_bytes = byte_list("OBSERVED_BYTES", &owner.words.observed_bytes()),
                shared_bytes = byte_list("OBSERVED_SHARED_BYTES", &owner.words.observed_shared),
            );
        }
    }
    // One source names the part's `InterruptSource`; several, only its
    // `InterruptSources`, so the part never stands where one is expected.
    match owner.sources.as_slice() {
        [] => {}
        [source] => {
            let _ = writeln!(
                output,
                "impl<P: oer_portable_mmio::Placement> oer_portable_mmio::InterruptSource for {name}<P> {{\nconst SOURCE: oer_portable_mmio::SourceNumber = oer_portable_mmio::SourceNumber::new({source});\n}}\n"
            );
        }
        sources => {
            let _ = writeln!(
                output,
                "impl<P: oer_portable_mmio::Placement> oer_portable_mmio::InterruptSources for {name}<P> {{\nconst SOURCES: &'static [oer_portable_mmio::SourceNumber] = &[{}];\n}}\n",
                sources
                    .iter()
                    .map(|source| format!("oer_portable_mmio::SourceNumber::new({source})"))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
    }
    // The accessors.
    let mut body = String::new();
    let mode = owner.mode();
    // A snapshot's clear word is written only by its acknowledgement.
    let mut acknowledged = BTreeSet::new();
    for snapshot in &policy.file().interrupt_snapshots {
        if policy.owner(&snapshot.name) == Some(owner.id)
            && let Some(register) = model.register(&snapshot.clear)
            && let Location::Mmio { address } = register.location
        {
            acknowledged.insert(offset_in(address, owner.base, &register.identity)?);
        }
    }
    for template in plan
        .templates
        .iter()
        .filter(|_| owner.part.hart_proof.is_none())
    {
        let offsets = template
            .elements
            .iter()
            .map(|element| element.offset)
            .collect::<BTreeSet<_>>();
        for (reached, mode) in [
            (&owner.words.owned, mode),
            (&owner.words.observed, Mode::Read),
            (&owner.words.observed_shared, Mode::Read),
        ] {
            let held = offsets
                .iter()
                .filter(|offset| reached.contains(offset))
                .collect::<Vec<_>>();
            if held.is_empty() {
                continue;
            }
            let whole = held.len() == offsets.len()
                && !held.iter().any(|offset| acknowledged.contains(*offset));
            match (template.array, whole, template.templated()) {
                (Some((offset, stride, count)), true, _) => render_methods(
                    &mut body,
                    template,
                    &template.stem,
                    Call::Indexed {
                        offset,
                        stride,
                        count,
                    },
                    mode,
                )?,
                (_, true, false) => {
                    if let Some(offset) = held.first() {
                        render_methods(
                            &mut body,
                            template,
                            &template.stem,
                            Call::Fixed(**offset),
                            mode,
                        )?;
                    }
                }
                _ => {
                    for element in template
                        .elements
                        .iter()
                        .filter(|element| reached.contains(&element.offset))
                    {
                        render_methods(
                            &mut body,
                            template,
                            &element.stem,
                            Call::Fixed(element.offset),
                            if acknowledged.contains(&element.offset) {
                                Mode::Read
                            } else {
                                mode
                            },
                        )?;
                    }
                }
            }
        }
        for element in &template.elements {
            if let Some(fields) = owner.words.triggers.get(&element.offset)
                && !acknowledged.contains(&element.offset)
            {
                let stem = if template.templated() {
                    &element.stem
                } else {
                    &template.stem
                };
                if mode == Mode::Owned {
                    render_split_triggers(
                        &mut body,
                        template,
                        stem,
                        element.offset,
                        fields,
                        owner.division.is_some(),
                    );
                }
            }
        }
    }
    irreducible::render(&mut body, output, plan, owner, model, policy)?;
    if owner.part.hart_proof.is_none() {
        controls::render(&mut body, plan, owner, mode, model, &acknowledged)?;
    }
    if !body.is_empty() {
        let _ = writeln!(
            output,
            "impl<{hart}P: oer_portable_mmio::Placement> {name}<{hart_use}P> {{\n{body}}}\n"
        );
    }
    Ok(())
}

fn render_division(output: &mut String, division: &Division, owners: &[Owner<'_>]) {
    let division_bytes = division.bytes(owners);
    let bytes = format!(
        "{}{}",
        byte_list("BYTES", &division_bytes),
        byte_list("OBSERVED_SHARED_BYTES", &division.observed_shared(owners))
    );
    let name = division.camel();
    let snake = division.snake();
    let place = place(&division.instance);
    let members = division
        .members
        .iter()
        .filter_map(|member| owners.get(*member))
        .collect::<Vec<_>>();
    let parts = members
        .iter()
        .map(|owner| format!("{}<P>", owner.name()))
        .collect::<Vec<_>>()
        .join(", ");
    let words = members
        .iter()
        .map(|owner| format!("{}Words", owner.name()))
        .collect::<Vec<_>>()
        .join(", ");
    let bindings = members
        .iter()
        .map(|owner| names::camel_snake(owner.name()))
        .collect::<Vec<_>>();
    let wrapped = members
        .iter()
        .zip(&bindings)
        .map(|(owner, binding)| {
            if owner.part.read_only && owner.part.copy {
                format!("{}({binding}.into_reader())", owner.name())
            } else {
                format!("{}({binding})", owner.name())
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        output,
        "/// The words of `{}` its parts {} hold, which one block divides:\n\
         /// the parts observe or split each other's words.\n\
         pub struct {name};\n\n\
         impl oer_portable_mmio::Registers for {name} {{\ntype Sharing = oer_portable_mmio::sharing::Owned;\nconst WORDS: &'static [usize] = &[{}];\n{bytes}}}\n\n\
         /// The divided words' device registers, as the PAC root claims them.\n\
         pub type {name}Claim = oer_portable_mmio::Block<{place}, {name}>;\n\n\
         /// Divide the block into its parts.\n\
         #[inline]\npub fn {snake}_divide<P: oer_portable_mmio::Placement>(block: oer_portable_mmio::Block<P, {name}>) -> ({parts},) {{\n\
         let ({},) = block.divide::<({words},)>();\n\
         ({wrapped},)\n}}\n\n\
         /// The parts over host memory: one owner per part.\n\
         pub type {name}HostParts<'w> = ({},);\n\n\
         /// The parts over host memory, for tests of their accessors.\n\
         pub fn {snake}_host(words: &mut [u32]) -> Result<{name}HostParts<'_>, oer_portable_mmio::HostTooSmall> {{\n\
         oer_portable_mmio::Block::host(words).map({snake}_divide)\n}}\n",
        division.instance,
        members
            .iter()
            .map(|owner| format!("[`{}`]", owner.name()))
            .collect::<Vec<_>>()
            .join(", "),
        list(
            division
                .words(owners)
                .into_iter()
                .filter(|offset| !division_bytes.contains(offset))
        ),
        bindings.join(", "),
        members
            .iter()
            .map(|owner| format!("{}<oer_portable_mmio::Host<'w>>", owner.name()))
            .collect::<Vec<_>>()
            .join(", "),
    );
}

/// A nested tuple of at most eight elements per level.
fn nest(items: &[String]) -> String {
    if items.len() <= 8 {
        return format!("({},)", items.join(", "));
    }
    let chunk = items.len().div_ceil(8);
    let chunks = items.chunks(chunk).map(nest).collect::<Vec<_>>();
    format!("({},)", chunks.join(", "))
}

/// The partitions, the one claim of every owned word and the partition of
/// that claim, with the compile-time check that no two claimed blocks list
/// one word. A part or division on a hart-local instance is claimed once
/// per hart: its member is an array indexed by hart.
pub(super) fn render_root(
    output: &mut String,
    ownership: &Ownership<'_>,
    policy: &ChipPolicy,
    plans: &BTreeMap<&str, TypePlan<'_>>,
) -> Result<(), Error> {
    let module = |type_name: &str| {
        plans
            .get(type_name)
            .map_or_else(|| names::snake(type_name), |plan| plan.module.clone())
    };
    // The harts that claim a copy and each copy's binding suffix.
    let copies = |hart_local: bool| {
        let harts = if hart_local { ownership.harts } else { 1 };
        (0..harts).map(move |hart| {
            if hart_local {
                format!("_{hart}")
            } else {
                String::new()
            }
        })
    };
    output.push_str(
        "/// The ownership partitions of the typed register blocks and the one\n\
         /// claim the PAC root takes.\n\
         pub mod ownership {\n",
    );
    let mut members = BTreeSet::new();
    for partition in policy.partitions() {
        let member = names::ident(&partition.member);
        if !members.insert(member.clone()) {
            return Err(Error::new(
                &partition.name,
                "its member is another partition's",
            ));
        }
        push_doc(output, &clean(&partition.description), "");
        let _ = writeln!(output, "pub struct {} {{", partition.name);
        let mut fields = BTreeSet::new();
        for owner in ownership
            .owners
            .iter()
            .filter(|owner| owner.partition == partition.name)
        {
            let field = names::ident(&names::camel_snake(owner.name()));
            if !fields.insert(field.clone()) {
                return Err(Error::new(
                    &format!("{}.{}", partition.name, owner.name()),
                    "its member name is another part's",
                ));
            }
            let path = format!("super::{}::{}", module(&owner.type_name), owner.name());
            if owner.part.hart_proof.is_some() {
                let copies = (0..ownership.harts)
                    .map(|hart| format!("{path}<{hart}>"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(
                    output,
                    "/// The `{}` part of each hart: element `h` is hart `h`'s own copy\n\
                     /// of its words, whose stores take hart `h`'s proof.\n\
                     pub {field}: ({copies},),",
                    owner.name(),
                );
            } else if owner.hart_local {
                let _ = writeln!(
                    output,
                    "/// The `{}` part of each hart: element `h` is hart `h`'s own copy\n\
                     /// of its words, accessed only on hart `h`.\n\
                     pub {field}: [{path}; super::HARTS],",
                    owner.name(),
                );
            } else {
                let _ = writeln!(
                    output,
                    "/// The `{}` part.\npub {field}: {path},",
                    owner.name()
                );
            }
        }
        output.push_str("}\n\n");
    }
    output.push_str("/// Every partition.\npub struct Partitions {\n");
    for partition in policy.partitions() {
        let _ = writeln!(
            output,
            "/// [`{}`].\npub {}: {},",
            partition.name,
            names::ident(&partition.member),
            partition.name
        );
    }
    output.push_str("}\n\n");
    // One claim per standalone part and per division, per hart when its
    // instance is hart-local.
    let mut claims = Vec::new();
    let mut bindings = Vec::new();
    // The blocks every hart's context holds, and the blocks of one hart's
    // own copies (the same list for every hart).
    let mut common = Vec::new();
    let mut local = Vec::new();
    let mut statements = String::new();
    for (position, owner) in ownership.owners.iter().enumerate() {
        if owner.division.is_some() {
            continue;
        }
        let path = format!("super::{}::{}", module(&owner.type_name), owner.name());
        for suffix in copies(owner.hart_local) {
            claims.push(format!("{path}Claim"));
            let binding = format!("claim_{position}{suffix}");
            let _ = writeln!(
                statements,
                "let owner_{position}{suffix} = {path}::new({binding});"
            );
            bindings.push(binding);
        }
        let blocks = vec![format!(
            "({}, <{path}Words as oer_portable_mmio::Registers>::WORDS, <{path}Words as oer_portable_mmio::Registers>::BYTES)",
            base(&owner.part.instance)
        )];
        if owner.hart_local {
            local.extend(blocks);
        } else {
            common.extend(blocks);
        }
    }
    for (position, division) in ownership.divisions.iter().enumerate() {
        let path = format!(
            "super::{}::{}",
            module(&division.type_name),
            division.camel()
        );
        for suffix in copies(division.hart_local) {
            claims.push(format!("{path}Claim"));
            let binding = format!("division_{position}{suffix}");
            let owners = division
                .members
                .iter()
                .map(|member| format!("owner_{member}{suffix}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                statements,
                "let ({owners},) = super::{}::{}_divide({binding});",
                module(&division.type_name),
                division.snake()
            );
            bindings.push(binding);
        }
        let blocks = vec![format!(
            "({}, <{path} as oer_portable_mmio::Registers>::WORDS, <{path} as oer_portable_mmio::Registers>::BYTES)",
            base(&division.instance)
        )];
        if division.hart_local {
            local.extend(blocks);
        } else {
            common.extend(blocks);
        }
    }
    let per_hart = if local.is_empty() {
        ""
    } else {
        "\n/// A hart-local part's or division's claim is listed once per hart, hart 0 first."
    };
    let _ = writeln!(
        output,
        "/// The device registers of every part, which the PAC root takes with\n\
         /// one `oer_portable_mmio::assume_owned`.{per_hart}\n\
         pub type Claims = {};\n",
        nest(&claims)
    );
    let mut built = String::from("Partitions {\n");
    for partition in policy.partitions() {
        let _ = writeln!(
            built,
            "{}: {} {{",
            names::ident(&partition.member),
            partition.name
        );
        for (position, owner) in ownership
            .owners
            .iter()
            .enumerate()
            .filter(|(_, owner)| owner.partition == partition.name)
        {
            let field = names::ident(&names::camel_snake(owner.name()));
            if owner.hart_local {
                let elements = copies(true)
                    .map(|suffix| format!("owner_{position}{suffix}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                if owner.part.hart_proof.is_some() {
                    let _ = writeln!(built, "{field}: ({elements},),");
                } else {
                    let _ = writeln!(built, "{field}: [{elements}],");
                }
            } else {
                let _ = writeln!(built, "{field}: owner_{position},");
            }
        }
        built.push_str("},\n");
    }
    built.push_str("}\n");
    let _ = writeln!(
        output,
        "/// Give every claimed part to its owner in its partition.\n\
         #[inline]\npub fn partition(claims: Claims) -> Partitions {{\n\
         let {} = claims;\n{statements}{built}}}\n",
        nest(&bindings),
    );
    if local.is_empty() {
        let _ = writeln!(
            output,
            "const _: () = if !oer_portable_mmio::check::disjoint_blocks(&[{}]) {{\n\
             panic!(\"no two claimed blocks list the same word or byte\")\n}};",
            common.join(", ")
        );
    } else {
        output.push_str(
            "// Each hart reaches its own copy of a hart-local block at one address, so\n\
             // each hart's context is checked alone: every other block with that hart's copies.\n",
        );
        for hart in 0..ownership.harts {
            let _ = writeln!(
                output,
                "const _: () = if !oer_portable_mmio::check::disjoint_blocks(&[{}]) {{\n\
                 panic!(\"no two claimed blocks of hart {hart}'s context list the same word or byte\")\n}};",
                common
                    .iter()
                    .chain(&local)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    output.push_str("}\n\n");
    Ok(())
}
