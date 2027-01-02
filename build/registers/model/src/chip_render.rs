//! The thin PAC renderer over a chip root and its ownership policy.
//!
//! [`render`] turns a loaded [`ChipModel`] and [`ChipPolicy`] into the Rust
//! of the exact hardware model, over `oer-portable-machine-mmio` and without `unsafe`:
//!
//! - one module per MMIO block type, by the shape's render
//!   (`oer_build_registers_shape::mmio`): a register module per template with
//!   its masks, offsets, value types and `R`/`W`/`Snapshot` images, and
//!   the owner of every part the policy places on an instance of the type;
//! - field accessors by class, in the one naming convention of the crate
//!   README ("Field accessors"); names lose the type's vendor prefix (the
//!   longest run of whole segments every named register and group of the
//!   type starts with);
//! - one owner type per part: a part alone on its block, or a member of
//!   the one division of an instance whose parts observe or split each
//!   other's words; the partitions, the one claim of the PAC root and the
//!   compile-time check that no two claimed blocks list one word;
//! - the interrupt sources of the root (`Interrupt`), each MMIO instance's
//!   base and bound sources (`instances`), and `InterruptSource` on an
//!   interrupt handler's part whose instance has exactly one bound source;
//! - the generated controls of the root's links ([`controls`]): a setter
//!   per clock gate or reset link on the part holding the field's word;
//! - the irreducible policy items ([`irreducible`]): whole-word images,
//!   proven write-one-to-clear acknowledgements, interrupt snapshots and
//!   writes with sourced whole-word bits; every other transaction is a block's
//!   code over the accessors;
//! - the analog-I2C dictionary ([`analog`]): block codes, routes, byte
//!   addresses, fields and register facts;
//! - the memory layouts of the root, by the layouts renderer.
//!
//! A field the policy reads as an address has no setter until the type
//! states its pointer facts. A byte register (8 bits) is reached by its
//! own byte accesses; a 16-bit register has its register module but no
//! owner accessor: a part that reaches one is refused. Analog-I2C types
//! have no owners: their bytes are reached through
//! the analog bus's host.

use std::{collections::BTreeMap, fmt::Write as _};

use oer_build_registers_shape::{
    Error,
    layouts::{self, Reach},
    mmio::{
        DMA_REGION, Space, VendorNarrowing,
        render::{Addressed, Region, TypePlan, clean, render_chip_definitions, render_type},
    },
    names::{self, push_doc},
};

use crate::{chip_model::ChipModel, chip_policy::ChipPolicy};

mod analog;
mod byte_registers;
mod controls;
mod irreducible;
mod owners;
#[cfg(test)]
mod tests;
mod unique;

/// Top-level module names the renderer itself uses.
const RESERVED_MODULES: &[&str] = &[
    "instances",
    "ownership",
    "layouts",
    "analog_i2c",
    "clock_sources",
];

/// Render the PAC of `model` under `policy`. The output is deterministic:
/// it follows the root's, the types' and the policy's order.
pub fn render(model: &ChipModel, policy: &ChipPolicy) -> Result<String, Error> {
    let (mut output, layouts) = render_parts(model, policy)?;
    output.push('\n');
    output.push_str(&layouts);
    Ok(output)
}

/// The register blocks and ownership, and the `layouts` module apart.
/// The policy's vendor narrowings of fields of the type `type_name`, each
/// as its template key, its field and its entry. An entry names its field
/// as `INSTANCE.TEMPLATE.FIELD`.
fn narrowings_of<'m>(
    model: &ChipModel,
    policy: &'m ChipPolicy,
    type_name: &str,
) -> Result<Vec<(&'m str, &'m str, &'m VendorNarrowing)>, Error> {
    let mut found = Vec::new();
    for narrowing in &policy.file().vendor_narrowings {
        let entity = narrowing.name.as_str();
        let parts = narrowing
            .field
            .split_once('.')
            .and_then(|(instance, rest)| {
                rest.rsplit_once('.')
                    .map(|(key, field)| (instance, key, field))
            });
        let Some((instance, key, field)) = parts else {
            return Err(Error::new(entity, "it names no INSTANCE.TEMPLATE.FIELD"));
        };
        let Some(of) = model.instances().iter().find(|of| of.name == instance) else {
            return Err(Error::new(entity, "it names no instance"));
        };
        if of.block.type_name() != Some(type_name) {
            continue;
        }
        let known = model
            .types()
            .get(type_name)
            .is_some_and(|block| block.templates.contains_key(key));
        if !known {
            return Err(Error::new(entity, "it names no template key of its type"));
        }
        found.push((key, field, narrowing));
    }
    Ok(found)
}

fn render_parts(model: &ChipModel, policy: &ChipPolicy) -> Result<(String, String), Error> {
    let regions = model
        .ram_regions()
        .iter()
        .map(|region| Region {
            name: &region.name,
            base: region.base,
        })
        .collect::<Vec<_>>();
    let ranges = layouts::carried(model.layouts(), "super::super::layouts");
    let mut plans = BTreeMap::new();
    for (name, block) in model.types() {
        // A unit's type is its own crate's.
        if block.space() != Space::Mmio || model.units().contains_key(name) {
            continue;
        }
        let plan = TypePlan::new(
            block,
            Addressed::Chip(&regions),
            &ranges,
            &narrowings_of(model, policy, name)?,
        )?;
        if RESERVED_MODULES.contains(&plan.module.as_str()) {
            return Err(Error::new(name, "its module name is one the renderer uses"));
        }
        if let Some(other) = plans
            .values()
            .find(|other: &&TypePlan<'_>| other.module == plan.module)
        {
            return Err(Error::new(
                name,
                format!("its module `{}` is also type {}'s", plan.module, other.name),
            ));
        }
        plans.insert(name.as_str(), plan);
    }
    for record in &policy.file().record_words {
        let entity = record.register.as_str();
        // An element names its template: every element shares the read value.
        let (instance, key) = match model.register(entity) {
            Some(element) => (element.instance.as_str(), element.key.as_str()),
            None => entity
                .split_once('.')
                .ok_or_else(|| Error::new(entity, "a record word is `INSTANCE.REGISTER`"))?,
        };
        let block = model
            .instances()
            .iter()
            .find(|candidate| candidate.name == instance)
            .and_then(|candidate| candidate.block.type_name())
            .ok_or_else(|| Error::new(entity, format!("{instance} is no instance")))?;
        let template = plans
            .get_mut(block)
            .and_then(|plan| {
                plan.templates
                    .iter_mut()
                    .find(|template| template.key == key)
            })
            .ok_or_else(|| Error::new(entity, format!("{key} is no register of {block}")))?;
        if !template.readable() {
            return Err(Error::new(
                entity,
                "a record word's register has a read value",
            ));
        }
        template.record = true;
    }
    let ownership = owners::plan(model, policy)?;
    let mut output = String::from(
        "// The thin PAC of the chip root and its ownership policy, rendered by\n\
         // `cargo registers` over `oer-portable-machine-mmio`; no `unsafe`, no raw write.\n\n",
    );
    if let Some(geometry) = model.hart_geometry {
        output.push_str(
            &oer_build_chip_render::hart_geometry(geometry.harts, geometry.boot_hart)
                .map_err(|e| Error::new("the chip's facts", e.to_string()))?,
        );
    }
    render_interrupts(&mut output, model);
    render_instances(&mut output, model, &plans);
    render_clock_sources(&mut output, model);
    render_chip_definitions(&mut output, model.definitions())?;
    for plan in plans.values() {
        let _ = writeln!(output, "/// The `{}` block type.", plan.name);
        output.push_str("///\n");
        push_doc(&mut output, &clean(&plan.block.file.header.description), "");
        let _ = writeln!(output, "pub mod {} {{", plan.module);
        render_type(&mut output, plan)?;
        owners::render_type_owners(&mut output, plan, &ownership, model, policy)?;
        output.push_str("}\n\n");
    }
    owners::render_root(&mut output, &ownership, model, policy, &plans)?;
    output.push_str(&analog::render(model)?);
    let regions = model
        .ram_regions()
        .iter()
        .map(|region| {
            (
                region.name.clone(),
                (region.base, region.base.saturating_add(region.size)),
            )
        })
        .collect();
    let mut layouts = layouts::render(model.layouts(), Reach::Chip(&regions))
        .map_err(|error| Error::new("layouts", error.to_string()))?;
    publish_units(&mut layouts, model)?;
    unique::check(&output)?;
    unique::check(&layouts)?;
    Ok((output, layouts))
}

/// The layouts of the chip's units among its own: a type that names its
/// instance's memory with this chip's DMA region, the others as they are.
fn publish_units(layouts: &mut String, model: &ChipModel) -> Result<(), Error> {
    for placed in model.units().values() {
        if placed.unit.addresses_memory()
            && !model
                .ram_regions()
                .iter()
                .any(|region| region.name == DMA_REGION)
        {
            return Err(Error::new(
                placed.unit.name(),
                format!("it holds addresses, and the chip has no region {DMA_REGION}"),
            ));
        }
        if placed.unit.layouts().is_empty() {
            continue;
        }
        let Some(open) = layouts.strip_suffix("}\n").map(str::len) else {
            return Err(Error::new(
                placed.unit.name(),
                "it has layouts, and the chip has no module of them",
            ));
        };
        layouts.truncate(open);
        let module = placed.module();
        // A name here goes before the same name of the glob.
        let _ = writeln!(
            layouts,
            "/// The layouts of `{}`.\npub use {module}::layouts::*;\n",
            placed.unit.name()
        );
        for ty in layouts::of_an_instance(placed.unit.layouts()) {
            let _ = writeln!(
                layouts,
                "/// [`{module}::layouts::{ty}`] in this chip's memory.\n\
                 pub type {ty} = {module}::layouts::{ty}<DmaWindow>;\n"
            );
        }
        layouts.push_str("}\n");
    }
    Ok(())
}

/// The 32-bit words that hold a bit per source of `count`.
fn source_words(count: u32) -> u32 {
    count.div_ceil(32)
}

fn render_interrupts(output: &mut String, model: &ChipModel) {
    let mut sources = model
        .interrupts()
        .iter()
        .map(|interrupt| {
            (
                interrupt.source,
                interrupt.name.as_str(),
                &interrupt.sources,
            )
        })
        .chain(model.unbound_interrupts().iter().map(|interrupt| {
            (
                interrupt.source,
                interrupt.name.as_str(),
                &interrupt.sources,
            )
        }))
        .collect::<Vec<_>>();
    sources.sort_by_key(|(source, ..)| *source);
    let count = model.interrupt_sources().count;
    if count > 0 {
        let _ = writeln!(
            output,
            "/// The 32-bit words that hold a bit per interrupt-matrix source, numbers\n\
             /// 0 to {} (`interrupt-sources`).\n\
             pub const INTERRUPT_SOURCE_WORDS: usize = {words};\n",
            count.saturating_sub(1),
            words = source_words(count),
        );
    }
    if sources.is_empty() {
        return;
    }
    output.push_str(
        "/// The chip's interrupt-matrix sources.\n\
         #[expect(non_camel_case_types, reason = \"the vendor's source names\")]\n\
         #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]\n\
         #[repr(u16)]\npub enum Interrupt {\n",
    );
    for (source, name, evidence) in &sources {
        let _ = writeln!(
            output,
            "/// SOURCE: {}.\n{name} = {source},",
            evidence.join(", ")
        );
    }
    output.push_str(
        "}\n\nimpl Interrupt {\n/// The source's number in the interrupt matrix.\n\
         #[inline]\npub const fn source(self) -> oer_portable_machine_mmio::SourceNumber {\noer_portable_machine_mmio::SourceNumber::new(self as u16)\n}\n\n\
         /// The source numbered `source`, if the chip has one.\n\
         pub const fn from_source(source: oer_portable_machine_mmio::SourceNumber) -> Option<Self> {\nmatch source.get() {\n",
    );
    for (source, name, _) in &sources {
        let _ = writeln!(output, "{source} => Some(Self::{name}),");
    }
    output.push_str("_ => None,\n}\n}\n}\n\n");
}

/// The rate of every clock source that the chip fixes, or nothing where it fixes none.
fn render_clock_sources(output: &mut String, model: &ChipModel) {
    let known = model
        .clock_sources()
        .iter()
        .filter_map(|clock| Some((clock, clock.frequency_hz?)))
        .collect::<Vec<_>>();
    if known.is_empty() {
        return;
    }
    output.push_str(
        "/// The clock sources whose rate the chip fixes. A source that a program sets up, a PLL of a\n\
         /// chosen rate, is not among them.\npub mod clock_sources {\n\
         use oer_portable_values_counter::Hertz;\n\n",
    );
    for (clock, hz) in known {
        let from = clock
            .parent
            .as_ref()
            .map(|parent| format!(", from `{parent}`"))
            .unwrap_or_default();
        let _ = writeln!(
            output,
            "/// `{0}`{from}.\n///\n/// SOURCE: {1}.\n\
             pub const {0}: Hertz = Hertz::constant::<{hz}>();\n",
            clock.name,
            clock.sources.join(", "),
        );
    }
    output.push_str("}\n\n");
}

fn render_instances(output: &mut String, model: &ChipModel, plans: &BTreeMap<&str, TypePlan<'_>>) {
    output.push_str("/// The MMIO instances of the root: their types, bases and interrupt sources.\npub mod instances {\n");
    for instance in model.instances() {
        let Some(type_name) = instance.block.type_name() else {
            continue;
        };
        let of = match (plans.get(type_name), model.units().get(type_name)) {
            (Some(plan), _) => format!("super::{}", plan.module),
            (None, Some(placed)) => placed.module(),
            (None, None) => continue,
        };
        let _ = writeln!(
            output,
            "/// The `{}` instance of [`{}`]({of}).\n///\n/// SOURCE: {}.\n\
             pub mod {} {{\n/// The instance's base address.\npub const BASE: usize = 0x{:x};\n\
             /// The bytes of the instance's window.\npub const SIZE: usize = 0x{:x};\n",
            instance.name,
            type_name,
            instance.sources.join(", "),
            names::ident(&names::snake(&instance.name)),
            instance.base,
            instance.extent.size,
        );
        for interrupt in model
            .interrupts()
            .iter()
            .filter(|interrupt| interrupt.instance == instance.name)
        {
            let _ = writeln!(
                output,
                "/// The interrupt source of {}.\n\
                 pub const {}: super::super::Interrupt = super::super::Interrupt::{};\n",
                interrupt.output.as_ref().map_or_else(
                    || "the instance".to_owned(),
                    |output| format!("the output `{output}`")
                ),
                interrupt.name,
                interrupt.name
            );
        }
        output.push_str("}\n\n");
        let _ = writeln!(
            output,
            "/// The `{0}` instance as a type: `oer_portable_machine_mmio::At<{1}>` is the\n\
             /// place of its device registers.\npub struct {1};\n\n\
             impl oer_portable_machine_mmio::Instance for {1} {{\n\
             const BASE: usize = {2}::BASE;\n    const BYTES: usize = {2}::SIZE;\n}}\n",
            instance.name,
            names::camel(&instance.name),
            names::ident(&names::snake(&instance.name)),
        );
        if model
            .units()
            .get(type_name)
            .is_some_and(|placed| placed.unit.addresses_memory())
        {
            let _ = writeln!(
                output,
                "impl oer_portable_machine_mmio::Addresses for {} {{\n\
                 type Memory = super::layouts::DmaWindow;\n}}\n",
                names::camel(&instance.name)
            );
        }
        if let Some(placed) = model.units().get(type_name)
            && !placed.unit.outputs().is_empty()
        {
            let _ = writeln!(
                output,
                "impl {}::Outputs for {} {{",
                placed.module(),
                names::camel(&instance.name)
            );
            for interrupt in model
                .interrupts()
                .iter()
                .filter(|interrupt| interrupt.instance == instance.name)
            {
                if let Some(bound) = &interrupt.output {
                    let _ = writeln!(
                        output,
                        "const {bound}: oer_portable_machine_mmio::SourceNumber = super::Interrupt::{}.source();",
                        interrupt.name
                    );
                }
            }
            output.push_str("}\n\n");
        }
    }
    output.push_str("}\n\n");
}
