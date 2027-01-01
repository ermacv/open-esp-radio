//! Ownership: the owner type of every part, the divisions that let parts
//! of one instance observe or split each other's words, the partitions and
//! the one claim of the PAC root.

use oer_portable_values_address_space::Offset;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use oer_build_registers_shape::{
    Error,
    mmio::{
        bits,
        forms::Site,
        owner::{self, Held, Reached},
        render::{Mode, TypePlan, clean},
    },
    names::{self, push_doc},
};

use super::{controls, irreducible};
use crate::{
    chip_model::{ChipModel, Control, Location},
    chip_policy::{ChipPolicy, Claim, Holder, Part, PartId},
};

/// A clock's gate or a power that keeps the registers of its instance.
pub(super) struct Gate {
    /// The module of its role's type.
    kind: &'static str,
    role: String,
    sources: Vec<String>,
}

/// One part and where it lives.
pub(super) struct Owner<'p> {
    pub(super) id: PartId,
    pub(super) part: &'p Part,
    pub(super) partition: &'p str,
    pub(super) type_name: String,
    pub(super) base: u64,
    pub(super) words: Reached,
    /// The division the part is a member of, if its instance's parts
    /// observe or split each other's words.
    pub(super) division: Option<usize>,
    /// The part is a division of its instance's unit, whose crate has its
    /// type and its accessors: the module of them and the division.
    pub(super) unit: Option<(String, &'p str)>,
    /// What the part's registers stand behind, the clock first: the part is given out shut by all of it.
    pub(super) shut: Vec<Gate>,
    /// The interrupt sources the policy names for the part.
    pub(super) sources: Vec<u16>,
    /// Whether each hart reaches its own copy of the part's words.
    pub(super) hart_local: bool,
}

impl Owner<'_> {
    pub(super) fn name(&self) -> &str {
        &self.part.name
    }

    pub(super) fn mode(&self) -> Mode {
        if self.part.shared {
            Mode::Shared
        } else if self.part.read_only {
            Mode::Read
        } else {
            Mode::Owned
        }
    }

    /// The part as the shape renders an owner; `acknowledged` are the clear
    /// words of its snapshots.
    fn shape(&self, ownership: &Ownership<'_>, acknowledged: BTreeSet<Offset>) -> owner::Owner<'_> {
        owner::Owner {
            entity: format!("{}.{}", self.partition, self.name()),
            name: self.name(),
            of: &self.part.instance,
            description: self.part.description.as_deref(),
            sources: &self.part.sources,
            held: match self.mode() {
                Mode::Shared => Held::Shared {
                    hart_proof: self.part.hart_proof.is_some(),
                    copy: self.part.copy,
                },
                Mode::Read => Held::Read {
                    copy: self.part.copy,
                },
                Mode::Owned if self.part.lent => Held::Lent,
                Mode::Owned => Held::Owned,
            },
            hart_local: self.hart_local,
            words: &self.words,
            division: self
                .division
                .and_then(|division| ownership.divisions.get(division))
                .map(Division::camel),
            place: Some(place(&self.part.instance)),
            acknowledged,
        }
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
            let type_name = instance.block.type_name().ok_or_else(|| {
                Error::new(
                    &entity,
                    format!(
                        "instance {} is unread: no type has its words",
                        part.instance
                    ),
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
                type_name: type_name.to_owned(),
                base: instance.base,
                words: Reached::default(),
                division: None,
                unit: model
                    .unit_of(&part.instance)
                    .zip(part.division.as_deref())
                    .map(|(placed, division)| (placed.module(), division)),
                shut: Vec::new(),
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
    shut_behind_gates(model, &mut owners);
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
    // A unit's divisions share a block as their unit says.
    links.retain(|(a, _)| owners.get(*a).is_none_or(|owner| owner.unit.is_none()));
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
        if let Some(alone) = members
            .iter()
            .filter_map(|member| owners.get(*member))
            .find(|owner| owner.part.shared || owner.part.lent)
        {
            return Err(Error::new(
                &format!("{}.{}", alone.partition, alone.part.name),
                "a shared or a lent part is alone on its block: no part observes or splits its words",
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

/// Say of each part with a word behind its instance's gate, its memories' power or a condition by which roles of its
/// unit it is shut. A division with an interrupt's output is its handler's and stays open: the handler runs while the
/// line is open, and the line is open while the block's owner holds the proof.
fn shut_behind_gates(model: &ChipModel, owners: &mut [Owner<'_>]) {
    for instance in model.instances() {
        let kept = |kind, rows: &'_ [Control]| -> Vec<_> {
            rows.iter()
                .filter_map(|row| Some((row, row.registers.as_ref()?)))
                .map(|(row, behind)| {
                    let words = Offset::new(behind.from)..=Offset::new(u32::MAX);
                    (kind, row.role.clone(), words, behind.sources.clone())
                })
                .collect()
        };
        let conditions = instance.conditions.iter().map(|row| {
            let last = row
                .before
                .map_or(u32::MAX, |before| before.saturating_sub(1));
            let words = Offset::new(0)..=Offset::new(last);
            (CONDITIONS, row.role.clone(), words, row.sources.clone())
        });
        for (kind, role, words, sources) in kept(CLOCKS, &instance.clocks)
            .into_iter()
            .chain(kept(POWERS, &instance.powers))
            .chain(conditions)
        {
            for owner in owners.iter_mut().filter(|owner| {
                owner.part.instance == instance.name
                    && owner.part.interrupt.is_empty()
                    && owner
                        .words
                        .owned
                        .iter()
                        .chain(owner.words.triggers.keys())
                        .any(|offset| words.contains(offset))
            }) {
                owner.shut.push(Gate {
                    kind,
                    role: role.clone(),
                    sources: sources.clone(),
                });
            }
        }
    }
}

/// The modules of the roles that a part is shut by.
const CLOCKS: &str = "clocks";
const POWERS: &str = "powers";
const CONDITIONS: &str = "conditions";

/// The type of the role of `gate`, which `owner` stands behind: its unit's, or beside the type of a chip's own block,
/// whose module `module` gives.
fn gate_role(owner: &Owner<'_>, gate: &Gate, module: &impl Fn(&str) -> String) -> String {
    let module = owner.unit.as_ref().map_or_else(
        || format!("super::{}", module(&owner.type_name)),
        |(module, _)| module.clone(),
    );
    format!("{module}::{}::{}", gate.kind, names::camel(&gate.role))
}

/// What a shut part stands on: the type of its one role, or of all of them together. None of an open part.
fn stands_on(owner: &Owner<'_>, module: &impl Fn(&str) -> String) -> Option<String> {
    let roles: Vec<_> = owner
        .shut
        .iter()
        .map(|gate| gate_role(owner, gate, module))
        .collect();
    match roles.as_slice() {
        [] => None,
        [role] => Some(role.clone()),
        roles => Some(format!("({})", roles.join(", "))),
    }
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
    for (kind, what, doc) in [
        (
            CLOCKS,
            "clock",
            "/// The clocks whose gate keeps the block's registers, a type each: the gate's owner says of which\n\
             /// value it is the proof that one is open (`oer_portable_machine_mmio::StandsOn`).\n",
        ),
        (
            POWERS,
            "power",
            "/// The powers that keep the block's memories, a type each: the switch's owner says of which\n\
             /// value it is the proof that one is on (`oer_portable_machine_mmio::StandsOn`).\n",
        ),
        (
            CONDITIONS,
            "condition",
            "/// What the block's registers stand on that no one bit switches, a type each: whoever sets it up says of\n\
             /// which value it is the proof that it is there (`oer_portable_machine_mmio::StandsOn`).\n",
        ),
    ] {
        let gates = ownership
            .owners
            .iter()
            .filter(|owner| owner.type_name == plan.name && owner.unit.is_none())
            .flat_map(|owner| &owner.shut)
            .filter(|gate| gate.kind == kind)
            .map(|gate| (gate.role.as_str(), gate.sources.join(", ")))
            .collect::<BTreeMap<_, _>>();
        if gates.is_empty() {
            continue;
        }
        let _ = writeln!(output, "{doc}pub mod {kind} {{");
        for (role, sources) in gates {
            let _ = writeln!(
                output,
                "/// The {what} `{role}`.\n///\n/// SOURCE: {sources}.\npub enum {} {{}}",
                names::camel(role)
            );
        }
        output.push_str("}\n\n");
    }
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
        owner::render_division(
            output,
            &owner::Division {
                name: division.camel(),
                stem: division.snake(),
                of: &division.instance,
                place: Some(place(&division.instance)),
                members: division
                    .members
                    .iter()
                    .filter_map(|member| ownership.owners.get(*member))
                    .map(|member| member.shape(ownership, BTreeSet::new()))
                    .collect(),
            },
        );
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

/// The instance `name`'s type, as a type's module sees it.
fn instance_path(name: &str) -> String {
    format!("super::instances::{}", names::camel(name))
}

/// The device registers of the instance `name`.
fn place(name: &str) -> String {
    format!("oer_portable_machine_mmio::At<{}>", instance_path(name))
}

/// The base of the instance `name`, by its type.
fn base(name: &str) -> String {
    format!(
        "<{} as oer_portable_machine_mmio::Instance>::BASE",
        instance_path(name)
    )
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
    let shape = owner.shape(ownership, acknowledged);
    owner::render_owner(output, plan, &shape)?;
    // One source names the part's `InterruptSource`; several, only its
    // `InterruptSources`, so the part never stands where one is expected.
    let (hart, hart_use) = shape.hart();
    match owner.sources.as_slice() {
        [] => {}
        [source] => {
            let _ = writeln!(
                output,
                "impl<{hart}P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::InterruptSource for {name}<{hart_use}P> {{\nconst SOURCE: oer_portable_machine_mmio::SourceNumber = oer_portable_machine_mmio::SourceNumber::new({source});\n}}\n"
            );
        }
        sources => {
            let _ = writeln!(
                output,
                "impl<{hart}P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::InterruptSources for {name}<{hart_use}P> {{\nconst SOURCES: &'static [oer_portable_machine_mmio::SourceNumber] = &[{}];\n}}\n",
                sources
                    .iter()
                    .map(|source| format!("oer_portable_machine_mmio::SourceNumber::new({source})"))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
    }
    let mut body = String::new();
    owner::render_accessors(&mut body, plan, &shape)?;
    let offset_of = |entity: &str, identity: &str| {
        let register = model
            .register(identity)
            .ok_or_else(|| Error::new(entity, format!("{identity} is no register element")))?;
        let Location::Mmio { address } = register.location else {
            return Err(Error::new(
                entity,
                format!("{identity} is no MMIO register"),
            ));
        };
        offset_in(address, owner.base, identity)
    };
    let site = Site {
        plan,
        owner: &shape,
        offset_of: &offset_of,
    };
    irreducible::render(&mut body, output, &site, owner, policy)?;
    if owner.part.hart_proof.is_none() {
        controls::render(
            &mut body,
            output,
            plan,
            owner,
            owner.mode(),
            model,
            &shape.acknowledged,
        )?;
    }
    owner::render_impl(output, &shape, &body);
    Ok(())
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
/// per hart: its member is a tuple of each hart's own type.
pub(super) fn render_root(
    output: &mut String,
    ownership: &Ownership<'_>,
    model: &ChipModel,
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
        // A part of one hart has the address of the other harts' copies, so no memory of a test
        // stands for it: its partition is the chip's alone.
        let placed = ownership
            .owners
            .iter()
            .filter(|owner| owner.partition == partition.name)
            .all(|owner| !owner.hart_local);
        let of = if placed {
            "<P: oer_portable_machine_mmio::Places = oer_portable_machine_mmio::ChipPlaces>"
        } else {
            ""
        };
        let _ = writeln!(output, "pub struct {}{of} {{", partition.name);
        let mut hooked = String::new();
        // The divisions whose members the partition has, each with the fields of its members.
        let mut divided: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
        let mut fields = BTreeSet::new();
        for (position, owner) in ownership
            .owners
            .iter()
            .enumerate()
            .filter(|(_, owner)| owner.partition == partition.name)
        {
            let field = names::ident(&names::camel_snake(owner.name()));
            if !fields.insert(field.clone()) {
                return Err(Error::new(
                    &format!("{}.{}", partition.name, owner.name()),
                    "its member name is another part's",
                ));
            }
            let named = match &owner.unit {
                Some((module, division)) => format!("{module}::{division}"),
                None => format!("super::{}::{}", module(&owner.type_name), owner.name()),
            };
            let path = match &owner.unit {
                _ if placed => {
                    format!("{named}<P::At<{}>>", instance_path(&owner.part.instance))
                }
                Some(_) => format!("{named}<{}>", place(&owner.part.instance)),
                None => named.clone(),
            };
            let made = if let Some(division) = owner.division {
                divided
                    .entry(division)
                    .or_default()
                    .insert(position, field.clone());
                field.clone()
            } else {
                format!("{named}::new(oer_portable_machine_mmio::Block::hooked(hook))")
            };
            let _ = if !owner.shut.is_empty() {
                writeln!(
                    hooked,
                    "{field}: oer_portable_machine_mmio::Shut::new({made}),"
                )
            } else if made == field {
                writeln!(hooked, "{field},")
            } else {
                writeln!(hooked, "{field}: {made},")
            };
            if owner.hart_local {
                let copies = (0..ownership.harts)
                    .map(|hart| match &owner.unit {
                        Some(_) => format!("{named}<{hart}, {}>", place(&owner.part.instance)),
                        None => format!("{named}<{hart}>"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let held = if owner.part.hart_proof.is_some() {
                    "whose stores take hart `h`'s proof"
                } else {
                    "accessed only on hart `h`"
                };
                let _ = writeln!(
                    output,
                    "/// The `{}` part of each hart: element `h` is hart `h`'s own copy\n\
                     /// of its words, {held}.\n\
                     pub {field}: ({copies},),",
                    owner.name(),
                );
            } else if let Some(roles) = stands_on(owner, &module) {
                let _ = writeln!(
                    output,
                    "/// The `{}` part, whose registers the proof of what they stand on opens.\n\
                     pub {field}: oer_portable_machine_mmio::Shut<{path}, {roles}>,",
                    owner.name()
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
        if placed {
            let mut divisions = String::new();
            for (index, given) in &divided {
                let Some(division) = ownership.divisions.get(*index) else {
                    continue;
                };
                let members = division
                    .members
                    .iter()
                    .map(|member| given.get(member).map_or("_", String::as_str))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(
                    divisions,
                    "let ({members},) = super::{}::{}_divide(oer_portable_machine_mmio::Block::hooked(hook));",
                    module(&division.type_name),
                    division.snake()
                );
            }
            let _ = writeln!(
                output,
                "#[cfg(feature = \"test-support\")]\n\
                 impl<'a, H: oer_portable_machine_mmio::hook::Hook> {}<oer_portable_machine_mmio::hook::HookedPlaces<'a, H>> {{\n\
                 /// The partition over the memories of `hook`, each part shut where the chip's is.\n\
                 pub fn hooked(hook: &'a H) -> Self {{\n{divisions}Self {{\n{hooked}}}\n}}\n}}\n",
                partition.name
            );
        }
    }
    // An instance's gate by the instance, for the gate's owner: he knows the instance and no unit.
    let gates = ownership
        .owners
        .iter()
        .flat_map(|owner| owner.shut.iter().map(move |gate| (owner, gate)))
        .filter(|(_, gate)| gate.kind == CLOCKS)
        .map(|(owner, gate)| {
            (
                owner.part.instance.as_str(),
                gate_role(owner, gate, &module),
            )
        })
        .collect::<BTreeMap<_, _>>();
    if !gates.is_empty() {
        output.push_str(
            "/// The clock's role behind whose gate the registers of each instance stand, by the instance: the owner of\n\
             /// the gate says by it which value is the proof (`oer_portable_machine_mmio::StandsOn`).\n\
             pub mod gates {\n",
        );
        for (instance, role) in gates {
            let _ = writeln!(
                output,
                "/// `{instance}`'s.\npub type {} = {};",
                names::camel(instance),
                role.replacen("super::", "super::super::", 1)
            );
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
        if owner.division.is_some() || owner.unit.is_some() {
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
            "({}, <{path}Words as oer_portable_machine_mmio::Registers>::WORDS, <{path}Words as oer_portable_machine_mmio::Registers>::BYTES)",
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
            "({}, <{path} as oer_portable_machine_mmio::Registers>::WORDS, <{path} as oer_portable_machine_mmio::Registers>::BYTES)",
            base(&division.instance)
        )];
        if division.hart_local {
            local.extend(blocks);
        } else {
            common.extend(blocks);
        }
    }
    // Each instance of a unit: the claims its unit states, those with an
    // owned division. A division of such a claim no part names is given to
    // nobody.
    let mut claimed = 0_usize;
    for instance in model.instances() {
        let Some(placed) = model.unit_of(&instance.name) else {
            continue;
        };
        let owned = |division: &str| {
            ownership.owners.iter().position(|owner| {
                owner.part.instance == instance.name
                    && owner.unit.as_ref().is_some_and(|(_, of)| *of == division)
            })
        };
        let module = placed.module();
        for claim in placed.unit.claims() {
            let owners = claim
                .divisions
                .iter()
                .map(|division| owned(division))
                .collect::<Vec<_>>();
            if owners.iter().all(Option::is_none) {
                continue;
            }
            let words = format!("{module}::{}", claim.words);
            for suffix in copies(placed.unit.hart_local()) {
                let binding = format!("unit_{claimed}{suffix}");
                claims.push(format!(
                    "oer_portable_machine_mmio::Block<{}, {words}>",
                    place(&instance.name)
                ));
                let given = owners
                    .iter()
                    .map(|owner| {
                        owner.map_or_else(
                            || "_".to_owned(),
                            |position| format!("owner_{position}{suffix}"),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                // A part that nobody takes leaves the hart of its division unsaid.
                let hart = suffix
                    .strip_prefix('_')
                    .map_or_else(String::new, |hart| format!("::<{hart}, _>"));
                let _ = match &claim.divide {
                    Some(divide) => writeln!(
                        statements,
                        "let ({given},) = {module}::{divide}{hart}({binding});"
                    ),
                    None => writeln!(
                        statements,
                        "let {given} = {module}::{}{hart}::new({binding});",
                        claim.divisions.join("")
                    ),
                };
                bindings.push(binding);
            }
            claimed += 1;
            let blocks = if placed.unit.hart_local() {
                &mut local
            } else {
                &mut common
            };
            blocks.push(format!(
                "({}, <{words} as oer_portable_machine_mmio::Registers>::WORDS, <{words} as oer_portable_machine_mmio::Registers>::BYTES)",
                base(&instance.name)
            ));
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
         /// one `oer_portable_machine_mmio::assume_owned`.{per_hart}\n\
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
                let _ = writeln!(built, "{field}: ({elements},),");
            } else if !owner.shut.is_empty() {
                let _ = writeln!(
                    built,
                    "{field}: oer_portable_machine_mmio::Shut::new(owner_{position}),"
                );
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
            "const _: () = if !oer_portable_machine_mmio::check::disjoint_blocks(&[{}]) {{\n\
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
                "const _: () = if !oer_portable_machine_mmio::check::disjoint_blocks(&[{}]) {{\n\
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
