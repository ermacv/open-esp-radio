//! The stack gate of an image build. One analysis of each ELF
//! (`oer-tools-image-stack`, with the pinned ROM ELF and its reviewed summaries)
//! bounds every stack the image runs on:
//!
//! - the runtime's interrupt stacks ([`crate::interrupts`]);
//! - each task stack the policy names, from the function that runs on it
//!   (its root, by symbol): the root's worst-case call chain must leave the
//!   stack's storage the policy's minimum free bytes;
//! - the bootstrap image's stack, from its root likewise.
//!
//! The boot hart's task bound may be partial unless the image declares it
//! proven; its known part must fit and unresolved sites are reported. Other
//! harts require complete task bounds. Bootstrap paths retain their handoff proof.
//! A root symbol the image lacks fails,
//! as does an image without compiler frame records or a linked function
//! without a record that the coverage review does not explain.

pub mod budget;
pub mod contract;
pub mod cores;
mod coverage;
pub mod frames;
pub mod handoff;
pub mod profile;
pub mod reachability;
pub mod rom;
pub mod sites;

use oer_portable_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use oer_chips_family_facts::generate::{RootKind, Stage};
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use oer_tools_image_stack::taken::Fact as Taken;

/// The link that made an ELF: its stage (which roots it holds) and the
/// compiler's facts that link read.
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
    pub stage: Stage,
    pub taken: &'a Taken,
    /// The trap entries the image installs in place of the chip's.
    pub installed: &'a [crate::roots::InstalledTrap],
}
use oer_tools_image_stack::{
    Analysis, Bound, Dwarf, Function, Reason, Resolutions, Summary, analyze, image_resolutions,
    location_queries, parse_summaries, read_debug, read_locations, stack_sizes,
};
use oer_tools_os_process::Parent;

pub use coverage::{Coverage, CoverageCategory, CoveragePolicy, CoverageReview};
use oer_tools_chip_profile::policy::{StackPolicy, Storage};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

use crate::stack::contract::Contract;

/// The assumptions a check admits in a bound, each by name: a bound resting
/// on one is conditional and passes with a warning; any other fails. Each
/// leaves this list in the pull request that proves it.
pub const ADMITTED: &[oer_tools_image_stack::Assumption] =
    &[oer_tools_image_stack::Assumption::ExecutorInvariant];

/// Every assumption the analysis can make is admitted: the stacks' sizing
/// (`linker::task_stack`, `linker::irq_stacks`) asks no assumption of a
/// bound. A new assumption fails to compile here, where it is admitted
/// (and added to [`ADMITTED`]) or the sizing asks for it again.
const _: fn(oer_tools_image_stack::Assumption) = |assumption| match assumption {
    oer_tools_image_stack::Assumption::ExecutorInvariant => {}
};

/// What a bound with a number rests on, by short name: each assumption, and
/// `nesting` where a handler may lower the interrupt level. `None` when it
/// rests on nothing: the bound is proven.
pub fn conditions(
    assumptions: &BTreeSet<oer_tools_image_stack::Assumption>,
    nesting: bool,
) -> Option<String> {
    let names: Vec<&str> = assumptions
        .iter()
        .map(|assumption| assumption.name())
        .chain(nesting.then_some("nesting"))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// A bound's state in a report: `proven` only when it rests on nothing,
/// `conditional (…)` naming what it rests on, `partial` without a number.
pub fn bound_state(
    bytes: Option<Offset>,
    assumptions: &BTreeSet<oer_tools_image_stack::Assumption>,
    nesting: bool,
) -> String {
    match (bytes, conditions(assumptions, nesting)) {
        (None, _) => "partial".to_owned(),
        (Some(_), None) => "proven".to_owned(),
        (Some(_), Some(conditions)) => format!("conditional ({conditions})"),
    }
}

/// What a standalone analysis of an image runs on: the file system that
/// holds the image, its inputs and its reports.
#[derive(Clone, Copy)]
pub struct Environment<'a> {
    pub fs: &'a dyn oer_tools_os_durable::FileSystem,
}

/// Bound the runtime `image`'s task stacks, write their reports into
/// `output`, then check them and the frame coverage under `policy`; returns
/// the warnings they passed with.
pub fn audit_runtime_stacks(
    fs: &dyn oer_tools_os_durable::FileSystem,
    image: &Image,
    policy: &StackPolicy,
    output: &Path,
) -> Result<Vec<String>> {
    let stacks = StackAudit::of(fs, image, policy, &policy.runtime_task_stacks())?;
    write_reports(
        fs,
        image,
        policy,
        &stacks,
        output,
        oer_tools_image_report::StackReport::Runtime,
    )
    .and_then(|profiled| Ok((stacks.check()?, profiled)))
    .map(|(mut warnings, profiled)| {
        warnings.extend(profiled);
        warnings
    })
}

/// Bound the bootstrap `image`'s stack, write its reports into
/// `output`, then check it under `policy`. Returns the warnings it passed
/// with; `None` when the policy names no bootstrap stack.
pub fn audit_bootstrap_stack(
    fs: &dyn oer_tools_os_durable::FileSystem,
    image: &Image,
    policy: &StackPolicy,
    output: &Path,
) -> Result<Option<Vec<String>>> {
    let Some(bootstrap) = policy.stacks()?.bootstrap_stack else {
        return Ok(None);
    };
    let audit = StackAudit::of(
        fs,
        image,
        policy,
        &[oer_tools_chip_profile::policy::StackRoot::bootstrap(
            bootstrap,
        )],
    )?;
    let profiled = write_reports(
        fs,
        image,
        policy,
        &audit,
        output,
        oer_tools_image_report::StackReport::Bootstrap,
    )?;
    let mut warnings = audit.check()?;
    warnings.extend(profiled);
    Ok(Some(warnings))
}

/// Write into `output` in `fs` the reports of `audit` of `stack`: the task
/// stacks', their reachability and their profiles. A profile that cannot be
/// read is a warning, returned.
fn write_reports(
    fs: &dyn oer_tools_os_durable::FileSystem,
    image: &Image,
    policy: &StackPolicy,
    audit: &StackAudit,
    output: &Path,
    stack: oer_tools_image_report::StackReport,
) -> Result<Option<String>> {
    use oer_tools_image_report::{CheckedElf, Part, StackReport};
    let elf = match stack {
        StackReport::Bootstrap => CheckedElf::Bootstrap,
        StackReport::Runtime | StackReport::Interrupt => CheckedElf::Runtime,
    };
    let write = |part: Part| crate::write_over(fs, output.join(part.file()), part.render());
    write(Part::TaskStacks {
        elf,
        stacks: audit.record(),
    })?;
    write(audit.reachability(image, policy, stack)?)?;
    Ok(match profile::profiles(image, &audit.roots(policy)) {
        Ok(profiles) => {
            write(Part::StackProfiles { stack, profiles })?;
            None
        }
        Err(error) => Some(format!("{}: {error}", stack.profile_file())),
    })
}

/// Every name of each function's address, demangled, in the ELF's order: a
/// decision about a function reads all of them, for two names may be one
/// body (an alias); a report labels it by the first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Names(BTreeMap<Address<Space>, Vec<String>>);

impl Names {
    /// Add `name` to the names of `address`.
    pub fn add(&mut self, address: Address<Space>, name: String) {
        self.0.entry(address).or_default().push(name);
    }

    /// The label of `address` in a report: its first name.
    pub fn label(&self, address: Address<Space>) -> Option<&str> {
        self.0
            .get(&address)
            .and_then(|names| names.first())
            .map(String::as_str)
    }

    /// Whether any name of `address` is one `is`.
    pub fn any(&self, address: Address<Space>, is: impl Fn(&str) -> bool) -> bool {
        self.0
            .get(&address)
            .is_some_and(|names| names.iter().any(|name| is(name)))
    }

    /// Every address with a name that is one `is`.
    pub fn addresses<'a>(
        &'a self,
        is: impl Fn(&str) -> bool + 'a,
    ) -> impl Iterator<Item = Address<Space>> + 'a {
        self.0
            .iter()
            .filter(move |(_, names)| names.iter().any(|name| is(name)))
            .map(|(&address, _)| address)
    }

    /// Each address's label, for a report.
    pub fn labels(&self) -> BTreeMap<Address<Space>, String> {
        self.0
            .iter()
            .filter_map(|(&address, names)| Some((address, names.first()?.clone())))
            .collect()
    }
}

impl FromIterator<(Address<Space>, String)> for Names {
    fn from_iter<I: IntoIterator<Item = (Address<Space>, String)>>(names: I) -> Self {
        let mut all = Self::default();
        for (address, name) in names {
            all.add(address, name);
        }
        all
    }
}

/// One image's analysis with its pinned ROM, and the facts outside the
/// machine code every stack bound resolves indirect sites with.
pub struct Image {
    pub traps: oer_tools_image_stack::TrapFact,
    pub elf: Arc<[u8]>,
    pub analysis: Analysis,
    /// The image's own functions.
    pub functions: Vec<Function>,
    /// The compiler's frame record of each function (`.stack_sizes`).
    pub stack_sizes: BTreeMap<Address<Space>, Offset>,
    /// Every name of each function's address, demangled.
    pub names: Names,
    pub dwarf: Dwarf,
    pub resolutions: Resolutions,
    /// The functions of the image's one waker vtable, the executor's
    /// (`oer_tools_image_stack::waker_vtable`): what a waker call reaches.
    pub waker_functions: BTreeSet<Address<Space>>,
    /// The chip's address map and interrupt contract, when it names them.
    pub contract: Option<Contract>,
    /// The roots and bounds the contract declares, as the image holds them;
    /// none without a contract.
    pub roots: crate::roots::Checks,
    /// The calls of the compiler's facts to a callee with no body anywhere
    /// (no instance read, not in the archives), by kind (`tasks/628`, rule
    /// 4): counted, no code to read.
    pub bodiless: BTreeMap<oer_tools_image_stack::taken::BodilessKind, usize>,
    /// What the analysis used of its [`budget`].
    pub resources: Box<oer_tools_analysis_riscv_model::AnalysisResources>,
    /// The family's selectors, which apply even when an image supplies its
    /// own stack layout.
    pub observed_functions: Vec<String>,
    /// The names the image declares that the decoder does not decode, as
    /// the image writes them: what of the image's set the analysis reads
    /// nothing of.
    pub not_decoded: Vec<String>,
}

// The image and the interrupt stacks are read from several threads at
// once: they hold no reader that fills itself on demand.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Image>();
    shared::<crate::interrupts::InterruptStacks>();
};

impl Image {
    /// The warning that names what of its declared set the image's analysis
    /// reads nothing of; none where the decoder decodes all of it.
    pub fn not_decoded_warning(&self, name: &str) -> Option<String> {
        (!self.not_decoded.is_empty()).then(|| {
            format!(
                "the {name} image declares names the decoder does not decode: {}",
                self.not_decoded.join(", ")
            )
        })
    }

    /// The analysis of `elf` with the chip's pinned ROM ELF and its
    /// reviewed summaries (`[rom]` of the chip profile).
    /// A missing ROM ELF is fetched by programs started under `parent`.
    /// `stage` names the roots the image is checked to hold.
    pub fn read(
        parent: Parent,
        fs: &dyn oer_tools_os_durable::FileSystem,
        root: &Path,
        profile: &oer_tools_chip_profile::Profile,
        elf: &Path,
        link: Link<'_>,
    ) -> Result<Self> {
        Self::read_with_inputs(
            parent,
            fs,
            root,
            profile,
            elf,
            link,
            &mut oer_tools_os_durable::inputs::Inputs::default(),
        )
    }

    /// Record the analysis sources; the output ELF is fingerprinted separately
    /// after the final link, since placement can change its first-pass bytes.
    pub fn read_with_inputs(
        parent: Parent,
        fs: &dyn oer_tools_os_durable::FileSystem,
        root: &Path,
        profile: &oer_tools_chip_profile::Profile,
        elf: &Path,
        link: Link<'_>,
        inputs: &mut oer_tools_os_durable::inputs::Inputs,
    ) -> Result<Self> {
        let elf = fs
            .read(elf)
            .map_err(|error| format!("cannot read {}: {error}", elf.display()))?;
        Self::of_bytes_with_inputs(parent, fs, root, profile, elf, link, inputs)
    }

    /// Hold the interrupt stacks to `policy`'s margin: the image's own, where
    /// the policy was resolved with it, rather than the chip's default this
    /// analysis was read with.
    ///
    /// # Errors
    ///
    /// The image has an interrupt contract and `policy` names no margin.
    pub fn hold_irq_stacks_to(&mut self, policy: &StackPolicy) -> Result<()> {
        if let Some(contract) = &mut self.contract {
            contract.irq_margin_percent = policy.stack_margin_percent()?;
        }
        Ok(())
    }

    /// [`Self::read`] of the ELF bytes `elf`.
    pub fn of_bytes(
        parent: Parent,
        fs: &dyn oer_tools_os_durable::FileSystem,
        root: &Path,
        profile: &oer_tools_chip_profile::Profile,
        elf: Vec<u8>,
        link: Link<'_>,
    ) -> Result<Self> {
        Self::of_bytes_with_inputs(
            parent,
            fs,
            root,
            profile,
            elf,
            link,
            &mut oer_tools_os_durable::inputs::Inputs::default(),
        )
    }

    fn of_bytes_with_inputs(
        parent: Parent,
        fs: &dyn oer_tools_os_durable::FileSystem,
        root: &Path,
        profile: &oer_tools_chip_profile::Profile,
        elf: Vec<u8>,
        link: Link<'_>,
        inputs: &mut oer_tools_os_durable::inputs::Inputs,
    ) -> Result<Self> {
        let rom = profile.facts.rom.as_ref().ok_or_else(|| {
            format!(
                "chips/{}/facts names no ROM layer with a [rom] ELF",
                profile.facts.id
            )
        })?;
        let rom_path = oer_tools_pins_artifacts::artifacts::ensure_with_inputs(
            parent,
            fs,
            root,
            &profile.facts.id,
            &rom.elf,
            inputs,
        )?;
        let rom_elf = inputs.read(fs, &rom_path)?;
        let summaries = match &rom.summaries {
            Some(path) => parse_summaries(&inputs.read_to_string(fs, &root.join(path))?)?,
            None => Vec::new(),
        };
        let contract = match (&profile.facts.memory, &profile.facts.interrupts) {
            (Some(_), Some(_)) => {
                let policy = oer_tools_chip_profile::policy::StackPolicy::load_with_inputs(
                    fs,
                    &root.join(profile.stack_policy()),
                    inputs,
                )?;
                Contract::of(profile, policy.stack_margin_percent()?, link.stage)?
            }
            _ => None,
        };
        let mut image = Self::new(
            elf,
            &[&rom_elf],
            &summaries,
            contract,
            link.taken,
            link.installed,
        )?;
        image.observed_functions = profile.facts.observed_functions.clone();
        Ok(image)
    }

    /// The analysis of `elf` with its `companions` and their `summaries`,
    /// within the [`budget`] of one image analysis.
    fn new(
        elf: Vec<u8>,
        companions: &[&[u8]],
        summaries: &[Summary],
        contract: Option<Contract>,
        taken: &Taken,
        installed: &[crate::roots::InstalledTrap],
    ) -> Result<Self> {
        let mut control = crate::stack::budget::of_image();
        // The image's bytes move into the buffer the DWARF readers share,
        // which copies them once.
        let elf: Arc<[u8]> = Arc::from(elf);
        let facts = ImageFacts::new(&elf, &[], &mut control)?;
        // The image's own set, read where it was opened: an image that
        // declares none is refused before anything is decoded.
        oer_tools_image_stack::set::of_image(&facts)?;
        let not_decoded = oer_tools_image_stack::set::not_decoded(facts.declared());
        let companions = companions
            .iter()
            .map(|companion| ImageFacts::new(companion, &[], &mut control))
            .collect::<oer_tools_analysis_riscv_model::Result<Vec<_>>>()?;
        let companions: Vec<&ImageFacts<'_>> = companions.iter().collect();
        let (dwarf, mut types) = read_debug(&elf, &mut control)?;
        let mut preliminary = BTreeMap::new();
        // The declared roots, checked against the image before any bound
        // rests on them.
        let mut installed_traps = Vec::new();
        let roots = match &contract {
            Some(contract) => {
                let interrupts = &contract.interrupts;
                let vector_table = match contract.stage {
                    Stage::Runtime => Some((
                        interrupts.vector_table_symbol.as_str(),
                        u32::try_from(interrupts.harts.len())?
                            .checked_mul(interrupts.vector_table_hart_slots)
                            .ok_or("the vector tables' words overflow")?,
                    )),
                    Stage::Bootstrap => None,
                };
                let holders: Vec<&str> = installed
                    .iter()
                    .filter_map(|trap| trap.holder.as_deref())
                    .collect();
                let view = crate::roots::View::of(
                    &oer_tools_analysis_elf::Executable::read(&elf)?,
                    vector_table,
                    &holders,
                )?;
                installed_traps = crate::roots::check_installed(&view, installed)?;
                crate::roots::check(
                    &view,
                    &contract.roots,
                    &contract.bounds,
                    interrupts.vector_table_hart_slots,
                )?
            }
            None => crate::roots::Checks::default(),
        };
        let traps = if let Some(contract) = &contract {
            let interrupts = &contract.interrupts;
            // The runtime's trap semantics are proven from its exception
            // entry; the bootstrap's trap is a root, its semantics not.
            let entry = match contract.stage {
                Stage::Runtime => roots.address(RootKind::ExceptionEntry),
                Stage::Bootstrap => None,
            };
            let mut entries = Vec::new();
            for &hart in &interrupts.harts {
                control.checkpoint(1)?;
                entries.push((hart, entry));
            }
            let unknown = analyze(&facts, &companions, summaries, &dwarf, &mut control)?;
            for (&address, function) in &unknown.functions {
                if function.limit_events != [0; 2] {
                    preliminary.insert(address, function.limit_events);
                }
            }
            oer_tools_image_stack::prove_traps(&facts, &unknown, &entries, &dwarf, &mut control)?
        } else {
            oer_tools_image_stack::TrapFact {
                failure: Some(oer_tools_image_stack::TrapFailure::Entry {
                    hart: None,
                    entry: None,
                }),
                ..Default::default()
            }
        };
        let analysis = oer_tools_image_stack::analyze_with_traps(
            &facts,
            &companions,
            summaries,
            &dwarf,
            traps.semantics,
            &mut control,
        )?;
        let mut functions = Vec::new();
        let mut names = Names::default();
        for function in facts.functions() {
            control.checkpoint(1)?;
            functions.push(function.clone());
            for name in &function.names {
                names.add(function.address, oer_tools_analysis_elf::demangle(name));
            }
        }
        // The typed locations the resolutions can ask for, which only the
        // instruction pass names.
        {
            let queries = location_queries(&facts, &mut control)?;
            read_locations(&mut types, &queries, &mut control)?;
        }
        let oer_tools_image_stack::ImageResolutions {
            mut resolutions,
            waker_vtable,
        } = image_resolutions(&facts, &analysis, &dwarf, &types, &mut control)?;
        // The compiler's classes, beside today's facts; each refusal of
        // theirs is a hole of its own (`tasks/628`). What the pipeline
        // declares, checked above, the census does not ask of the classes.
        let declared = roots
            .roots
            .iter()
            .map(|root| root.address)
            .chain(roots.bounds.iter().map(|&(_, address)| address))
            .chain(installed_traps.iter().map(|trap| trap.entry))
            .collect();
        // The vector table the pipeline generates: every word an entry the
        // hardware enters, each hart's of the chip, whether this image uses
        // the hart or not.
        let mut holders = Vec::new();
        if let Some(contract) = &contract
            && contract.stage == Stage::Runtime
            && let Some(table) = oer_tools_analysis_elf::Executable::read(&elf)?
                .symbol(&contract.interrupts.vector_table_symbol)
        {
            let start = Address::of_field("vector table address", table.address)?;
            let end = start
                .checked_add(Offset::of_field("vector table size", table.size)?)
                .unwrap_or(Address::new(u32::MAX));
            holders.push((start, end));
        }
        holders.extend(installed_traps.iter().filter_map(|trap| trap.holder));
        let (view, sizes) =
            oer_tools_image_stack::classes::view(&facts, &analysis, declared, holders);
        let mut bodiless = BTreeMap::new();
        for callee in &taken.bodiless {
            if taken.prebuilt.missing.contains(&callee.symbol) {
                *bodiless.entry(callee.kind).or_insert(0) += 1;
            }
        }
        resolutions.extend(oer_tools_image_stack::classes::resolutions(
            &view,
            &sizes,
            taken,
            &waker_vtable.into_iter().flatten().collect(),
        ));
        // A compiler's jump tables, placed by their structure; a table that
        // fails it refuses every bound.
        resolutions.extend(oer_tools_image_stack::jump_tables::resolutions(
            &oer_tools_image_stack::jump_tables::view(&facts, &mut control)?,
            &analysis,
        ));
        for trap in &installed_traps {
            resolutions.add_installed_entry(trap.entry);
        }
        drop(types);
        let stack_sizes = stack_sizes(&facts, &mut control)?;
        drop(companions);
        drop(facts);
        let mut image = Self {
            not_decoded,
            traps,
            elf,
            analysis,
            functions,
            stack_sizes,
            names,
            dwarf,
            resolutions: Resolutions::new(),
            waker_functions: waker_vtable.into_iter().flatten().collect(),
            contract,
            roots,
            bodiless,
            resources: Box::new(budget::resources(0, Default::default())),
            observed_functions: Vec::new(),
        };
        let mut limited = oer_tools_analysis_riscv_model::AnalysisLimited::default();
        for (&address, function) in &image.analysis.functions {
            let first = preliminary.remove(&address).unwrap_or_default();
            let limits = oer_tools_analysis_riscv_model::FunctionLimits::value_events([
                first[0] + function.limit_events[0],
                first[1] + function.limit_events[1],
            ]);
            limited.function(&limits);
        }
        image.resources = Box::new(budget::resources(control.spent(), limited));
        image.resolutions = resolutions;
        Ok(image)
    }

    /// The image's function that carries the symbol `name`.
    pub fn symbol(&self, name: &str) -> Option<Address<Space>> {
        self.functions
            .iter()
            .find(|function| function.names.iter().any(|candidate| candidate == name))
            .map(|function| function.address)
    }

    /// The image's functions whose demangled name is `path`.
    pub fn address_of(&self, path: &str) -> Vec<Address<Space>> {
        self.names.addresses(|name| name == path).collect()
    }

    /// The name of the function (of the image or a companion) that holds
    /// `address`.
    /// An unresolved site's label: the function and offset that hold it,
    /// and its source line where the DWARF has one.
    pub(crate) fn site_at(
        &self,
        lines: &oer_tools_image_stack::Lines,
        address: Address<Space>,
    ) -> Result<String> {
        let function = self.function_at(address);
        Ok(match lines.source_line(address)? {
            Some(line) => format!("{function} ({line})"),
            None => function,
        })
    }

    pub(crate) fn function_at(&self, address: Address<Space>) -> String {
        match self.containing(address) {
            Some((name, 0)) => name,
            Some((name, offset)) => format!("{name}+{offset:#x}"),
            None => format!("{address:#010x}"),
        }
    }

    /// The name of the function (of the image or a companion) that holds
    /// `address`, and the address's offset in it.
    pub(crate) fn containing(&self, address: Address<Space>) -> Option<(String, u32)> {
        let (&start, facts) = self.analysis.functions.range(..=address).next_back()?;
        let offset = address.checked_sub(start)?;
        if offset >= facts.function.size {
            return None;
        }
        let name = self
            .names
            .label(start)
            .map(str::to_owned)
            .unwrap_or_else(|| oer_tools_analysis_elf::demangle(&facts.function.label()));
        Some((name, offset.get()))
    }

    /// The linked bounds of `storage`, or `None` when the image links
    /// none of its symbols.
    pub fn storage(
        &self,
        storage: Storage<'_>,
    ) -> Result<Option<oer_tools_analysis_elf::StorageBounds>> {
        let file = oer_tools_analysis_elf::Executable::read(&self.elf)?;
        let bounds = match storage {
            Storage::Symbol(name) => oer_tools_analysis_elf::StorageBounds::symbol(&file, name)?,
            Storage::Range { bottom, top } => {
                oer_tools_analysis_elf::StorageBounds::range(&file, bottom, top)?
            }
        };
        Ok(bounds
            .map(oer_tools_analysis_elf::StorageBounds::nonempty)
            .transpose()?)
    }
}

/// The frame coverage and task stack bounds of one image.
#[derive(Debug)]
pub struct StackAudit {
    pub expression_limited_functions: usize,
    pub traps: oer_tools_image_stack::TrapFact,
    pub coverage: Coverage,
    pub stacks: Vec<StackBound>,
    /// What the image's analysis used of its [`budget`].
    pub resources: Box<oer_tools_analysis_riscv_model::AnalysisResources>,
    /// Independent task roots, reported without changing the stack gate.
    pub task_bounds: Vec<Bound>,
    /// The boot identity from the image's chip contract, absent without a contract.
    pub(crate) boot_hart: Option<u32>,
    /// Where the task stack's size came from, when the image's link says.
    pub size_sources: BTreeMap<u32, crate::linker::task_stack::SizeSource>,
    /// The verified jump into stage two that ends the bootstrap stack's path.
    pub handoff: Option<handoff::Handoff>,
    /// The declared roots and bounds, as the image holds them.
    pub roots: crate::roots::Checks,
    /// The calls without a body anywhere, by kind ([`Image::bodiless`]).
    pub bodiless: BTreeMap<oer_tools_image_stack::taken::BodilessKind, usize>,
    /// The compiler facts' refusals: the image's, its functions', its
    /// sites', each with what it names.
    pub refusals: Vec<String>,
}

/// One stack's budget and its root's bound.
#[derive(Debug)]
pub struct StackBound {
    pub name: String,
    pub hart: Option<u32>,
    pub root: String,
    /// The storage symbol, or the bottom and top symbols.
    pub storage: String,
    pub minimum_free_bytes: Offset,
    /// The stack's bytes and its root's bound.
    pub linked: (Offset, Bound),
    /// The deepest path, root first: each function's frame and name.
    pub path: Vec<(Offset, String)>,
    /// Each unresolved site (or function) the root reaches: its reason, its
    /// address and the function that holds it.
    pub unresolved: Vec<(Reason, oer_tools_image_stack::Place, String)>,
}

impl StackAudit {
    /// The record's part of what the roots of `stack` reach of the
    /// observed functions.
    pub(crate) fn reachability(
        &self,
        image: &Image,
        policy: &StackPolicy,
        stack: oer_tools_image_report::StackReport,
    ) -> Result<oer_tools_image_report::Part> {
        let report = reachability::Report::new(image, policy);
        let roots = self
            .roots(policy)
            .into_iter()
            .map(|(label, bound)| report.root(&label, bound))
            .collect::<Result<Vec<_>>>()?;
        Ok(report.part(stack, roots, Vec::new()))
    }

    /// Each root's report label and bound: the linked stacks, then the
    /// independent task roots.
    pub(crate) fn roots(&self, _policy: &StackPolicy) -> Vec<(String, &Bound)> {
        let mut roots = Vec::new();
        for stack in &self.stacks {
            let label = stack
                .hart
                .map_or_else(|| "bootstrap".into(), |hart| format!("CPU{hart}"));
            roots.push((label, &stack.linked.1));
        }
        for (index, bound) in self.task_bounds.iter().enumerate() {
            roots.push((format!("T{index}"), bound));
        }
        roots
    }
    /// The audit of `stacks` of `image` under `policy`, whose coverage
    /// reviews are in `fs`.
    pub(crate) fn of(
        fs: &dyn oer_tools_os_durable::FileSystem,
        image: &Image,
        policy: &StackPolicy,
        stacks: &[oer_tools_chip_profile::policy::StackRoot<'_>],
    ) -> Result<Self> {
        let coverage = CoveragePolicy::load(fs, policy.stacks()?.coverage_policy)?
            .coverage(&image.functions, &image.stack_sizes)?;
        // The lines the unresolved sites' labels ask for, from a reader of
        // this audit's own.
        let lines = oer_tools_image_stack::Lines::of(&image.elf)?;
        let (bounds, task_bounds) = {
            let mut bounds = Vec::new();
            let mut ranges: Vec<(u64, u64, &str)> = Vec::new();
            let mut harts = BTreeSet::new();
            for root in stacks {
                if let Some(hart) = root.hart
                    && !harts.insert(hart)
                {
                    return Err(format!("duplicate task root for hart {hart}").into());
                }
                let name = &root.name;
                let storage = match root.storage {
                    Storage::Symbol(symbol) => format!("`{symbol}`"),
                    Storage::Range { bottom, top } => format!("`{bottom}`..`{top}`"),
                };
                let Some(storage_bounds) = image.storage(root.storage)? else {
                    return Err(format!("the image links no {name} ({storage})").into());
                };
                for &(start, end, previous) in &ranges {
                    if storage_bounds.start < end && start < storage_bounds.end {
                        return Err(format!("{name} overlaps {previous}").into());
                    }
                }
                ranges.push((storage_bounds.start, storage_bounds.end, name));
                let root_address = image.symbol(root.root).ok_or_else(|| {
                    format!(
                        "the image has no `{}`, the root the policy names for its {name}",
                        root.root
                    )
                })?;
                let walked = image
                    .analysis
                    .bound_with(root_address, &image.resolutions)?;
                let path = walked
                    .path
                    .iter()
                    .map(|&(function, frame)| (frame, image.function_at(function)))
                    .collect();
                let mut unresolved = walked
                    .unresolved
                    .iter()
                    .map(|&(place, reason)| {
                        let name = match place.address() {
                            Some(site) => image.site_at(&lines, site)?,
                            None => "the image".to_owned(),
                        };
                        Ok((reason, place, name))
                    })
                    .collect::<Result<Vec<_>>>()?;
                unresolved.sort();
                bounds.push(StackBound {
                    name: name.clone(),
                    hart: root.hart,
                    root: root.root.to_owned(),
                    storage,
                    minimum_free_bytes: Offset::new(root.minimum_free_bytes),
                    // The linked file's number, one step inside: the
                    // storage's extent.
                    linked: (
                        Offset::of_field("stack storage", storage_bounds.capacity)?,
                        walked,
                    ),
                    path,
                    unresolved,
                });
            }
            let mut task_bounds = Vec::new();
            if stacks.iter().any(|root| root.hart.is_some()) {
                for &address in image.resolutions.task_roots() {
                    task_bounds.push(image.analysis.bound_with(address, &image.resolutions)?);
                }
            }
            (bounds, task_bounds)
        };
        Ok(Self {
            expression_limited_functions: image.analysis.expression_limited_functions(),
            roots: image.roots.clone(),
            bodiless: image.bodiless.clone(),
            refusals: image
                .resolutions
                .refusals()
                .map(|refused| format!("{} {}: {}", refused.at, refused.reason, refused.detail))
                .collect(),
            traps: image.traps.clone(),
            coverage,
            stacks: bounds,
            resources: image.resources.clone(),
            task_bounds,
            boot_hart: image
                .contract
                .as_ref()
                .map(|contract| contract.interrupts.boot_hart),
            size_sources: BTreeMap::new(),
            handoff: None,
        })
    }

    /// The gate: full frame coverage, and each linked stack's bound, or the
    /// part a `partial + ?` bound proves, within its storage less its
    /// minimum free bytes, on no assumption the gate does not admit. Returns
    /// a warning for each bound left `partial + ?` or conditional.
    pub fn check(&self) -> Result<Vec<String>> {
        if !self.coverage.unreviewed.is_empty() {
            return Err(format!(
                "linked functions without a compiler frame record need exactly one coverage \
                 review:\n  {}",
                self.coverage.unreviewed.join("\n  ")
            )
            .into());
        }
        let mut warnings = Vec::new();
        for stack in &self.stacks {
            let (capacity, bound) = &stack.linked;
            // A proven frameless root needs no byte: its stack is exactly the
            // reserve it keeps free.
            let budget = capacity
                .checked_sub(stack.minimum_free_bytes)
                .filter(|budget| *budget != Offset::new(0) || bound.bytes == Some(Offset::new(0)))
                .ok_or_else(|| {
                    format!(
                        "the {} has {} bytes ({}) and cannot keep {} bytes free",
                        stack.name,
                        capacity.get(),
                        stack.storage,
                        stack.minimum_free_bytes.get()
                    )
                })?;
            if let Some(assumption) = bound
                .assumptions
                .iter()
                .find(|assumption| !ADMITTED.contains(assumption))
            {
                return Err(format!(
                    "the {}'s bound assumes {assumption}, which the gate does not admit",
                    stack.name
                )
                .into());
            }
            for assumption in &bound.assumptions {
                warnings.push(format!(
                    "the {}'s bound is conditional on {assumption}",
                    stack.name
                ));
            }
            let (bytes, shown) = match bound.bytes {
                Some(bytes) => (bytes, bytes.get().to_string()),
                None => (bound.partial, format!("{} + ?", bound.partial.get())),
            };
            if bytes > budget {
                return Err(format!(
                    "the {} needs {shown} bytes from `{}`, more than its {}-byte budget \
                     ({} bytes of {} less {} bytes free):\n{}",
                    stack.name,
                    stack.root,
                    budget.get(),
                    capacity.get(),
                    stack.storage,
                    stack.minimum_free_bytes.get(),
                    stack.render()
                )
                .into());
            }
            if bound.bytes.is_none() {
                warnings.push(format!(
                    "the {} is {shown} bytes from `{}`: its {} unresolved sites are in the report",
                    stack.name,
                    stack.root,
                    stack.unresolved.len()
                ));
            }
        }
        Ok(warnings)
    }

    /// The coverage and each stack's bound, budget, headroom, deepest path
    /// and unresolved sites.
    pub fn render(&self) -> String {
        self.record().render()
    }

    /// The task stacks as the image's record holds them.
    pub fn record(&self) -> oer_tools_image_report::stack::TaskStacks {
        use oer_tools_image_report::stack;
        let coverage = &self.coverage;
        let mut resources = (*self.resources).clone();
        if self.expression_limited_functions != 0 {
            resources
                .limited
                .result(oer_tools_analysis_riscv_model::LimitReason::LocalBudget(
                    oer_tools_analysis_riscv_model::LocalBudgetScope::FunctionExpressions,
                ));
        }
        stack::TaskStacks {
            analysis_resources: budget::resources_json(&resources),
            expression_limited_functions: self.expression_limited_functions,
            traps: self.traps.to_string(),
            declared_roots: self
                .roots
                .roots
                .iter()
                .map(|root| stack::DeclaredRoot {
                    address: root.address.get(),
                    kind: format!("{:?}", root.kind),
                    symbol: root.symbol.clone(),
                })
                .collect(),
            layout_bounds: self
                .roots
                .bounds
                .iter()
                .map(|(symbol, address)| stack::LayoutBound {
                    symbol: symbol.clone(),
                    address: address.get(),
                })
                .collect(),
            bodiless: self
                .bodiless
                .iter()
                .map(|(kind, count)| stack::Bodiless {
                    kind: format!("{kind:?}"),
                    count: *count,
                })
                .collect(),
            refusals: self.refusals.clone(),
            coverage: stack::Coverage {
                functions: coverage.functions,
                measured: coverage.measured,
                reviewed: coverage
                    .reviewed
                    .iter()
                    .map(|(address, name, category)| stack::Reviewed {
                        address: *address,
                        name: name.clone(),
                        category: format!("{category:?}"),
                    })
                    .collect(),
                unreviewed: coverage.unreviewed.clone(),
            },
            stacks: self.stacks.iter().map(StackBound::record).collect(),
            handoff: self.handoff.as_ref().map(|handoff| stack::Handoff {
                symbol: handoff.symbol.clone(),
                entry: handoff.entry.get(),
                sites: handoff
                    .sites
                    .iter()
                    .map(|(site, function)| stack::HandoffSite {
                        site: (*site).get(),
                        function: function.clone(),
                    })
                    .collect(),
            }),
            allocations: self
                .stacks
                .iter()
                .filter_map(|stack| {
                    let source = self.size_sources.get(&stack.hart?)?;
                    Some(stack::Allocated {
                        stack: stack.name.clone(),
                        bytes: u64::from(stack.linked.0.get()),
                        source: source.to_string(),
                    })
                })
                .collect(),
        }
    }
}

impl StackBound {
    /// The bound's state: `proven`, `conditional (…)` or `partial`.
    pub fn state(&self) -> String {
        let bound = &self.linked.1;
        bound_state(bound.bytes, &bound.assumptions, false)
    }

    /// This stack's section of the report.
    pub fn render(&self) -> String {
        self.record().render()
    }

    /// The stack as the image's record holds it.
    pub fn record(&self) -> oer_tools_image_report::stack::TaskStack {
        use oer_tools_image_report::stack;
        let (capacity, bound) = &self.linked;
        stack::TaskStack {
            name: self.name.clone(),
            root: self.root.clone(),
            storage: self.storage.clone(),
            capacity: u64::from(capacity.get()),
            minimum_free_bytes: u64::from(self.minimum_free_bytes.get()),
            depth: match bound.bytes {
                Some(bytes) => stack::Depth::Bound(u64::from(bytes.get())),
                None => stack::Depth::Partial(u64::from(bound.partial.get())),
            },
            assumptions: bound
                .assumptions
                .iter()
                .map(|assumption| stack::Assumption {
                    name: assumption.name().to_owned(),
                    description: assumption.to_string(),
                })
                .collect(),
            path: self
                .path
                .iter()
                .map(|(frame, function)| stack::PathStep {
                    frame: u64::from(frame.get()),
                    function: function.clone(),
                })
                .collect(),
            unresolved: self
                .unresolved
                .iter()
                .map(|(reason, place, function)| stack::Unresolved {
                    reason: reason.to_string(),
                    site: place.address().map(Address::get),
                    function: function.clone(),
                    needs: reason.needs().to_owned(),
                })
                .collect(),
            reasons: bound
                .reasons()
                .iter()
                .map(|(reason, count)| stack::ReasonCount {
                    reason: reason.to_string(),
                    count: *count,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
