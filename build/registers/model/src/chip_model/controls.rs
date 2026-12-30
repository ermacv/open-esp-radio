//! Fixed cross-instance hardware links, resolved against expanded MMIO fields.

use oer_portable_values_bounded::{Index, Length};
use std::collections::{BTreeMap, BTreeSet};

use oer_build_registers_shape::mmio::{
    self, Context, ExpansionBudget, FieldClass, ONE_BIT, bits, check_name,
};

use super::{
    ExpandedField, ExpandedRegister, Location, RootFile,
    error::{Error, ErrorKind, refused},
};

/// The kind of a fixed instance control.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ControlKind {
    Clock,
    Reset,
    Mux,
    /// A bit that as one takes the power of an instance's memories off.
    Power,
}

impl ControlKind {
    fn label(self) -> &'static str {
        match self {
            Self::Clock => "clock gate",
            Self::Reset => "reset",
            Self::Mux => "mux",
            Self::Power => "power switch",
        }
    }
}

/// The dictionary of a field that is a clock's gate, and that of one that is a reset:
/// what the field's own type says it is.
const GATE: &str = "CLOCK_GATE";
const RESET: &str = "RESET";

/// A checked field reference with its absolute register address and bit range.
#[derive(Clone, Debug)]
pub struct ResolvedField {
    pub identity: String,
    pub address: u64,
    pub low: Index<32>,
    pub width: Length<32>,
    pub class: FieldClass,
}

/// One instance's fixed link; mux inputs use checked numeric encodings.
#[derive(Clone, Debug)]
pub struct ExpandedControl {
    pub instance: String,
    pub role: String,
    pub kind: ControlKind,
    pub field: ResolvedField,
    pub inputs: BTreeMap<u32, String>,
    pub sources: Vec<String>,
}

/// A vendor's named gate group at absolute field identities and addresses.
#[derive(Clone, Debug)]
pub struct ExpandedGateGroup {
    pub name: String,
    pub fields: Vec<ResolvedField>,
    pub sources: Vec<String>,
}

pub(super) struct Controls {
    pub links: Vec<ExpandedControl>,
    pub groups: Vec<ExpandedGateGroup>,
}

pub(super) fn expand(
    context: Context<'_>,
    root: &RootFile,
    registers: &[ExpandedRegister],
    budget: &mut ExpansionBudget,
) -> Result<Controls, Error> {
    let count = preflight(context, root, budget)?;
    let fields = registers
        .iter()
        .filter_map(|register| match register.location {
            Location::Mmio { address } => Some(
                register
                    .fields
                    .iter()
                    .map(move |field| (field.identity.as_str(), (field, address))),
            ),
            Location::AnalogI2c(_) => None,
        })
        .flatten()
        .collect::<BTreeMap<_, _>>();
    let resolve = |entity: &str, identity: &str, kind: ControlKind| {
        let (field, address) = fields.get(identity).ok_or_else(|| {
            refused(
                context,
                entity,
                ErrorKind::UnknownField(identity.to_owned()),
            )
        })?;
        let valid_class = match kind {
            ControlKind::Reset => matches!(
                field.class,
                FieldClass::Plain | FieldClass::WriteOnly | FieldClass::WriteTrigger
            ),
            ControlKind::Clock | ControlKind::Mux | ControlKind::Power => {
                field.class == FieldClass::Plain
            }
        };
        if !valid_class || (kind != ControlKind::Mux && field.width != ONE_BIT) {
            return Err(refused(
                context,
                entity,
                ErrorKind::ControlField {
                    field: identity.to_owned(),
                    kind: kind.label(),
                    class: field.class.label(),
                    width: field.width.get(),
                },
            ));
        }
        // The field's own type says what it is, so a row of the other kind is a wrong row.
        let other = match kind {
            ControlKind::Clock => [RESET].as_slice(),
            ControlKind::Reset => &[GATE],
            ControlKind::Mux | ControlKind::Power => &[GATE, RESET],
        };
        if let Some(says) = field
            .dictionary
            .as_deref()
            .filter(|dictionary| other.contains(dictionary))
        {
            return Err(refused(
                context,
                entity,
                ErrorKind::Control(format!(
                    "{identity} is linked as a {}, and its type says {says}",
                    kind.label()
                )),
            ));
        }
        if kind != ControlKind::Mux && field.class == FieldClass::Plain && field.values.is_empty() {
            return Err(refused(
                context,
                entity,
                ErrorKind::Control(format!(
                    "{identity} is linked as a {}, and its type names no value of it",
                    kind.label()
                )),
            ));
        }
        Ok(ResolvedField {
            identity: field.identity.clone(),
            address: *address,
            low: field.low,
            width: field.width,
            class: field.class,
        })
    };
    let clocks = check_clock_sources(context, root)?;
    let mut links = Vec::new();
    links
        .try_reserve_exact(count)
        .map_err(|error| refused(context, &root.chip, mmio::ErrorKind::Allocation(error)))?;
    let mut users: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut field_kinds: BTreeMap<&str, ControlKind> = BTreeMap::new();
    let mut mux_inputs = BTreeMap::new();
    for instance in &root.instances {
        check_registers_behind(context, instance)?;
        check_ungated(context, instance)?;
        check_conditions(context, instance)?;
        let mut roles = BTreeSet::new();
        let controls = instance
            .clocks
            .iter()
            .map(|control| {
                (
                    ControlKind::Clock,
                    &control.role,
                    &control.field,
                    &control.sources,
                    None,
                )
            })
            .chain(instance.resets.iter().map(|control| {
                (
                    ControlKind::Reset,
                    &control.role,
                    &control.field,
                    &control.sources,
                    None,
                )
            }))
            .chain(instance.powers.iter().map(|control| {
                (
                    ControlKind::Power,
                    &control.role,
                    &control.field,
                    &control.sources,
                    None,
                )
            }))
            .chain(instance.muxes.iter().map(|mux| {
                (
                    ControlKind::Mux,
                    &mux.role,
                    &mux.field,
                    &mux.sources,
                    Some(&mux.inputs),
                )
            }));
        for (kind, role, identity, sources, inputs) in controls {
            let entity = format!("{}.{kind:?}.{role}", instance.name);
            if !is_role(role) {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Control("role must be lowercase-kebab".to_owned()),
                ));
            }
            if !roles.insert((kind, role)) {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Control("each kind/role occurs once per instance".to_owned()),
                ));
            }
            context.sources(&entity, sources)?;
            if identity.split('.').next() == Some(instance.name.as_str()) {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Control(format!(
                        "{identity} belongs to this instance; in-block controls belong to the block type"
                    )),
                ));
            }
            let field = resolve(&entity, identity, kind)?;
            if let Some(previous) = field_kinds.insert(identity, kind)
                && previous != kind
            {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Control(format!(
                        "{identity} is used as both {} and {}",
                        previous.label(),
                        kind.label()
                    )),
                ));
            }
            let mut decoded = BTreeMap::new();
            if let Some(inputs) = inputs {
                if inputs.is_empty() {
                    return Err(refused(
                        context,
                        &entity,
                        ErrorKind::Control("mux needs at least one sourced input".to_owned()),
                    ));
                }
                let limit = 1u64.checked_shl(bits(field.width)).ok_or_else(|| {
                    refused(
                        context,
                        &entity,
                        ErrorKind::Control("mux field width exceeds the encoding space".to_owned()),
                    )
                })?;
                for (encoding, clock) in inputs {
                    let number = encoding.parse::<u32>().ok().filter(|number| {
                        number.to_string() == *encoding && u64::from(*number) < limit
                    });
                    let number = number.ok_or_else(|| {
                        refused(
                context,
                            &entity,
                            ErrorKind::Control(format!(
                                "mux input {encoding:?} is not a canonical decimal encoding within the field"
                            )),
                        )
                    })?;
                    if !clocks.contains_key(clock.as_str()) {
                        return Err(refused(
                            context,
                            &entity,
                            ErrorKind::ClockSource(format!("unknown mux input {clock}")),
                        ));
                    }
                    decoded.insert(number, clock.clone());
                }
                if let Some(previous) = mux_inputs.insert(identity, inputs)
                    && previous != inputs
                {
                    return Err(refused(
                        context,
                        &entity,
                        ErrorKind::Control(
                            "users of one mux must state the same input map".to_owned(),
                        ),
                    ));
                }
            }
            users.entry(identity).or_default().insert(&instance.name);
            links.push(ExpandedControl {
                instance: instance.name.clone(),
                role: role.clone(),
                kind,
                field,
                inputs: decoded,
                sources: sources.clone(),
            });
        }
    }
    check_shared(context, root, &users)?;
    let mut names = BTreeSet::new();
    let mut groups = Vec::new();
    groups
        .try_reserve_exact(root.gate_groups.len())
        .map_err(|error| refused(context, &root.chip, mmio::ErrorKind::Allocation(error)))?;
    for group in &root.gate_groups {
        check_name(&group.name, false).map_err(|kind| refused(context, &group.name, kind))?;
        if !names.insert(&group.name) {
            return Err(refused(
                context,
                &group.name,
                mmio::ErrorKind::Duplicate(format!("gate group {}", group.name)),
            ));
        }
        context.sources(&group.name, &group.sources)?;
        let distinct = group.fields.iter().collect::<BTreeSet<_>>();
        if group.fields.is_empty() || distinct.len() != group.fields.len() {
            return Err(refused(
                context,
                &group.name,
                ErrorKind::GateGroup("needs nonempty, distinct gate fields".to_owned()),
            ));
        }
        let mut resolved = Vec::new();
        resolved
            .try_reserve_exact(group.fields.len())
            .map_err(|error| refused(context, &group.name, mmio::ErrorKind::Allocation(error)))?;
        for identity in &group.fields {
            let field = resolve(&group.name, identity, ControlKind::Clock)?;
            if let Some(previous) = field_kinds.insert(identity, ControlKind::Clock)
                && previous != ControlKind::Clock
            {
                return Err(refused(
                    context,
                    &group.name,
                    ErrorKind::GateGroup(format!(
                        "{identity} is used as both {} and {}",
                        previous.label(),
                        ControlKind::Clock.label()
                    )),
                ));
            }
            resolved.push(field);
        }
        groups.push(ExpandedGateGroup {
            name: group.name.clone(),
            fields: resolved,
            sources: group.sources.clone(),
        });
    }
    for clock in &root.clock_sources {
        let Some(gate) = &clock.gate else { continue };
        resolve(&clock.name, gate, ControlKind::Clock)?;
        if field_kinds.insert(gate, ControlKind::Clock).is_some() {
            return Err(refused(
                context,
                &clock.name,
                ErrorKind::ClockSource(format!(
                    "{gate} is linked already: a gate is an instance's, a group's or a source's, one alone"
                )),
            ));
        }
    }
    check_dividers(context, root, registers, &clocks, &field_kinds)?;
    let linked = field_kinds.keys().copied().collect::<BTreeSet<_>>();
    check_unbound(context, root, &fields, &linked)?;
    Ok(Controls { links, groups })
}

/// The divider of a source is a plain field that nothing else is said to be, and it divides the
/// source's parent by its code and one. Where the two rates and the field's value behind a reset are
/// known, they agree: a wrong parent, rate or field is seen.
fn check_dividers(
    context: Context<'_>,
    root: &RootFile,
    registers: &[ExpandedRegister],
    clocks: &BTreeMap<&str, &super::ClockSource>,
    kinds: &BTreeMap<&str, ControlKind>,
) -> Result<(), Error> {
    let mut dividers = BTreeSet::new();
    for clock in &root.clock_sources {
        let Some(divider) = clock.divider.as_deref() else {
            continue;
        };
        let fail = |reason: String| refused(context, &clock.name, ErrorKind::ClockSource(reason));
        let Some((register, field)) = registers.iter().find_map(|register| {
            let field = register
                .fields
                .iter()
                .find(|field| field.identity == divider)?;
            matches!(register.location, Location::Mmio { .. }).then_some((register, field))
        }) else {
            return Err(refused(
                context,
                &clock.name,
                ErrorKind::UnknownField(divider.to_owned()),
            ));
        };
        if field.class != FieldClass::Plain {
            return Err(fail(format!(
                "{divider} is a {} field, and a divider is a plain one",
                field.class.label()
            )));
        }
        if let Some(kind) = kinds.get(divider) {
            return Err(fail(format!("{divider} is linked as a {}", kind.label())));
        }
        if !dividers.insert(divider) {
            return Err(fail(format!("{divider} divides another source")));
        }
        let Some(parent) = clock.parent.as_deref().and_then(|name| clocks.get(name)) else {
            return Err(fail(
                "a divider needs the parent that it divides".to_owned(),
            ));
        };
        let mask = 1u64
            .checked_shl(bits(field.width))
            .map_or(u64::MAX, |end| end.saturating_sub(1));
        let place = |word: u32| u64::from(word) >> field.low.get() & mask;
        let code = register
            .reset
            .filter(|reset| reset.mask.is_none_or(|known| place(known) == mask))
            .map(|reset| place(reset.value));
        if let (Some(parent_hz), Some(hz), Some(code)) =
            (parent.frequency_hz, clock.frequency_hz, code)
        {
            let divisor = code.saturating_add(1);
            if hz.checked_mul(divisor) != Some(parent_hz) {
                return Err(fail(format!(
                    "{} at {parent_hz} Hz divided by {divisor}, the divider behind a reset, is not {hz} Hz",
                    parent.name
                )));
            }
        }
    }
    Ok(())
}

/// Every field whose type says that it is a gate or a reset is linked, or grouped, or
/// named as unbound with a reason, once: a row that is missing is seen.
fn check_unbound(
    context: Context<'_>,
    root: &RootFile,
    fields: &BTreeMap<&str, (&ExpandedField, u64)>,
    linked: &BTreeSet<&str>,
) -> Result<(), Error> {
    let marked = |field: &ExpandedField| {
        matches!(field.dictionary.as_deref(), Some(GATE | RESET)) && field.width == ONE_BIT
    };
    let mut unbound = BTreeSet::new();
    for control in &root.unbound_controls {
        let fail = |reason: &str| {
            refused(
                context,
                &control.field,
                ErrorKind::Control(format!("unbound control: {reason}")),
            )
        };
        context.sources(&control.field, &control.sources)?;
        if control.reason.trim().is_empty() {
            return Err(fail("needs a nonblank reason"));
        }
        if !fields
            .get(control.field.as_str())
            .is_some_and(|(field, _)| marked(field))
        {
            return Err(fail("its type does not say that it is a gate or a reset"));
        }
        if linked.contains(control.field.as_str()) {
            return Err(fail("an instance, a group or a clock source has it"));
        }
        if !unbound.insert(control.field.as_str()) {
            return Err(fail("it is listed twice"));
        }
    }
    for (&identity, (field, _)) in fields {
        if marked(field) && !linked.contains(identity) && !unbound.contains(identity) {
            return Err(refused(
                context,
                identity,
                ErrorKind::Control(
                    "is a gate or a reset that no instance, no group and no clock source binds; bind it, or name it in [[unbound-controls]]"
                        .to_owned(),
                ),
            ));
        }
    }
    Ok(())
}

/// Charge copied text and relation records before building any lookup or output.
/// Saturation is deliberate: an overflow must exceed the existing chip budget.
fn preflight(
    context: Context<'_>,
    root: &RootFile,
    budget: &mut ExpansionBudget,
) -> Result<usize, Error> {
    let strings = |values: &[String]| {
        values.iter().fold(0u64, |sum, value| {
            sum.saturating_add(value.len() as u64)
                .saturating_add(std::mem::size_of::<String>() as u64)
        })
    };
    let mut count = 0usize;
    for instance in &root.instances {
        for clock in &instance.ungated {
            let text = (instance.name.len() as u64)
                .saturating_add(clock.role.len() as u64)
                .saturating_add(strings(&clock.sources));
            let records = 1u64.saturating_add(clock.sources.len() as u64);
            budget.include(context, &instance.name, 1, records, text)?;
        }
        for condition in &instance.conditions {
            let text = (instance.name.len() as u64)
                .saturating_add(condition.role.len() as u64)
                .saturating_add(strings(&condition.sources));
            let records = 1u64.saturating_add(condition.sources.len() as u64);
            budget.include(context, &instance.name, 1, records, text)?;
        }
        let mut link = |role: &str,
                        field: &str,
                        sources: &[String],
                        inputs: u64,
                        text: u64|
         -> Result<(), Error> {
            let text = (instance.name.len() as u64)
                .saturating_add(role.len() as u64)
                .saturating_add(field.len() as u64)
                .saturating_add(strings(sources))
                .saturating_add(text);
            let records = 1u64
                .saturating_add(sources.len() as u64)
                .saturating_add(inputs);
            budget.include(context, &instance.name, 1, records, text)?;
            // Each link was charged above; the record limit fits host usize.
            count = count.saturating_add(1);
            Ok(())
        };
        for control in instance
            .clocks
            .iter()
            .chain(&instance.resets)
            .chain(&instance.powers)
        {
            link(&control.role, &control.field, &control.sources, 0, 0)?;
        }
        for mux in &instance.muxes {
            let text = mux.inputs.values().fold(0u64, |sum, clock| {
                sum.saturating_add(clock.len() as u64)
                    .saturating_add(std::mem::size_of::<String>() as u64)
            });
            link(
                &mux.role,
                &mux.field,
                &mux.sources,
                mux.inputs.len() as u64,
                text,
            )?;
        }
    }
    for group in &root.gate_groups {
        budget.include(
            context,
            &group.name,
            1,
            1u64.saturating_add(group.fields.len() as u64)
                .saturating_add(group.sources.len() as u64),
            (group.name.len() as u64)
                .saturating_add(strings(&group.fields))
                .saturating_add(strings(&group.sources)),
        )?;
    }
    for control in &root.unbound_controls {
        budget.include(
            context,
            &control.field,
            1,
            1u64.saturating_add(control.sources.len() as u64),
            (control.field.len() as u64)
                .saturating_add(control.reason.len() as u64)
                .saturating_add(strings(&control.sources)),
        )?;
    }
    for shared in &root.shared_controls {
        budget.include(
            context,
            &shared.name,
            1,
            1u64.saturating_add(shared.instances.len() as u64),
            0,
        )?;
    }
    for clock in &root.clock_sources {
        let text = [&clock.gate, &clock.divider]
            .into_iter()
            .flatten()
            .fold(0u64, |sum, field| sum.saturating_add(field.len() as u64));
        budget.include(context, &clock.name, 1, 1, text)?;
    }
    Ok(count)
}

fn check_shared(
    context: Context<'_>,
    root: &RootFile,
    users: &BTreeMap<&str, BTreeSet<&str>>,
) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    let mut fields = BTreeSet::new();
    for shared in &root.shared_controls {
        let fail =
            |reason: String| refused(context, &shared.name, ErrorKind::SharedControl(reason));
        check_name(&shared.name, false).map_err(|kind| refused(context, &shared.name, kind))?;
        context.sources(&shared.name, &shared.sources)?;
        if !names.insert(&shared.name) || !fields.insert(shared.field.as_str()) {
            return Err(fail("name and field must be unique".to_owned()));
        }
        let listed = shared
            .instances
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        if listed.len() < 2 || listed.len() != shared.instances.len() {
            return Err(fail(
                "needs at least two distinct instance users".to_owned(),
            ));
        }
        for instance in &listed {
            if !root.instances.iter().any(|known| known.name == *instance) {
                return Err(refused(
                    context,
                    &shared.name,
                    ErrorKind::UnknownInstance((*instance).to_owned()),
                ));
            }
        }
        if users.get(shared.field.as_str()) != Some(&listed) {
            return Err(fail(format!(
                "{} must list exactly the instances that reference the field",
                shared.field
            )));
        }
    }
    for (field, instances) in users {
        if instances.len() >= 2 && !fields.contains(field) {
            return Err(refused(
                context,
                *field,
                ErrorKind::SharedControl(
                    "field has multiple instance users but no shared-controls entry".to_owned(),
                ),
            ));
        }
    }
    Ok(())
}

/// One clock at most of `instance` keeps its registers, and one power at most, each from a word inside its window on; a
/// reset line has them whole.
fn check_registers_behind(context: Context<'_>, instance: &super::Instance) -> Result<(), Error> {
    let fail = |role: &str, reason: &str| {
        refused(
            context,
            format!("{}.{role}", instance.name),
            ErrorKind::Control(reason.to_owned()),
        )
    };
    let mut keepers = BTreeSet::new();
    let clocks = instance.clocks.iter().map(|row| (row, ControlKind::Clock));
    let resets = instance.resets.iter().map(|row| (row, ControlKind::Reset));
    let powers = instance.powers.iter().map(|row| (row, ControlKind::Power));
    for (control, kind) in clocks.chain(resets).chain(powers) {
        let Some(behind) = &control.registers else {
            continue;
        };
        if kind != ControlKind::Reset && !keepers.insert(kind) {
            return Err(fail(
                &control.role,
                "one gate alone keeps the registers of an instance, and one power",
            ));
        }
        if kind == ControlKind::Reset && behind.from != 0 {
            return Err(fail(
                &control.role,
                "a reset line has the registers of an instance whole",
            ));
        }
        if !behind.from.is_multiple_of(4) || u64::from(behind.from) >= instance.extent.size {
            return Err(fail(
                &control.role,
                "`registers` begin at a word inside the instance",
            ));
        }
        context.sources(
            &format!("{}.{}.registers", instance.name, control.role),
            &behind.sources,
        )?;
    }
    Ok(())
}

/// Each clock of `instance` without a gate is a role of its own, cited, and no row of its clocks has a gate for it.
fn check_ungated(context: Context<'_>, instance: &super::Instance) -> Result<(), Error> {
    let mut roles: BTreeSet<&String> = instance.clocks.iter().map(|clock| &clock.role).collect();
    for clock in &instance.ungated {
        let entity = format!("{}.ungated.{}", instance.name, clock.role);
        let fail = |reason: &str| refused(context, &entity, ErrorKind::Control(reason.to_owned()));
        if !is_role(&clock.role) {
            return Err(fail("role must be lowercase-kebab"));
        }
        if !roles.insert(&clock.role) {
            return Err(fail("a clock has a gate or has none, and is said once"));
        }
        context.sources(&entity, &clock.sources)?;
    }
    Ok(())
}

/// Each condition of `instance` is a role of its own, cited, and has registers up to a word inside the window.
fn check_conditions(context: Context<'_>, instance: &super::Instance) -> Result<(), Error> {
    let mut roles = BTreeSet::new();
    for condition in &instance.conditions {
        let entity = format!("{}.condition.{}", instance.name, condition.role);
        let fail = |reason: &str| refused(context, &entity, ErrorKind::Control(reason.to_owned()));
        if !is_role(&condition.role) {
            return Err(fail("role must be lowercase-kebab"));
        }
        if !roles.insert(&condition.role) {
            return Err(fail("each condition occurs once per instance"));
        }
        if condition.before.is_some_and(|before| {
            before == 0 || !before.is_multiple_of(4) || u64::from(before) >= instance.extent.size
        }) {
            return Err(fail("`before` is a word inside the instance"));
        }
        context.sources(&entity, &condition.sources)?;
    }
    Ok(())
}

/// Whether `role` is segments of lowercase letters and digits, a hyphen between two.
fn is_role(role: &str) -> bool {
    role.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

fn check_clock_sources<'a>(
    context: Context<'_>,
    root: &'a RootFile,
) -> Result<BTreeMap<&'a str, &'a super::ClockSource>, Error> {
    let mut clocks = BTreeMap::new();
    for clock in &root.clock_sources {
        check_name(&clock.name, false).map_err(|kind| refused(context, &clock.name, kind))?;
        context.sources(&clock.name, &clock.sources)?;
        if clocks.insert(clock.name.as_str(), clock).is_some() {
            return Err(refused(
                context,
                &clock.name,
                mmio::ErrorKind::Duplicate(format!("clock source {}", clock.name)),
            ));
        }
        if clock
            .frequency_hz
            .is_some_and(|hz| hz == 0 || u32::try_from(hz).is_err())
        {
            return Err(refused(
                context,
                &clock.name,
                ErrorKind::ClockSource(
                    "a known frequency is positive and fits thirty-two bits of hertz".to_owned(),
                ),
            ));
        }
    }
    let mut checked = BTreeSet::new();
    for clock in &root.clock_sources {
        let mut seen = BTreeSet::new();
        let mut parent = Some(clock.name.as_str());
        while let Some(name) = parent {
            if checked.contains(name) {
                break;
            }
            let ancestor = clocks.get(name).ok_or_else(|| {
                refused(
                    context,
                    &clock.name,
                    ErrorKind::ClockSource(format!("unknown parent {name}")),
                )
            })?;
            if !seen.insert(name) {
                return Err(refused(
                    context,
                    &clock.name,
                    ErrorKind::ClockSource("parent cycle".to_owned()),
                ));
            }
            parent = ancestor.parent.as_deref();
        }
        checked.extend(seen);
    }
    Ok(clocks)
}
