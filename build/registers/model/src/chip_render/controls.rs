//! The generated controls of the root's links: a setter for each clock gate
//! and reset the root links to an instance, on the part that holds the
//! field's word.
//!
//! A link is a fact (which field gates or resets which instance), so its
//! setter is generated beside the field accessors; when and in which order
//! a gate opens or a reset is asserted is the block's logic. A control field
//! several instances share (`[[shared-controls]]`) gets one setter named
//! after the shared control, never one per user, so no user's name hides
//! that the bit is also another's. Mux links get none.
//!
//! A `lent` part gives them to no one but the instances: a view for each,
//! with its links' setters through `&self`, all of them made at once from
//! the part's one borrow (`lend`). The view of a unit's instance is the line of
//! that instance's reset, and of no other's
//! (`oer_portable_machine_mmio::Resets`).

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use oer_build_registers_shape::{
    Error,
    mmio::{
        FieldClass, ONE_BIT,
        render::{Mode, Setter, TypePlan},
    },
    names,
};

use super::owners::Owner;
use crate::chip_model::{ChipModel, ControlKind, ExpandedControl};

/// One generated control: its method, the field it sets and its sources.
struct Control<'m> {
    method: String,
    /// The instance the link is of and the setter's name without it; none
    /// for a control several instances share.
    of: Option<(&'m str, String)>,
    /// The link's role; that of a control several instances share is no one's.
    role: &'m str,
    what: String,
    kind: ControlKind,
    field: &'m str,
    address: u64,
    low: Index<32>,
    sources: Vec<&'m str>,
}

/// The controls of the links whose field lies in a word `owner` holds, in
/// `body`: `set_<instance>_<role>_clock(gate)` and
/// `set_<instance>_<role>_reset(reset)`, or
/// `set_<shared control>_clock`/`_reset` for a shared field.
///
/// A control is generated for a one-bit `plain` field of a word the owner
/// holds with a read-modify-write accessor (`modify_<register>`) that sets
/// the field through its one-bit dictionary and needs no index; any other
/// link (a mux, a write-only or write-trigger reset, a field in an indexed
/// array, an observed or unclaimed word) has none. A linked one-bit
/// `plain` field without named values is refused.
pub(super) fn render(
    body: &mut String,
    output: &mut String,
    plan: &TypePlan<'_>,
    owner: &Owner<'_>,
    mode: Mode,
    model: &ChipModel,
    acknowledged: &BTreeSet<Offset>,
) -> Result<(), Error> {
    if mode != Mode::Owned {
        return Ok(());
    }
    // The views of a lent part, by instance.
    let mut views: BTreeMap<&str, String> = BTreeMap::new();
    let mut lines = Vec::new();
    for control in controls(model) {
        // A control outside the owner's instance is another owner's.
        let Some(offset) = control
            .address
            .checked_sub(owner.base)
            .and_then(|offset| u32::try_from(offset).ok())
            .map(Offset::new)
        else {
            continue;
        };
        if !owner.words.owned.contains(&offset) || acknowledged.contains(&offset) {
            continue;
        }
        let Some((template, element)) = plan.element(offset) else {
            continue;
        };
        let held = template
            .elements
            .iter()
            .filter(|element| owner.words.owned.contains(&element.offset))
            .count();
        let whole = held == template.elements.len();
        let stem = match (template.array, whole, template.templated()) {
            // An indexed accessor: the control would need an index.
            (Some(_), true, _) => continue,
            (_, true, false) => &template.stem,
            _ => &element.stem,
        };
        let Some(field) = template
            .fields
            .iter()
            .find(|field| field.low == control.low && field.width == ONE_BIT)
        else {
            continue;
        };
        if !template.modified() || !field.setter() {
            continue;
        }
        // The link's field carries its named values (its own or a
        // dictionary's): its meaning and its polarity are those values'
        // numbers, each sourced.
        if field.setter != Setter::Enum {
            return Err(Error::new(
                control.field,
                "a clock or reset link's one-bit field carries named values",
            ));
        }
        let (parameter, verb) = match control.kind {
            ControlKind::Clock => ("gate", "Gate"),
            ControlKind::Reset => ("reset", "Assert or release"),
            ControlKind::Mux | ControlKind::Power => continue,
        };
        if owner.part.lent {
            // A field of several instances is no role's: the owner writes it.
            if let Some((instance, method)) = control.of {
                let _ = writeln!(
                    views.entry(instance).or_default(),
                    "/// {verb} the {} (`{}`): one read-modify-write; every other bit keeps\n\
                     /// the value read.\n///\n/// SOURCE: {}.\n\
                     #[inline]\npub fn {method}(&self, {parameter}: {}) {{\n\
                     self.0.change_lent::<0x{offset:x}, 0x{:08x}>({});\n}}\n",
                    control.what,
                    control.field,
                    control.sources.join(", "),
                    field.write_type(Some(&template.module())),
                    field.mask(),
                    field.positioned_of(parameter),
                );
                if let (ControlKind::Reset, Some(placed)) = (control.kind, model.unit_of(instance))
                {
                    let value = field.write_type(Some(&template.module()));
                    let named = |name: &str| {
                        field.values.as_ref().is_some_and(|values| {
                            values.variants.iter().any(|(variant, ..)| variant == name)
                        })
                    };
                    if !(named("Asserted") && named("Released")) {
                        return Err(Error::new(
                            control.field,
                            "the reset of a unit's instance names its values ASSERTED and RELEASED",
                        ));
                    }
                    lines.push(ResetLine {
                        instance,
                        role: format!(
                            "{}::resets::{}",
                            placed.module(),
                            names::camel(control.role)
                        ),
                        method,
                        value,
                        sources: control.sources.join(", "),
                    });
                }
            }
            continue;
        }
        let _ = writeln!(
            body,
            "/// {verb} the {} (`{}`); every other bit keeps the value read.\n\
             ///\n/// SOURCE: {}.\n\
             #[inline]\npub fn {}(&mut self, {parameter}: {}) {{\n\
             self.modify_{stem}(|w| {{\nw.set_{}({parameter});\n}});\n}}\n",
            control.what,
            control.field,
            control.sources.join(", "),
            control.method,
            field.write_type(Some(&template.module())),
            field.method(),
        );
    }
    if owner.part.lent {
        render_views(body, output, owner, &views)?;
        for line in &lines {
            render_reset_line(output, owner, line);
        }
    }
    Ok(())
}

/// The reset of a unit's instance in a lent word.
struct ResetLine<'m> {
    instance: &'m str,
    /// The role's type in the unit.
    role: String,
    /// The view's setter, and the type of its value.
    method: String,
    value: String,
    sources: String,
}

/// The instance's view as the line that holds it in the reset of a role of its unit, and
/// that line as the instance's one.
fn render_reset_line(output: &mut String, owner: &Owner<'_>, line: &ResetLine<'_>) {
    let view = format!("{}{}", owner.name(), names::camel(line.instance));
    let ResetLine {
        instance,
        role,
        method,
        value,
        sources,
    } = line;
    let _ = writeln!(
        output,
        "impl<P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::ResetLine<{role}> for {view}<'_, P> {{\n\
         #[inline]\nfn assert(&self) {{\nself.{method}({value}::Asserted);\n}}\n\
         #[inline]\nfn release(&self) {{\nself.{method}({value}::Released);\n}}\n}}\n\n\
         /// The reset of `{instance}`.\n///\n/// SOURCE: {sources}.\n\
         impl oer_portable_machine_mmio::Resets<{role}> for super::instances::{} {{\n\
         type Line<'a> = {view}<'a, oer_portable_machine_mmio::At<super::instances::{}>>;\n}}\n",
        names::camel(instance),
        names::camel(&owner.part.instance),
    );
}

/// The views of a lent part: a type for each instance with its setters, the
/// set of them, and the borrow that makes it.
fn render_views(
    body: &mut String,
    output: &mut String,
    owner: &Owner<'_>,
    views: &BTreeMap<&str, String>,
) -> Result<(), Error> {
    let name = owner.name();
    if views.len() < 2 {
        return Err(Error::new(
            &format!("{}.{name}", owner.partition),
            format!(
                "a lent part has the clock or reset links of several instances in its words, not of {}",
                views.len()
            ),
        ));
    }
    let (mut fields, mut made) = (String::new(), String::new());
    for (instance, setters) in views {
        let (view, member) = (
            format!("{name}{}", names::camel(instance)),
            names::snake(instance),
        );
        let _ = writeln!(
            output,
            "/// `{instance}`'s operations on the words [`{name}`] lends, and no other's.\n\
             /// It stays in the context of the part's owner: it is neither `Send` nor\n\
             /// `Sync`.\n\
             pub struct {view}<'a, P: oer_portable_machine_mmio::Placement>(&'a oer_portable_machine_mmio::Block<P, {name}Words>);\n\n\
             impl<P: oer_portable_machine_mmio::Placement> {view}<'_, P> {{\n{setters}}}\n"
        );
        let _ = writeln!(fields, "pub {member}: {view}<'a, P>,");
        let _ = writeln!(made, "{member}: {view}(block),");
    }
    let _ = writeln!(
        output,
        "/// The views of [`{name}`], one an instance.\n\
         pub struct {name}Views<'a, P: oer_portable_machine_mmio::Placement> {{\n{fields}}}\n"
    );
    let _ = writeln!(
        body,
        "/// Lend the words to the instances they gate and reset. While a view lives,\n\
         /// the owner writes none of them.\n\
         #[inline]\npub fn lend(&mut self) -> {name}Views<'_, P> {{\nlet block = &self.0;\n\
         {name}Views {{\n{made}}}\n}}\n"
    );
    Ok(())
}

/// Every gate and reset control of the root: one per unshared link of a
/// `plain` one-bit field, one per shared control.
fn controls(model: &ChipModel) -> Vec<Control<'_>> {
    let shared = model
        .shared_controls()
        .iter()
        .map(|control| control.field.as_str())
        .collect::<BTreeSet<_>>();
    let gate = |link: &ExpandedControl| {
        matches!(link.kind, ControlKind::Clock | ControlKind::Reset)
            && link.field.class == FieldClass::Plain
            && link.field.width == ONE_BIT
    };
    let suffix = |kind: ControlKind| match kind {
        ControlKind::Clock => "clock",
        ControlKind::Reset => "reset",
        ControlKind::Mux => "mux",
        ControlKind::Power => "power",
    };
    let mut controls = model
        .controls()
        .iter()
        .filter(|link| gate(link) && !shared.contains(link.field.identity.as_str()))
        .map(|link| Control {
            of: Some((
                link.instance.as_str(),
                format!("set_{}_{}", names::snake(&link.role), suffix(link.kind)),
            )),
            role: &link.role,
            method: format!(
                "set_{}_{}_{}",
                names::snake(&link.instance),
                names::snake(&link.role),
                suffix(link.kind)
            ),
            what: format!(
                "`{}` {} of `{}`",
                link.role,
                match link.kind {
                    ControlKind::Clock => "clock",
                    _ => "reset",
                },
                link.instance
            ),
            kind: link.kind,
            field: &link.field.identity,
            address: link.field.address,
            low: link.field.low,
            sources: link.sources.iter().map(String::as_str).collect(),
        })
        .collect::<Vec<_>>();
    for shared in model.shared_controls() {
        let Some(link) = model
            .controls()
            .iter()
            .find(|link| link.field.identity == shared.field && gate(link))
        else {
            continue;
        };
        controls.push(Control {
            of: None,
            role: "",
            method: format!("set_{}_{}", names::snake(&shared.name), suffix(link.kind)),
            what: format!(
                "shared {} `{}` of {}",
                suffix(link.kind),
                shared.name,
                shared
                    .instances
                    .iter()
                    .map(|instance| format!("`{instance}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            kind: link.kind,
            field: &link.field.identity,
            address: link.field.address,
            low: link.field.low,
            sources: shared.sources.iter().map(String::as_str).collect(),
        });
    }
    controls
}
