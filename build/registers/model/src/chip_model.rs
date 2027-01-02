//! A chip as one root file and the block type files it includes.
//!
//! A block type is one hardware block without an address: its registers
//! have offsets from the block's base. The root places instances of the
//! types at absolute addresses and holds the chip's interrupt sources, its
//! analog-I2C space, the devices behind its command ports, its RAM regions
//! and the placement of memory layouts.
//! Loading checks every rule that needs no generator and expands every
//! instance into registers and fields with absolute addresses and
//! `INSTANCE.REGISTER.FIELD` identities. The format is specified in the
//! crate README ("Block types and the chip root").

use oer_portable_values_bounded::{Index, Length};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_host_os_files::FileSystem;

use oer_build_registers_shape::{
    mmio::{
        self, BlockType, Context, DMA_REGION, Definitions, ExpansionBudget, FieldClass, Register,
        Reset, Space, Value, check_dictionary, check_flags, check_name, parse_bits,
    },
    review::ReviewAnnotation,
    unit::Unit,
};

use crate::{RegisterEvidenceSet, analog::AnalogAddress};
use oer_build_registers_shape::layouts::{self, LayoutCarrier, MemoryLayout};

mod controls;
mod error;
mod facts;
mod joined;
mod source;
mod topology;
mod tree;
pub use topology::{Facts, FactsDevice, FactsMemory, Geometry};

pub use controls::{ControlKind, ExpandedControl, ExpandedGateGroup, ResolvedField};
use error::refused;
pub use error::{Error, ErrorKind};
pub use joined::{Absent, Block, Feed, Joined};
pub use source::{
    AddressRange, AddressView, AnalogInstance, AnalogSpace, Bus, ClockSource, CommandPortInstance,
    CommandPortSpace, Condition, Control, Direction, DmaRequest, Extent, GateGroup, Instance,
    InstanceFile, Interrupt, InterruptSources, LayoutPlacement, Membership, Mux, PowerDomain,
    RamRegion, RamRegionRow, RegionOrigin, RootFile, SharedControl, SleepGate, SleepMap,
    UnboundInterrupt,
};

/// Where an expanded register is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Location {
    /// A CPU address.
    Mmio { address: u64 },
    /// An analog-I2C byte: the block's code and the byte's index.
    AnalogI2c(AnalogAddress),
}

/// A memory controller's command port and the devices the facts attach to
/// it, each with its type read by the shape from its unit
/// (`ip/<vendor>/<unit>`).
#[derive(Clone, Debug)]
pub struct CommandPort {
    pub name: String,
    /// The MMIO instance whose user transactions reach the devices.
    pub port: String,
    /// The names of the types of the devices attached to it that have a
    /// unit, in the facts' order.
    pub device_types: Vec<String>,
    pub sources: Vec<String>,
}

/// One field of an expanded register.
#[derive(Clone, Debug)]
pub struct ExpandedField {
    /// `INSTANCE.REGISTER.FIELD`.
    pub identity: String,
    pub name: String,
    pub low: Index<32>,
    pub width: Length<32>,
    pub class: FieldClass,
    /// What every read of the field gives, where a record showed it.
    pub reads: Option<u32>,
    /// The field's named values, its dictionary's when it has one.
    pub values: Vec<Value>,
    /// The dictionary those values are, if they are one.
    pub dictionary: Option<String>,
    pub review: ReviewAnnotation,
}

/// One register element of one instance.
#[derive(Clone, Debug)]
pub struct ExpandedRegister {
    /// `INSTANCE.REGISTER`, `INSTANCE.GROUP<i>.REGISTER` or the `dim`
    /// element's name.
    pub identity: String,
    pub instance: String,
    /// The type's template key (`REGISTER`, `GROUP.REGISTER`).
    pub key: String,
    pub location: Location,
    pub width: Length<32>,
    pub reset: Option<Reset>,
    /// It stands through its block's reset, as a record showed.
    pub stands_through_reset: bool,
    /// Reserved bits, zero when none.
    pub reserved: u32,
    pub fields: Vec<ExpandedField>,
    pub review: ReviewAnnotation,
}

/// A unit the chip has instances of: a type that lies in its own directory
/// with its own facts, sources and block crate.
#[derive(Clone, Debug)]
pub struct PlacedUnit {
    /// Its directory below the checkout: `ip/<vendor>/<unit>`.
    pub directory: String,
    pub unit: Unit,
}

impl PlacedUnit {
    /// The path of the module its block crate renders its registers and
    /// divisions into.
    pub fn module(&self) -> String {
        format!(
            "oer_{}_block::registers",
            self.directory.replace(['/', '-'], "_")
        )
    }
}

/// A loaded, checked and expanded chip.
#[derive(Clone, Debug)]
pub struct ChipModel {
    path: PathBuf,
    root: RootFile,
    pub hart_geometry: Option<topology::Geometry>,
    ram_regions: Vec<RamRegion>,
    types: BTreeMap<String, BlockType>,
    units: BTreeMap<String, PlacedUnit>,
    definitions: Definitions,
    layouts: Vec<MemoryLayout>,
    registers: Vec<ExpandedRegister>,
    command_ports: Vec<CommandPort>,
    controls: Vec<ExpandedControl>,
    gate_groups: Vec<ExpandedGateGroup>,
    sources: BTreeSet<String>,
}

impl ChipModel {
    /// Load the root at `path` in `fs`, the types and layouts it includes
    /// (relative to its directory) and the units it names (relative to
    /// `checkout`), check every rule and expand every
    /// instance. Every `sources` entry must be an ID of `evidence` or of a
    /// unit the root names, a unit's one of its own; the
    /// symbols of the chip's facts and the places of its memory map a RAM
    /// region names resolve from `facts` (the default for a chip without
    /// facts).
    pub fn load(
        fs: &dyn FileSystem,
        checkout: &Path,
        path: &Path,
        evidence: &RegisterEvidenceSet,
        facts: &Facts,
    ) -> Result<Self, Error> {
        let text = crate::read_text(fs, path)
            .map_err(|error| Error::new(path, "", mmio::ErrorKind::Read(error)))?;
        let harts = facts.geometry;
        let resolved = topology::resolve(&text, harts, path)?;
        let mut root: RootFile = toml_edit::de::from_str(&resolved)
            .map_err(|error| Error::new(path, "", mmio::ErrorKind::Parse(error.to_string())))?;
        // A unit's directory and its facts refuse for themselves, before any source of the chip's.
        let nothing = BTreeSet::new();
        let unsourced = Context {
            path,
            evidence: &nothing,
        };
        let units = load_units(fs, unsourced, checkout, &root.units)?;
        let sources = sources(unsourced, evidence, &units)?;
        let context = Context {
            path,
            evidence: &sources,
        };
        let chip = root.chip.clone();
        if chip.is_empty()
            || !chip
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        {
            return Err(refused(
                context,
                &chip,
                mmio::ErrorKind::InvalidName(format!(
                    "chip {chip:?} is not lowercase alphanumeric"
                )),
            ));
        }
        let base = path.parent().unwrap_or(Path::new("."));

        load_instances(fs, context, base, harts, &mut root)?;
        let definitions = load_definitions(fs, context, base, root.definitions.as_deref())?;
        let mut types = load_types(fs, context, base, &root.types, harts, &definitions)?;
        for (name, placed) in &units {
            if types
                .insert(name.clone(), placed.unit.block().clone())
                .is_some()
            {
                return Err(refused(
                    context,
                    &placed.directory,
                    mmio::ErrorKind::Duplicate(format!("type {name}")),
                ));
            }
        }
        let mut layouts = load_layouts(fs, context, base, &root.layouts)?;
        let ram_regions = resolve_ram_regions(context, &root, facts)?;
        let regions = ram_regions
            .iter()
            .map(|region| {
                (
                    region.name.clone(),
                    (region.base, region.base.saturating_add(region.size)),
                )
            })
            .collect();
        let mut names = BTreeSet::new();
        check_instances(context, &root, &types, harts, &ram_regions, &mut names)?;
        check_interrupts(context, &root, &types)?;
        let count = harts.map_or(1, |geometry| geometry.harts);
        check_units(context, &root, &units, count)?;
        check_analog(context, &root, &types, &mut names)?;
        let command_ports = check_command_ports(context, &root, facts, &mut names)?;
        place_layouts(context, &root, &regions, &mut layouts)?;
        layouts::validate_layout_set(&layouts)
            .map_err(|error| refused(context, "", ErrorKind::Layouts(Box::new(error))))?;
        facts::check(context, &types, &units, &layouts, &ram_regions)?;
        let mut budget = ExpansionBudget::default();
        let registers = expand(context, &root, &types, &mut budget)?;
        let controls = controls::expand(context, &root, &registers, &mut budget)?;
        tree::check(context, &root, &registers)?;
        Ok(Self {
            path: path.to_owned(),
            root,
            hart_geometry: harts,
            ram_regions,
            types,
            units,
            definitions,
            layouts,
            registers,
            command_ports,
            controls: controls.links,
            gate_groups: controls.groups,
            sources,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The IDs the chip's root, types, layouts and policy may cite: those of its
    /// evidence and of every unit it names.
    pub const fn source_ids(&self) -> &BTreeSet<String> {
        &self.sources
    }

    pub fn chip(&self) -> &str {
        &self.root.chip
    }

    /// The types by name.
    pub fn types(&self) -> &BTreeMap<String, BlockType> {
        &self.types
    }

    /// The units by their types' names; each type is one of
    /// [`types`](Self::types) too.
    pub fn units(&self) -> &BTreeMap<String, PlacedUnit> {
        &self.units
    }

    /// The unit the instance `name` is one of, if its type lies in a unit.
    pub fn unit_of(&self, name: &str) -> Option<&PlacedUnit> {
        self.instances()
            .iter()
            .find(|instance| instance.name == name)
            .and_then(|instance| self.units.get(instance.block.type_name()?))
    }

    pub fn instances(&self) -> &[Instance] {
        &self.root.instances
    }

    pub fn buses(&self) -> &[Bus] {
        &self.root.buses
    }

    /// The bus that `instance` is reached through, where the root names its buses.
    pub fn bus_of(&self, instance: &Instance) -> Option<&Bus> {
        tree::bus_of(&self.root.buses, instance)
    }

    pub fn power_domains(&self) -> &[PowerDomain] {
        &self.root.power_domains
    }

    pub fn dma_requests(&self) -> &[DmaRequest] {
        &self.root.dma_requests
    }

    pub fn sleep_maps(&self) -> &[SleepMap] {
        &self.root.sleep_maps
    }

    pub fn interrupts(&self) -> &[Interrupt] {
        &self.root.interrupts
    }

    pub fn interrupt_sources(&self) -> &InterruptSources {
        &self.root.interrupt_sources
    }

    pub fn unbound_interrupts(&self) -> &[UnboundInterrupt] {
        &self.root.unbound_interrupts
    }

    /// Fixed instance controls, with absolute field identities and addresses.
    pub fn controls(&self) -> &[ExpandedControl] {
        &self.controls
    }

    pub fn shared_controls(&self) -> &[SharedControl] {
        &self.root.shared_controls
    }

    pub fn gate_groups(&self) -> &[ExpandedGateGroup] {
        &self.gate_groups
    }

    pub fn clock_sources(&self) -> &[ClockSource] {
        &self.root.clock_sources
    }

    /// Where a read's selection has the first slave's bit, where the root says it.
    pub fn read_select_shift(&self) -> Option<u8> {
        self.root.analog_i2c.read_select_shift
    }

    pub fn analog_instances(&self) -> &[AnalogInstance] {
        &self.root.analog_i2c.instances
    }

    /// The devices behind command ports, each with the type its part's
    /// facts name.
    pub fn command_ports(&self) -> &[CommandPort] {
        &self.command_ports
    }

    /// The RAM regions, resolved: a place of the facts with the facts'
    /// bounds, or a range the root states with its view and sources.
    pub fn ram_regions(&self) -> &[RamRegion] {
        &self.ram_regions
    }

    /// The chip's shared dictionaries and flag sets.
    pub fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    /// The memory layouts, each with the placement the root gives it.
    pub fn layouts(&self) -> &[MemoryLayout] {
        &self.layouts
    }

    /// Every register element of every instance, MMIO instances first, in
    /// root order and then offset order.
    pub fn registers(&self) -> &[ExpandedRegister] {
        &self.registers
    }

    /// The register element `INSTANCE.REGISTER`.
    pub fn register(&self, identity: &str) -> Option<&ExpandedRegister> {
        self.registers
            .iter()
            .find(|register| register.identity == identity)
    }

    /// The value named `name` of the field `INSTANCE.REGISTER.FIELD`.
    pub fn field_value(&self, identity: &str, name: &str) -> Option<u32> {
        self.field(identity)?
            .values
            .iter()
            .find(|value| value.name == name)
            .map(|value| value.value)
    }

    /// The field `INSTANCE.REGISTER.FIELD`.
    pub fn field(&self, identity: &str) -> Option<&ExpandedField> {
        let (register, _) = identity.rsplit_once('.')?;
        self.register(register)?
            .fields
            .iter()
            .find(|field| field.identity == identity)
    }
}

fn safe_include(
    context: Context<'_>,
    include: &str,
    seen: &mut BTreeSet<String>,
) -> Result<(), Error> {
    if crate::validate_relative_fragment(include).is_err() {
        return Err(refused(
            context,
            include,
            ErrorKind::UnsafePath(include.to_owned()),
        ));
    }
    if !seen.insert(include.to_owned()) {
        return Err(refused(
            context,
            include,
            ErrorKind::DuplicateInclude(include.to_owned()),
        ));
    }
    Ok(())
}

/// The root's instances, each with the file that holds it: the root's own rows, or those of
/// the files it names.
fn load_instances(
    fs: &dyn FileSystem,
    context: Context<'_>,
    base: &Path,
    harts: Option<topology::Geometry>,
    root: &mut RootFile,
) -> Result<(), Error> {
    if root.instance_files.is_empty() {
        root.instances = topology::instances(std::mem::take(&mut root.instances), context.path)?;
        return Ok(());
    }
    if let Some(own) = root.instances.first() {
        return Err(refused(context, &own.name, ErrorKind::InstanceOfRoot));
    }
    let mut seen = BTreeSet::new();
    for include in &root.instance_files {
        safe_include(context, include, &mut seen)?;
        let path = base.join(include);
        let text = crate::read_text(fs, &path)
            .map_err(|error| Error::new(&path, "", mmio::ErrorKind::Read(error)))?;
        let text = topology::resolve(&text, harts, &path)?;
        let file: InstanceFile = toml_edit::de::from_str(&text)
            .map_err(|error| Error::new(&path, "", mmio::ErrorKind::Parse(error.to_string())))?;
        root.instances
            .extend(topology::instances(file.instances, &path)?);
    }
    Ok(())
}

/// The chip's shared dictionaries and flag sets, each checked, every name
/// once.
fn load_definitions(
    fs: &dyn FileSystem,
    context: Context<'_>,
    base: &Path,
    include: Option<&str>,
) -> Result<Definitions, Error> {
    let Some(include) = include else {
        return Ok(Definitions::default());
    };
    safe_include(context, include, &mut BTreeSet::new())?;
    let path = base.join(include);
    let text = crate::read_text(fs, &path)
        .map_err(|error| Error::new(&path, "", mmio::ErrorKind::Read(error)))?;
    let definitions: Definitions = toml_edit::de::from_str(&text)
        .map_err(|error| Error::new(&path, "", mmio::ErrorKind::Parse(error.to_string())))?;
    let context = Context {
        path: &path,
        ..context
    };
    let mut names = BTreeSet::new();
    for dictionary in &definitions.dictionaries {
        check_dictionary(context, &dictionary.name, dictionary)?;
        if !names.insert(dictionary.name.clone()) {
            return Err(refused(
                context,
                &dictionary.name,
                mmio::ErrorKind::Duplicate(dictionary.name.clone()),
            ));
        }
    }
    for flags in &definitions.flags {
        check_flags(context, &flags.name, flags)?;
        if !names.insert(flags.name.clone()) || !names.insert(flags.flag.clone()) {
            return Err(refused(
                context,
                &flags.name,
                mmio::ErrorKind::Duplicate(flags.name.clone()),
            ));
        }
    }
    Ok(definitions)
}

fn load_types(
    fs: &dyn FileSystem,
    context: Context<'_>,
    base: &Path,
    includes: &[String],
    harts: Option<topology::Geometry>,
    definitions: &Definitions,
) -> Result<BTreeMap<String, BlockType>, Error> {
    let mut seen = BTreeSet::new();
    let mut types = BTreeMap::new();
    let mut budget = ExpansionBudget::default();
    for include in includes {
        safe_include(context, include, &mut seen)?;
        let path = base.join(include);
        let text = crate::read_text(fs, &path)
            .map_err(|error| Error::new(&path, "", mmio::ErrorKind::Read(error)))?;
        let text = topology::resolve(&text, harts, &path)?;
        let block_type = BlockType::read(&path, &text, context.evidence, &mut budget, definitions)?;
        let name = block_type.name().to_owned();
        if types.contains_key(&name) {
            return Err(Error::new(
                &block_type.path,
                &name,
                mmio::ErrorKind::Duplicate(format!("type {name}")),
            ));
        }
        types.insert(name, block_type);
    }
    Ok(types)
}

/// The units the root names, each read by the shape from its directory below
/// `checkout`, its type put among `types`.
fn load_units(
    fs: &dyn FileSystem,
    context: Context<'_>,
    checkout: &Path,
    directories: &[String],
) -> Result<BTreeMap<String, PlacedUnit>, Error> {
    let mut seen = BTreeSet::new();
    let mut units = BTreeMap::new();
    for directory in directories {
        safe_include(context, directory, &mut seen)?;
        if !matches!(
            directory.split('/').collect::<Vec<_>>().as_slice(),
            ["ip", _, _]
        ) {
            return Err(refused(
                context,
                directory,
                ErrorKind::Unit("a unit lies in `ip/<vendor>/<unit>`".to_owned()),
            ));
        }
        let unit = Unit::load(fs, &checkout.join(directory))
            .map_err(|error| refused(context, directory, ErrorKind::Unit(error.to_string())))?;
        let name = unit.name().to_owned();
        let placed = PlacedUnit {
            directory: directory.clone(),
            unit,
        };
        if units.insert(name.clone(), placed).is_some() {
            return Err(refused(
                context,
                directory,
                mmio::ErrorKind::Duplicate(format!("type {name}")),
            ));
        }
    }
    Ok(units)
}

/// The IDs of the chip's `evidence` and of the `units`' own sources. A record
/// has one place: the chip's catalogs hold none that a unit holds. Two units
/// do not see each other, so each may hold a copy, of one text.
fn sources(
    context: Context<'_>,
    evidence: &RegisterEvidenceSet,
    units: &BTreeMap<String, PlacedUnit>,
) -> Result<BTreeSet<String>, Error> {
    let fail = |id: &str, reason| refused(context, id, ErrorKind::Sources(reason));
    let chip = evidence.source_ids();
    let mut held = BTreeMap::new();
    for placed in units.values() {
        let directory = placed.directory.as_str();
        for source in placed.unit.sources() {
            let id = source.id.as_str();
            if chip.contains(id) {
                return Err(fail(
                    id,
                    format!("{directory} holds it, and so does the chip's evidence"),
                ));
            }
            if let Some((other, text)) = held.insert(id, (directory, source))
                && text != source
            {
                return Err(fail(
                    id,
                    format!("{other} and {directory} hold it with two texts"),
                ));
            }
        }
    }
    let ids = chip
        .into_iter()
        .chain(held.into_keys())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for range in &evidence.ranges {
        if let Some(id) = range.sources.iter().find(|id| !ids.contains(*id)) {
            return Err(fail(
                id,
                format!(
                    "the evidence range {} cites it, and nothing holds it",
                    range.name
                ),
            ));
        }
    }
    Ok(ids)
}

/// Whether the mux of `role` stands before `clock`: the clock's one selector has its name, and one
/// of several, each before another source, is named `<clock>-<source>`.
fn stands_before(role: &str, clock: &str) -> bool {
    match role.strip_prefix(clock) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('-')
            .is_some_and(|source| !source.is_empty()),
        None => false,
    }
}

/// An instance of a unit binds exactly what the unit asks for: each clock
/// and reset role and the source of each interrupt output once, and a mux
/// only before a clock it asks for. The unit's words control no other
/// block. An instance is hart-local where its unit is, and nowhere else: it
/// binds each role once for each hart, by the role's name with the hart's
/// number behind it.
fn check_units(
    context: Context<'_>,
    root: &RootFile,
    units: &BTreeMap<String, PlacedUnit>,
    harts: u32,
) -> Result<(), Error> {
    for instance in &root.instances {
        let Some((of, placed)) = instance
            .block
            .type_name()
            .and_then(|of| units.get(of).map(|placed| (of, placed)))
        else {
            continue;
        };
        let context = Context {
            path: &instance.file,
            ..context
        };
        let fail = |reason: String| refused(context, &instance.name, ErrorKind::Unit(reason));
        match (instance.hart_local.is_some(), placed.unit.hart_local()) {
            (true, false) => {
                return Err(fail(format!(
                    "is hart-local, and the owners of {} do not say their hart",
                    of
                )));
            }
            (false, true) => {
                return Err(fail(format!(
                    "is every hart's, and each hart has its own of {}",
                    of
                )));
            }
            (true, true) | (false, false) => {}
        }
        let inputs = placed.unit.inputs();
        // The roles as the instance names them.
        let each = |roles: &[String]| -> Vec<String> {
            if placed.unit.hart_local() {
                roles
                    .iter()
                    .flat_map(|role| (0..harts).map(move |hart| format!("{role}{hart}")))
                    .collect()
            } else {
                roles.to_vec()
            }
        };
        let asked_clocks = each(&inputs.clocks);
        let roles = |links: &'_ [Control]| {
            links
                .iter()
                .map(|link| link.role.clone())
                .collect::<Vec<_>>()
        };
        let conditions = instance.conditions.iter().map(|row| row.role.clone());
        let mut clocks = roles(&instance.clocks);
        clocks.extend(instance.ungated.iter().map(|row| row.role.clone()));
        for (what, asked, links) in [
            ("clock", &asked_clocks, clocks),
            ("reset", &each(&inputs.resets), roles(&instance.resets)),
            ("power", &each(&inputs.powers), roles(&instance.powers)),
            ("condition", &each(&inputs.conditions), conditions.collect()),
        ] {
            let mut bound = BTreeSet::new();
            for role in &links {
                if !asked.contains(role) {
                    return Err(fail(format!(
                        "binds the {what} {role}, which {} does not ask for",
                        of
                    )));
                }
                bound.insert(role.as_str());
            }
            if let Some(unbound) = asked.iter().find(|role| !bound.contains(role.as_str())) {
                return Err(fail(format!(
                    "leaves the {what} {unbound} of {} unbound",
                    of
                )));
            }
        }
        if let Some(mux) = instance.muxes.iter().find(|mux| {
            !asked_clocks
                .iter()
                .any(|clock| stands_before(&mux.role, clock))
        }) {
            return Err(fail(format!(
                "binds the mux {} before no clock of {}",
                mux.role, of
            )));
        }
        for output in placed.unit.outputs() {
            let sources = root
                .interrupts
                .iter()
                .filter(|interrupt| {
                    interrupt.instance == instance.name
                        && interrupt.output.as_ref() == Some(&output.name)
                })
                .count();
            if sources != 1 {
                return Err(fail(format!(
                    "binds {sources} interrupt sources to the output {} of {}, not one",
                    output.name, of
                )));
            }
        }
    }
    let controls = root.instances.iter().flat_map(|instance| {
        instance
            .clocks
            .iter()
            .chain(&instance.resets)
            .chain(&instance.powers)
            .map(|link| link.field.as_str())
            .chain(instance.muxes.iter().map(|mux| mux.field.as_str()))
    });
    for field in controls {
        let of = field
            .split_once('.')
            .map_or(field, |(instance, _)| instance);
        if root.instances.iter().any(|instance| {
            instance.name == of
                && instance
                    .block
                    .type_name()
                    .is_some_and(|name| units.contains_key(name))
        }) {
            return Err(refused(
                context,
                field,
                ErrorKind::Unit("a unit's field gates, resets or selects no block's input: that is a chip's own block's".to_owned()),
            ));
        }
    }
    Ok(())
}

/// Memory layouts keep their own format; the root, not the file, places them.
fn load_layouts(
    fs: &dyn FileSystem,
    context: Context<'_>,
    base: &Path,
    includes: &[String],
) -> Result<Vec<MemoryLayout>, Error> {
    let mut seen = BTreeSet::new();
    for include in includes {
        safe_include(context, include, &mut seen)?;
    }
    if includes.is_empty() {
        return Ok(Vec::new());
    }
    let layouts = layouts::parse_layouts(fs, base, includes)
        .map_err(|error| refused(context, "", ErrorKind::Layouts(Box::new(error))))?;
    for layout in &layouts {
        if !layout.placement.is_empty() {
            return Err(refused(
                context,
                &layout.name,
                ErrorKind::Placement(
                    "the layout file places itself; the root's layout-placements place it"
                        .to_owned(),
                ),
            ));
        }
        for review in &layout.review {
            if !review.sources.is_empty() {
                context.sources(&review.entity, &review.sources)?;
            }
        }
    }
    Ok(layouts)
}

/// RAM regions by name, resolved: unique lowercase names, nonempty ranges
/// that fit 32 bits. A row names a place of the facts' memory map
/// (`memory`), whose bounds the facts give in the CPU's view and whose
/// kind is `dma` (a RAM region is memory the hardware reads), and nothing
/// else; or states `view`, `base`, `size` and its `sources`, a bus's view
/// naming an instance. The DMA window ([`DMA_REGION`]) is
/// the facts' alone.
fn resolve_ram_regions(
    context: Context<'_>,
    root: &RootFile,
    facts: &Facts,
) -> Result<Vec<RamRegion>, Error> {
    let mut out: Vec<RamRegion> = Vec::new();
    for row in &root.ram_regions {
        let fail = |reason: String| refused(context, &row.name, ErrorKind::RamRegion(reason));
        if row.name.is_empty()
            || !row
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(refused(
                context,
                &row.name,
                mmio::ErrorKind::InvalidName(format!(
                    "RAM region {:?} is not lowercase-kebab",
                    row.name
                )),
            ));
        }
        let region = match (row.memory, &row.view, row.base, row.size) {
            (Some(place), None, None, None) => {
                if !row.sources.is_empty() {
                    return Err(fail(format!(
                        "names the facts' `{place}`, whose sources are the facts'; it states none"
                    )));
                }
                let memory = facts.memory(place).ok_or_else(|| {
                    fail(format!(
                        "names `{place}`, which the chip's facts do not map"
                    ))
                })?;
                if memory.kind != oer_build_chip_facts::RegionKind::Dma {
                    return Err(fail(format!(
                        "names the facts' `{place}`, whose kind is `{:?}`, not `dma`: the hardware reads a RAM region",
                        memory.kind
                    )));
                }
                RamRegion {
                    name: row.name.clone(),
                    base: memory.base,
                    size: memory.size,
                    origin: RegionOrigin::Facts(place),
                }
            }
            (None, Some(view), Some(base), Some(size)) => {
                if row.name == DMA_REGION {
                    return Err(fail(format!(
                        "states its bounds; the {} is a place of the chip's facts (`memory = \"internal-sram\"`)",
                        DMA_REGION
                    )));
                }
                if let AddressView::Bus(bus) = view
                    && !root.instances.iter().any(|instance| &instance.name == bus)
                {
                    return Err(fail(format!("its view's bus {bus} is no instance")));
                }
                context.sources(&row.name, &row.sources)?;
                RamRegion {
                    name: row.name.clone(),
                    base,
                    size,
                    origin: RegionOrigin::Stated {
                        view: view.clone(),
                        sources: row.sources.clone(),
                    },
                }
            }
            _ => {
                return Err(fail(
                    "names a place of the facts (`memory`) alone, or states `view`, `base` and `size`"
                        .to_owned(),
                ));
            }
        };
        if region
            .base
            .checked_add(region.size)
            .filter(|end| region.size > 0 && *end <= 1 << 32)
            .is_none()
        {
            return Err(fail(
                "is empty, overflows or does not fit 32 bits".to_owned(),
            ));
        }
        if out.iter().any(|other| other.name == region.name) {
            return Err(refused(
                context,
                &row.name,
                mmio::ErrorKind::Duplicate(format!("RAM region {}", row.name)),
            ));
        }
        out.push(region);
    }
    Ok(out)
}

/// Each MMIO instance names an MMIO type, has a word-aligned nonempty
/// extent holding every word of its type and overlaps no other instance
/// or RAM region. A hart-local instance needs the root's hart facts and
/// cites its sources.
fn check_instances(
    context: Context<'_>,
    root: &RootFile,
    types: &BTreeMap<String, BlockType>,
    harts: Option<topology::Geometry>,
    ram_regions: &[RamRegion],
    names: &mut BTreeSet<String>,
) -> Result<(), Error> {
    let mut ranges = Vec::new();
    for instance in &root.instances {
        let context = Context {
            path: &instance.file,
            ..context
        };
        let fail = |kind: ErrorKind| refused(context, &instance.name, kind);
        check_name(&instance.name, false).map_err(|kind| fail(kind.into()))?;
        if !names.insert(instance.name.clone()) {
            return Err(fail(
                mmio::ErrorKind::Duplicate(format!("instance {}", instance.name)).into(),
            ));
        }
        // Nothing is known of an unread one's registers, so nothing of it is checked.
        let block_type = match &instance.block {
            Block::Unread(_) => None,
            Block::Type(name) => {
                let block_type = types
                    .get(name)
                    .ok_or_else(|| fail(ErrorKind::UnknownType(name.to_owned())))?;
                if block_type.space() != Space::Mmio {
                    return Err(fail(ErrorKind::WrongSpace {
                        block_type: name.clone(),
                        expected: Space::Mmio.label(),
                        found: block_type.space().label(),
                    }));
                }
                Some(block_type)
            }
        };
        let extent = &instance.extent;
        let end = instance
            .base
            .checked_add(extent.size)
            .filter(|_| {
                extent.size > 0 && instance.base.is_multiple_of(4) && extent.size.is_multiple_of(4)
            })
            .ok_or_else(|| {
                fail(ErrorKind::Extent(
                    "base and size are word-aligned, the size nonzero and the end in range"
                        .to_owned(),
                ))
            })?;
        if extent.partial || !extent.sources.is_empty() {
            context.sources(&instance.name, &extent.sources)?;
        }
        context.sources(&instance.name, &instance.sources)?;
        if let Some(hart_local) = &instance.hart_local {
            if harts.is_none() {
                return Err(fail(ErrorKind::HartLocal(
                    "needs the chip's facts".to_owned(),
                )));
            }
            context.sources(&instance.name, &hart_local.sources)?;
        }
        if let Some(element) = block_type
            .into_iter()
            .flat_map(|of| &of.elements)
            .find(|element| {
                element
                    .end()
                    .is_none_or(|end| u64::from(end.get()) > extent.size)
            })
        {
            return Err(fail(ErrorKind::OutsideExtent(format!(
                "{}.{}",
                instance.name, element.name
            ))));
        }
        ranges.push((instance.base, end, format!("instance {}", instance.name)));
    }
    // A region of a bus's view is no address of the CPU's map.
    for region in ram_regions.iter().filter(|region| {
        !matches!(
            region.origin,
            RegionOrigin::Stated {
                view: AddressView::Bus(_),
                ..
            }
        )
    }) {
        ranges.push((
            region.base,
            region.base.saturating_add(region.size),
            format!("RAM region {}", region.name),
        ));
    }
    ranges.sort();
    for pair in ranges.windows(2) {
        if let [first, second] = pair
            && first.1 > second.0
        {
            return Err(refused(
                context,
                &second.2,
                ErrorKind::AddressOverlap(first.2.clone()),
            ));
        }
    }
    Ok(())
}

/// Interrupt sources have unique names and numbers and name an MMIO
/// instance and, when its type names outputs, one of them. A type whose instance
/// raises several names them: the row says which.
fn check_interrupts(
    context: Context<'_>,
    root: &RootFile,
    types: &BTreeMap<String, BlockType>,
) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    let mut numbers = BTreeSet::new();
    let count = root.interrupt_sources.count;
    context.sources("interrupt-sources", &root.interrupt_sources.sources)?;
    if count > u32::from(u16::MAX) + 1 {
        return Err(refused(
            context,
            "interrupt-sources",
            ErrorKind::InterruptCoverage("count exceeds the u16 source number space".to_owned()),
        ));
    }
    for (name, source) in root
        .interrupts
        .iter()
        .map(|irq| (&irq.name, irq.source))
        .chain(
            root.unbound_interrupts
                .iter()
                .map(|irq| (&irq.name, irq.source)),
        )
    {
        check_name(name, false).map_err(|kind| refused(context, name, kind))?;
        if !names.insert(name.as_str()) {
            return Err(refused(
                context,
                name,
                mmio::ErrorKind::Duplicate(format!("interrupt {name}")),
            ));
        }
        if !numbers.insert(source) {
            return Err(refused(
                context,
                name,
                ErrorKind::DuplicateSourceNumber(source),
            ));
        }
        if u32::from(source) >= count {
            return Err(refused(
                context,
                name,
                ErrorKind::InterruptCoverage(format!("source {source} is outside 0..{count}")),
            ));
        }
    }
    for interrupt in &root.interrupts {
        let fail = |kind: ErrorKind| refused(context, &interrupt.name, kind);
        context.sources(&interrupt.name, &interrupt.sources)?;
        let instance = root
            .instances
            .iter()
            .find(|instance| instance.name == interrupt.instance)
            .ok_or_else(|| fail(ErrorKind::UnknownInstance(interrupt.instance.clone())))?;
        // Who reads the block names its outputs: until then a source is the instance's and no more.
        let Some(block_type) = instance.block.type_name().and_then(|of| types.get(of)) else {
            if let Some(output) = &interrupt.output {
                return Err(fail(ErrorKind::Output(format!(
                    "{} is unread, so it has no output {output}",
                    instance.name
                ))));
            }
            continue;
        };
        let outputs = &block_type.file.interrupt_outputs;
        match &interrupt.output {
            None if !outputs.is_empty() => {
                return Err(fail(ErrorKind::Output(format!(
                    "type {} names its outputs; name one",
                    block_type.name()
                ))));
            }
            None if root
                .interrupts
                .iter()
                .filter(|other| other.instance == interrupt.instance)
                .count()
                > 1 =>
            {
                return Err(fail(ErrorKind::Output(format!(
                    "{} raises several sources, and type {} names no outputs to tell them apart",
                    interrupt.instance,
                    block_type.name()
                ))));
            }
            Some(output) if outputs.is_empty() => {
                return Err(fail(ErrorKind::Output(format!(
                    "type {} names no outputs, so not {output}",
                    block_type.name()
                ))));
            }
            Some(output) if !outputs.iter().any(|known| &known.name == output) => {
                return Err(fail(ErrorKind::Output(format!(
                    "type {} has no output {output}",
                    block_type.name()
                ))));
            }
            _ => {}
        }
    }
    for interrupt in &root.unbound_interrupts {
        if interrupt.reason.trim().is_empty() {
            return Err(refused(
                context,
                &interrupt.name,
                ErrorKind::InterruptCoverage("unbound source needs a nonblank reason".to_owned()),
            ));
        }
        context.sources(&interrupt.name, &interrupt.sources)?;
    }
    for source in 0..count {
        // The count was checked against the source number space above.
        let source = source as u16;
        if !numbers.contains(&source) {
            return Err(refused(
                context,
                "interrupt-sources",
                ErrorKind::MissingInterruptSource(source),
            ));
        }
    }
    Ok(())
}

/// Analog-I2C instances name analog types, take unique codes and keep
/// unambiguous request routes.
fn check_analog(
    context: Context<'_>,
    root: &RootFile,
    types: &BTreeMap<String, BlockType>,
    names: &mut BTreeSet<String>,
) -> Result<(), Error> {
    let mut codes = BTreeSet::new();
    let mut routes = BTreeSet::new();
    let mut slaves = BTreeMap::new();
    for instance in &root.analog_i2c.instances {
        let fail = |kind: ErrorKind| refused(context, &instance.name, kind);
        check_name(&instance.name, false).map_err(|kind| fail(kind.into()))?;
        if !names.insert(instance.name.clone()) {
            return Err(fail(
                mmio::ErrorKind::Duplicate(format!("instance {}", instance.name)).into(),
            ));
        }
        let block_type = types
            .get(&instance.block_type)
            .ok_or_else(|| fail(ErrorKind::UnknownType(instance.block_type.clone())))?;
        if block_type.space() != Space::ByteRegisters {
            return Err(fail(ErrorKind::WrongSpace {
                block_type: instance.block_type.clone(),
                expected: Space::ByteRegisters.label(),
                found: block_type.space().label(),
            }));
        }
        if !codes.insert(instance.code) {
            return Err(fail(ErrorKind::DuplicateCode(instance.code)));
        }
        context.sources(&instance.name, &instance.sources)?;
        for route in &instance.routes {
            let entity = format!("{}.{}", instance.name, route.profile);
            if route.profile.is_empty()
                || !route
                    .profile
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                || route.host > 1
                || route
                    .read_select(root.analog_i2c.read_select_shift)
                    .is_none()
                || !matches!(route.read_mask_bits, 24 | 32)
            {
                return Err(refused(
                context,
                    &entity,
                    ErrorKind::Route(
                        "needs a profile name, host 0 or 1, 24 or 32 read-mask bits, and for a slave-bit the root's read-select-shift, both within 16 bits"
                            .to_owned(),
                    ),
                ));
            }
            if let Some(bit) = route.slave_bit
                && slaves
                    .insert((route.profile.clone(), bit), instance.code)
                    .is_some_and(|other| other != instance.code)
            {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Route(format!(
                        "profile {} gives the slave-bit {bit} to two blocks",
                        route.profile
                    )),
                ));
            }
            if !routes.insert((route.profile.clone(), route.request_code)) {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::Route(format!(
                        "profile {} routes request code {:#04x} twice",
                        route.profile, route.request_code
                    )),
                ));
            }
            context.sources(&entity, &route.sources)?;
        }
    }
    Ok(())
}

/// Each command-port instance names an MMIO instance as its port, once;
/// every device the facts attach names a command port. A device's type was
/// read and checked by the shape when the facts were.
fn check_command_ports(
    context: Context<'_>,
    root: &RootFile,
    facts: &Facts,
    names: &mut BTreeSet<String>,
) -> Result<Vec<CommandPort>, Error> {
    let mut ports = Vec::new();
    for instance in &root.command_port.instances {
        let fail = |kind: ErrorKind| refused(context, &instance.name, kind);
        check_name(&instance.name, false).map_err(|kind| fail(kind.into()))?;
        if !names.insert(instance.name.clone()) {
            return Err(fail(
                mmio::ErrorKind::Duplicate(format!("instance {}", instance.name)).into(),
            ));
        }
        if !root.instances.iter().any(|mmio| mmio.name == instance.port) {
            return Err(fail(ErrorKind::UnknownInstance(instance.port.clone())));
        }
        if ports
            .iter()
            .any(|port: &CommandPort| port.port == instance.port)
        {
            return Err(fail(
                mmio::ErrorKind::Duplicate(format!("command port {}", instance.port)).into(),
            ));
        }
        context.sources(&instance.name, &instance.sources)?;
        ports.push(CommandPort {
            name: instance.name.clone(),
            port: instance.port.clone(),
            device_types: facts
                .devices
                .iter()
                .filter(|device| device.port == instance.port)
                .map(|device| device.unit.name().to_owned())
                .collect(),
            sources: instance.sources.clone(),
        });
    }
    if let Some(device) = facts
        .devices
        .iter()
        .find(|device| !ports.iter().any(|port| port.port == device.port))
    {
        return Err(refused(
            context,
            &device.port,
            ErrorKind::CommandPort(format!(
                "the facts attach a device to {}, which is no command port",
                device.port
            )),
        ));
    }
    Ok(ports)
}

/// Every placement names a layout once and existing RAM regions; an array
/// lies where its elements do, and an address field names RAM regions.
fn place_layouts(
    context: Context<'_>,
    root: &RootFile,
    regions: &BTreeMap<String, (u64, u64)>,
    layouts: &mut [MemoryLayout],
) -> Result<(), Error> {
    let mut placed = BTreeSet::new();
    for placement in &root.layout_placements {
        let fail =
            |reason: String| refused(context, &placement.layout, ErrorKind::Placement(reason));
        if !placed.insert(placement.layout.as_str()) {
            return Err(refused(
                context,
                &placement.layout,
                mmio::ErrorKind::Duplicate(format!("placement of {}", placement.layout)),
            ));
        }
        let distinct = placement.regions.iter().collect::<BTreeSet<_>>();
        if placement.regions.is_empty() || distinct.len() != placement.regions.len() {
            return Err(fail("names one or more regions, each once".to_owned()));
        }
        if let Some(region) = placement
            .regions
            .iter()
            .find(|region| !regions.contains_key(*region))
        {
            return Err(fail(format!("RAM region {region} is not in the root")));
        }
        let layout = layouts
            .iter_mut()
            .find(|layout| layout.name == placement.layout)
            .ok_or_else(|| fail(format!("no included layout is {}", placement.layout)))?;
        if layout.carrier == LayoutCarrier::CpuNumber {
            return Err(fail(
                "a number the CPU computes is no memory and lies in no region".to_owned(),
            ));
        }
        layout.placement = placement.regions.clone();
    }
    for layout in layouts.iter() {
        let fail = |reason: String| refused(context, &layout.name, ErrorKind::Placement(reason));
        for field in layout.units.iter().flat_map(|unit| &unit.fields) {
            if let Some(region) = field
                .placement
                .iter()
                .find(|region| !regions.contains_key(*region))
            {
                return Err(fail(format!(
                    "field {} names RAM region {region}, which is not in the root",
                    field.name
                )));
            }
        }
    }
    Ok(())
}

/// Every instance's registers and fields at their addresses.
fn expand(
    context: Context<'_>,
    root: &RootFile,
    types: &BTreeMap<String, BlockType>,
    budget: &mut ExpansionBudget,
) -> Result<Vec<ExpandedRegister>, Error> {
    let mut out = Vec::new();
    let placed = root
        .instances
        .iter()
        .filter_map(|instance| {
            Some((
                &instance.name,
                instance.block.type_name()?,
                Placed::Mmio(instance.base),
            ))
        })
        .chain(root.analog_i2c.instances.iter().map(|instance| {
            (
                &instance.name,
                instance.block_type.as_str(),
                Placed::Analog(instance.code),
            )
        }));
    let mut count = 0;
    for (instance, name, _) in placed.clone() {
        let block_type = types
            .get(name)
            .ok_or_else(|| refused(context, instance, ErrorKind::UnknownType(name.to_owned())))?;
        for element in &block_type.elements {
            let fail = |kind: ErrorKind| refused(context, instance, kind);
            let register = block_type
                .templates
                .get(&element.key)
                .ok_or_else(|| fail(ErrorKind::UnknownType(element.key.clone())))?;
            let source_bytes = |key: &str| -> Result<u64, Error> {
                let review = block_type
                    .reviews
                    .get(key)
                    .ok_or_else(|| fail(mmio::ErrorKind::ReviewIncomplete("review").into()))?;
                Ok(review.sources.iter().fold(0u64, |sum, source| {
                    sum.saturating_add(source.len() as u64)
                        .saturating_add(std::mem::size_of::<String>() as u64)
                }))
            };
            // Each identity is owned by both the record and its review.
            let identity = (instance.len() as u64)
                .saturating_add(element.name.len() as u64)
                .saturating_add(1);
            let mut text = identity
                .saturating_mul(2)
                .saturating_add(instance.len() as u64)
                .saturating_add(element.key.len() as u64)
                .saturating_add(source_bytes(&element.key)?);
            for field in &register.fields {
                text = text
                    .saturating_add(
                        identity
                            .saturating_add(1)
                            .saturating_add(field.name.len() as u64)
                            .saturating_mul(2),
                    )
                    .saturating_add(field.name.len() as u64)
                    .saturating_add(source_bytes(&format!("{}.{}", element.key, field.name))?);
            }
            budget.include(context, instance, 1, 1 + register.fields.len() as u64, text)?;
        }
        count += block_type.elements.len();
    }
    out.try_reserve_exact(count)
        .map_err(|error| refused(context, &root.chip, mmio::ErrorKind::Allocation(error)))?;
    for (instance, block_type, placed) in placed {
        let block_type = types.get(block_type).ok_or_else(|| {
            refused(
                context,
                instance,
                ErrorKind::UnknownType(block_type.to_owned()),
            )
        })?;
        for element in &block_type.elements {
            let identity = format!("{instance}.{}", element.name);
            let fail = |kind: ErrorKind| refused(context, &identity, kind);
            let location = match placed {
                Placed::Mmio(base) => Location::Mmio {
                    address: base + u64::from(element.offset.get()),
                },
                Placed::Analog(block) => Location::AnalogI2c(AnalogAddress {
                    block,
                    index: u8::try_from(element.offset.get()).map_err(|_| {
                        fail(
                            mmio::ErrorKind::RegisterGeometry(
                                "analog byte index is above 0xff".to_owned(),
                            )
                            .into(),
                        )
                    })?,
                }),
            };
            let register = block_type
                .templates
                .get(&element.key)
                .ok_or_else(|| fail(ErrorKind::UnknownType(element.key.clone())))?;
            let review = |key: &str, identity: &str| {
                block_type
                    .reviews
                    .get(key)
                    .map(|review| ReviewAnnotation {
                        entity: identity.to_owned(),
                        ..review.clone()
                    })
                    .ok_or_else(|| fail(mmio::ErrorKind::ReviewIncomplete("review").into()))
            };
            let mut fields = Vec::with_capacity(register.fields.len());
            for field in &register.fields {
                let (low, width) = parse_bits(&field.bits).map_err(|kind| fail(kind.into()))?;
                let field_identity = format!("{identity}.{}", field.name);
                fields.push(ExpandedField {
                    review: review(&format!("{}.{}", element.key, field.name), &field_identity)?,
                    identity: field_identity,
                    name: field.name.clone(),
                    low,
                    width,
                    class: field.class,
                    reads: field.reads.as_ref().map(|reads| reads.value),
                    values: field.values.clone(),
                    dictionary: field.dictionary.clone(),
                });
            }
            fields.sort_by_key(|field| field.low);
            let reset = if register.element_resets.is_empty() {
                register.reset
            } else {
                let dim = register.dim.ok_or_else(|| {
                    fail(
                        mmio::ErrorKind::Dim("element resets need an indexed register".into())
                            .into(),
                    )
                })?;
                let ordinal = (0..dim.count)
                    .position(|i| {
                        register
                            .name
                            .replace("%s", &dim.first.wrapping_add(i).to_string())
                            == element.name
                    })
                    .ok_or_else(|| {
                        fail(
                            mmio::ErrorKind::Dim("reset element has no family index".into()).into(),
                        )
                    })?;
                Some(
                    register
                        .element_resets
                        .get(ordinal)
                        .copied()
                        .ok_or_else(|| {
                            fail(mmio::ErrorKind::Dim("reset list omits an element".into()).into())
                        })?,
                )
            };
            out.push(ExpandedRegister {
                review: review(&element.key, &identity)?,
                identity,
                instance: instance.clone(),
                key: element.key.clone(),
                location,
                width: element.width,
                reset,
                stands_through_reset: register.stands_through_reset.is_some(),
                reserved: register
                    .reserved
                    .as_ref()
                    .map_or(0, |reserved| reserved.mask),
                fields,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum Placed {
    Mmio(u64),
    Analog(u8),
}
