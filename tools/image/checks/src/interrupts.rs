//! The interrupt gate checks code placement and each hart's worst-case stack,
//! bounded from the image's machine code, its interrupt table and the chip's
//! ROM ELF (`oer-tools-image-stack`). The bound must leave the platform's
//! margin below the usable interrupt stack. Diagnostic images report placement
//! violations and unresolved bounds; handler entries and panic safety are
//! mandatory under either policy.

use oer_portable_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use oer_tools_image_stack::{
    Analysis, Class, Dwarf, Field, HartStack, Stacks, TableEntry, TableLayout, TaskLayout, Vector,
    interrupt_entry, interrupt_table, level_task_table, parse_summaries, trap_entry, vector_table,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

use crate::stack::{ADMITTED, Image, contract::Contract};
use oer_tools_analysis_riscv_program::facts::ImageFacts;

mod placement;
pub use placement::InterruptPlacement;

use oer_tools_image_report::interrupts as recorded;
mod classes;
pub use classes::{Breach, CachedData, Finding};
pub(crate) mod code;
pub use code::CodePlacement;
pub(crate) mod allocation;
/// The synthetic analyses of the unit tests and of `test_support`.
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixture;
mod guard;
pub use allocation::LinkedStack;

/// The interrupt stacks' report in an image build's output directory.
pub const INTERRUPT_REPORT: &str = "interrupt-stack.txt";
/// The interrupt placement's report, which a refusal names.
pub const INTERRUPT_PLACEMENT_REPORT: &str = "interrupt-placement.txt";

/// Each hart's interrupt stack of the runtime ELF `elf`.
pub struct InterruptStacks {
    pub resources: Box<oer_tools_analysis_riscv_model::AnalysisResources>,
    /// Each hart's actual linked storage.
    pub allocations: BTreeMap<u32, LinkedStack>,
    pub expression_limited_functions: usize,
    pub traps: oer_tools_image_stack::TrapFact,
    pub harts: Vec<HartStack>,
    /// The ROM summaries the image's analysis applied: those of the ROM
    /// functions it reaches.
    pub summaries: BTreeSet<String>,
    /// Each table entry's vector-slot symbol and the functions it calls
    /// itself (the handler, unless inlined into it).
    pub handlers: Vec<(Address<Space>, Vec<Address<Space>>)>,
    /// Function and unresolved-site names by address, for the report.
    names: BTreeMap<Address<Space>, String>,
    /// The refusals of the image itself (a crate of the link without its
    /// compiler facts, a forged form), with what each names: reported at
    /// address 0, which names no site.
    image_refusals: Vec<(oer_tools_image_stack::Reason, String)>,
    /// Own function frames, read from the analysis rather than a bound's
    /// critical path: a shorter path can still contain the largest frame.
    pub frames: BTreeMap<Address<Space>, Option<Offset>>,
    /// Copies of a CLIC level or route writer outside the functions it may
    /// run inside (the contract's `level-writers`), or a writer of which the
    /// DWARF shows no copy: where a source may take a level other than its
    /// table entry's. Empty when the table levels are checked.
    pub level_writers: Vec<String>,
    /// What the interrupt handlers' code does that interrupt context should
    /// not, over what is resolved.
    pub handler_code: HandlerCode,
    /// Strict executor/handler paths and P2 task paths, separated by facts.
    pub code_placement: CodePlacement,
    /// Compiler panic entries, the platform handler, the optional image hook
    /// and all their resolved callees. This path must survive cache loss even
    /// when the image has no interrupt that deliberately panics.
    pub panic_code: HandlerCode,
    /// Static references into cached data of the code that must not depend
    /// on the cache: each hardware level's strict code, the exception
    /// entry's, and the panic entry's and hook's reach. By function,
    /// instruction site and referenced address; compiler-created constants
    /// count just like named state or tables. The image linker moves what
    /// they reach into SRAM, and any left fails every policy.
    pub terminal_data: Vec<Reference>,
    /// The chip's address map and interrupt contract the bounds are held to.
    pub contract: Contract,
    /// The image's interrupt table, with each entry's class.
    pub table: Vec<TableEntry>,
    /// Entries whose class may not sit where they do: fail every policy.
    pub misplaced: Vec<String>,
    /// What the code of hardware levels does that the hardware class
    /// forbids.
    pub hardware: Vec<Finding>,
    /// Cached data the strict code of each level references: reported, not
    /// gated.
    pub strict_data: Vec<CachedData>,
}

/// What the code every interrupt level reaches (its handlers and what they
/// call, over what is resolved; the exception's panic path apart) does that
/// interrupt context should not. A hole may hide more; what is listed is
/// there.
#[derive(Debug, Default)]
pub struct HandlerCode {
    /// Floating-point instructions and floating-point CSR accesses, by
    /// function and site: the handlers run with `mstatus.FS` off, so each
    /// raises an illegal-instruction exception.
    pub float: Vec<(Address<Space>, Address<Space>)>,
    /// Calls into the panic machinery (`core::panicking`), by caller and
    /// callee: an interrupt that can panic.
    pub panics: Vec<(Address<Space>, Address<Space>)>,
    /// Functions in a cached region (flash or PSRAM): code that cannot run
    /// while the cache is off.
    pub cached: Vec<Address<Space>>,
}

/// The interrupt gate's policy for code placement and stack bounds, apart
/// from the analysis, which always reports all it can.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Required {
    /// Enforce strict/P2 code placement and require every hart's bound to be proven.
    Product,
    /// Report strict/P2 code placement violations; a hart may be `partial + ?`
    /// with its holes named, as long as its proven part fits. Handler entries
    /// and panic paths retain the product requirements.
    Diagnostic,
}

impl InterruptStacks {
    /// Every site that leaves `core`'s interrupt-stack bound open, one line
    /// each: the level, the reason, the address, the function and offset that
    /// hold it, and its source line where the DWARF has one.
    pub fn open_sites(&self, core: u32) -> Vec<String> {
        let mut sites = Vec::new();
        for hart in self.harts.iter().filter(|hart| hart.core == core) {
            for level in hart.levels.iter().chain([&hart.exception]) {
                let label = if level.level == 0 {
                    "exception".to_owned()
                } else {
                    format!("level {}", level.level)
                };
                for &(place, reason) in &level.bound.unresolved {
                    let Some(site) = place.address() else {
                        // A refusal of the image: named by what it refuses.
                        sites.extend(
                            self.image_refusals
                                .iter()
                                .filter(|(refused, _)| *refused == reason)
                                .map(|(_, detail)| format!("{label}: {reason}: {detail}")),
                        );
                        continue;
                    };
                    let name = self
                        .names
                        .get(&site)
                        .cloned()
                        .unwrap_or_else(|| format!("{site:#010x}"));
                    sites.push(format!("{label}: {reason} at {site:#010x} in {name}"));
                }
            }
        }
        sites
    }

    /// Check handler entries, panic safety, code placement and stack bounds.
    /// Under [`Required::Diagnostic`], report strict/P2 placement violations
    /// and partial bounds as warnings; each hart's proven part must still fit
    /// the usable interrupt stack with the margin.
    pub fn check(&self, required: Required) -> Result<Vec<String>> {
        if !self.terminal_data.is_empty() {
            let mut text = format!(
                "the strict code of hardware handlers and of the terminal path references \
                 cached data ({} references):",
                self.terminal_data.len()
            );
            for (function, site, target) in &self.terminal_data {
                let _ = write!(
                    text,
                    "\n  {} at {site:#010x} references {target:#010x}",
                    self.name(*function)
                );
            }
            return Err(text.into());
        }
        if let Some(function) = self.panic_code.cached.first() {
            return Err(format!(
                "the panic path runs {} from cached memory:\n{}",
                self.name(*function),
                self.render()
            )
            .into());
        }
        let in_sram = |address: Address<Space>| {
            self.contract
                .memory
                .sram
                .contains_range(u64::from(address.get()), u64::from(address.get()) + 4)
        };
        // A floating-point instruction in a handler traps: the handlers run
        // with the FPU off.
        if let Some((function, site)) = self.handler_code.float.first() {
            return Err(format!(
                "interrupt context runs floating point at {site:#010x} in {}, with the FPU off",
                self.name(*function)
            )
            .into());
        }
        // The sum over levels needs each source at its table level.
        if !self.level_writers.is_empty() {
            return Err(format!(
                "the table levels are not checked: {}",
                self.level_writers.join("; ")
            )
            .into());
        }
        if !self.misplaced.is_empty() {
            return Err(format!(
                "the interrupt table places a class where it may not sit: {}",
                self.misplaced.join("; ")
            )
            .into());
        }
        for (slot, calls) in &self.handlers {
            if let Some(outside) = std::iter::once(slot)
                .chain(calls)
                .find(|address| !in_sram(**address))
            {
                return Err(format!(
                    "the interrupt handler `{}` runs {} from outside SRAM",
                    self.name(*slot),
                    self.name(*outside)
                )
                .into());
            }
        }
        let mut warnings = Vec::new();
        if let Some(first) = self.hardware.first() {
            match required {
                Required::Product => {
                    return Err(format!(
                        "hardware code of {} {} in {} at {:#010x}:\n{}",
                        first.subject,
                        first.breach,
                        self.name(first.function),
                        first.site,
                        self.render()
                    )
                    .into());
                }
                Required::Diagnostic => {
                    let subjects: BTreeSet<&str> = self
                        .hardware
                        .iter()
                        .map(|finding| finding.subject.as_str())
                        .collect();
                    for subject in subjects {
                        let count = self
                            .hardware
                            .iter()
                            .filter(|finding| finding.subject == subject)
                            .count();
                        warnings.push(format!(
                            "{subject}: {count} breaches of the hardware class (diagnostic \
                             image, reported only); see {INTERRUPT_REPORT}"
                        ));
                    }
                }
            }
        }
        for context in &self.code_placement.contexts {
            use code::Location::{Flash, Other, Psram};
            for (addresses, role, subject, region, locations) in [
                (
                    &context.strict,
                    "strict",
                    "interrupt handler",
                    "cached memory",
                    &[Psram, Flash][..],
                ),
                (
                    &context.strict,
                    "strict",
                    "interrupt handler",
                    "outside SRAM/ROM",
                    &[Other][..],
                ),
                (
                    &context.tasks,
                    "executor task",
                    "executor task",
                    "cached flash",
                    &[Flash][..],
                ),
                (
                    &context.tasks,
                    "executor task",
                    "executor task",
                    "outside SRAM/ROM/PSRAM",
                    &[Other][..],
                ),
            ] {
                let functions: Vec<_> = addresses
                    .iter()
                    .filter_map(|address| {
                        self.code_placement
                            .functions
                            .get(address)
                            .map(|function| (address, function))
                    })
                    .filter(|(_, function)| locations.contains(&function.location))
                    .collect();
                let Some((first, _)) = functions.first() else {
                    continue;
                };
                match required {
                    Required::Product => {
                        return Err(format!(
                            "{subject} code runs {} from {region}, reached from {context}:\n{}",
                            self.name(**first),
                            self.render()
                        )
                        .into());
                    }
                    Required::Diagnostic => {
                        let bytes: u64 = functions
                            .iter()
                            .map(|(_, function)| u64::from(function.size.get()))
                            .sum();
                        let preposition = if region.starts_with("outside") {
                            ""
                        } else {
                            "in "
                        };
                        warnings.push(format!(
                            "{context}: {} {role} functions, {bytes} bytes {preposition}{region} \
                             (diagnostic image, reported only); see {INTERRUPT_PLACEMENT_REPORT}",
                            functions.len()
                        ));
                    }
                }
            }
        }
        for hart in &self.harts {
            // The sum over levels holds only where nothing lowers the level.
            let drops = hart.level_drops();
            if !drops.is_empty() {
                match required {
                    Required::Product => {
                        return Err(format!(
                            "hart {}'s interrupt stack is conditional: its handlers can lower \
                             the interrupt level, so one level may nest in itself:\n{}",
                            hart.core,
                            self.render()
                        )
                        .into());
                    }
                    Required::Diagnostic => warnings.push(format!(
                        "hart {}'s interrupt stack is conditional on the nesting rule, which {} \
                         sites may break: they are in the report",
                        hart.core,
                        drops.len()
                    )),
                }
            }
            let assumptions = hart.assumptions();
            if let Some(assumption) = assumptions
                .iter()
                .find(|assumption| !ADMITTED.contains(assumption))
            {
                return Err(format!(
                    "hart {}'s interrupt stack assumes {assumption}, which the gate does not \
                     admit:\n{}",
                    hart.core,
                    self.render()
                )
                .into());
            }
            for assumption in &assumptions {
                warnings.push(format!(
                    "hart {}'s interrupt stack is conditional on {assumption}",
                    hart.core
                ));
            }
            let bytes = match (hart.bytes, required) {
                (Some(bytes), _) => bytes,
                (None, Required::Product) => {
                    return Err(format!(
                        "hart {}'s interrupt stack has no bound:\n{}",
                        hart.core,
                        self.render()
                    )
                    .into());
                }
                (None, Required::Diagnostic) => {
                    warnings.push(format!(
                        "hart {}'s interrupt stack is {} + ? bytes: its holes are in the report",
                        hart.core,
                        hart.partial.get()
                    ));
                    hart.partial
                }
            };
            let percent = self.contract.irq_margin_percent;
            let usable = self.usable_bytes(hart.core)?;
            if self.contract.irq_stack_with_margin(bytes)? > u64::from(usable.get()) {
                return Err(format!(
                    "hart {}'s interrupt stack needs {} bytes and a {}% margin, more than \
                     its usable {} bytes:\n{}",
                    hart.core,
                    bytes.get(),
                    percent,
                    usable.get(),
                    self.render()
                )
                .into());
            }
            if let Some(problem) = self.guard_problem(hart) {
                warnings.push(format!(
                    "{problem} (reported only):\n{}",
                    self.render_guards()
                ));
            }
        }
        Ok(warnings)
    }

    /// Each table entry's class, the breaches of the hardware class and the
    /// panic sites of strict code, as the record holds them.
    fn classes(&self) -> recorded::Classes {
        recorded::Classes {
            entries: self
                .table
                .iter()
                .filter_map(|entry| {
                    let handler = entry.handler?;
                    Some(recorded::ClassEntry {
                        handler: self.name(handler),
                        entry: entry.to_string(),
                        core: entry.core,
                        level: entry.level,
                        class: entry.class().to_string(),
                    })
                })
                .collect(),
            misplaced: self.misplaced.clone(),
            hardware: self
                .hardware
                .iter()
                .map(|finding| recorded::Breach {
                    subject: finding.subject.clone(),
                    function: self.name(finding.function),
                    site: finding.site.get(),
                    breach: finding.breach.to_string(),
                })
                .collect(),
            strict_data: self
                .strict_data
                .iter()
                .map(|data| recorded::StrictData {
                    subject: data.subject.clone(),
                    references: data.references,
                    writable: data.writable.iter().cloned().collect(),
                    read_only: data.read_only.iter().cloned().collect(),
                })
                .collect(),
            panics: self
                .code_placement
                .contexts
                .iter()
                .map(|context| recorded::ContextPanics {
                    context: context.to_string(),
                    calls: context
                        .panics
                        .iter()
                        .map(|&(caller, callee)| self.call(caller, callee))
                        .collect(),
                })
                .collect(),
        }
    }

    fn call(&self, caller: Address<Space>, callee: Address<Space>) -> recorded::Call {
        recorded::Call {
            caller: self.name(caller),
            callee: self.name(callee),
        }
    }

    /// Whether the level `level` of hart `core` is a `Hardware` context.
    pub(crate) fn hardware_level(&self, core: u32, level: u32) -> bool {
        classes::context_class(&self.table, core, level) == Class::Hardware
    }

    fn name(&self, address: Address<Space>) -> String {
        self.names
            .get(&address)
            .cloned()
            .unwrap_or_else(|| format!("{address:#010x}"))
    }

    /// The record's part: each hart's bound, its levels and their critical
    /// paths, with the strict `code` and the cached `data` of the
    /// placement, and what the image linker placed (`linked`).
    pub fn part(
        &self,
        code: recorded::CodeSummary,
        data: Option<recorded::DataSummary>,
        linked: Option<recorded::Linked>,
    ) -> recorded::InterruptStack {
        let mut resources = (*self.resources).clone();
        if self.expression_limited_functions != 0 {
            resources
                .limited
                .result(oer_tools_analysis_riscv_model::LimitReason::LocalBudget(
                    oer_tools_analysis_riscv_model::LocalBudgetScope::FunctionExpressions,
                ));
        }
        let name = |address: Address<Space>| self.name(address);
        let depth = |bytes: Option<Offset>, partial: Offset| match bytes {
            Some(bytes) => recorded::Depth::Bound(u64::from(bytes.get())),
            None => recorded::Depth::Partial(u64::from(partial.get())),
        };
        let harts = self
            .harts
            .iter()
            .map(|hart| recorded::Hart {
                core: hart.core,
                bound: depth(hart.bytes, hart.partial),
                usable: match self.usable_bytes(hart.core) {
                    Ok(bytes) => recorded::Measured::Bytes(u64::from(bytes.get())),
                    Err(error) => recorded::Measured::Unknown(error.to_string()),
                },
                state: crate::stack::bound_state(
                    hart.bytes,
                    &hart.assumptions(),
                    !hart.level_drops().is_empty(),
                ),
                assumptions: hart
                    .assumptions()
                    .into_iter()
                    .map(|assumption| assumption.to_string())
                    .collect(),
                drops: hart
                    .level_drops()
                    .into_iter()
                    .map(|(site, drop)| (site.get(), drop.to_string()))
                    .collect(),
                levels: hart
                    .levels
                    .iter()
                    .chain([&hart.exception])
                    .map(|level| recorded::Level {
                        label: if level.level == 0 {
                            format!("exception x{}", hart.exception_copies)
                        } else {
                            format!(
                                "level {} ({})",
                                level.level,
                                classes::context_class(&self.table, hart.core, level.level)
                            )
                        },
                        bound: depth(level.bytes, level.partial),
                        frame: u64::from(level.frame.get()),
                        path: level
                            .bound
                            .path
                            .iter()
                            .map(|&(function, frame)| (u64::from(frame.get()), name(function)))
                            .collect(),
                        unresolved: level
                            .bound
                            .unresolved
                            .iter()
                            .map(|(place, reason)| recorded::Unresolved {
                                reason: reason.to_string(),
                                site: place.address().map(Address::get),
                                function: place
                                    .address()
                                    .map_or_else(|| "the image".to_owned(), name),
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        recorded::InterruptStack {
            analysis_resources: crate::stack::budget::resources_json(&resources),
            traps: self.traps.to_string(),
            expression_limited_functions: self.expression_limited_functions,
            allocations: self.allocations(),
            guards: self.guards(),
            level_writers: if self.level_writers.is_empty() {
                recorded::LevelWriters::Checked
            } else {
                recorded::LevelWriters::NotChecked {
                    problems: self.level_writers.clone(),
                }
            },
            classes: self.classes(),
            handler_code: recorded::HandlerCode {
                float: self
                    .handler_code
                    .float
                    .iter()
                    .map(|&(function, site)| (name(function), site.get()))
                    .collect(),
                panics: self
                    .handler_code
                    .panics
                    .iter()
                    .map(|&(caller, callee)| self.call(caller, callee))
                    .collect(),
                cached: self.handler_code.cached.iter().map(|&f| name(f)).collect(),
            },
            code,
            data,
            cached_paths: self.code_placement.paths(name),
            panic_code_cached: self.panic_code.cached.iter().map(|&f| name(f)).collect(),
            terminal_data: self
                .terminal_data
                .iter()
                .map(|&(function, site, target)| recorded::TerminalReference {
                    function: name(function),
                    site: site.get(),
                    target: u64::from(target.get()),
                })
                .collect(),
            harts,
            linked,
        }
    }

    /// The report of the stacks alone (the image linker's, a refusal's
    /// text): their code as the code placement sums it up, no data
    /// measured, nothing linked.
    pub fn render(&self) -> String {
        self.part(
            self.code_placement.summary(|address| self.name(address)),
            None,
            None,
        )
        .render()
    }

    /// The guards' table alone.
    fn render_guards(&self) -> String {
        recorded::render_guards(&self.guards())
    }
}

/// Reuse the stack report's containing-function lookup for unresolved sites,
/// with their source lines, including exception paths; an unmapped address
/// keeps its numeric label.
/// The refusals of the image itself, which have no address, with what
/// each names.
fn image_refusals(
    resolutions: &oer_tools_image_stack::Resolutions,
) -> Vec<(oer_tools_image_stack::Reason, String)> {
    resolutions
        .refusals()
        .filter(|refused| refused.at == oer_tools_image_stack::Place::Image)
        .map(|refused| (refused.reason, refused.detail.clone()))
        .collect()
}

fn report_names(image: &Image, harts: &[HartStack]) -> Result<BTreeMap<Address<Space>, String>> {
    let mut names = image.names.labels();
    let lines = oer_tools_image_stack::Lines::of(&image.elf)?;
    for hart in harts {
        for level in hart.levels.iter().chain([&hart.exception]) {
            for site in level
                .bound
                .unresolved
                .iter()
                .filter_map(|(place, _)| place.address())
            {
                names.insert(site, image.site_at(&lines, site)?);
            }
        }
    }
    Ok(names)
}

/// The names of the reviewed ROM summaries of `profile`'s chip; none for a
/// chip that reviews none.
pub fn rom_summaries(
    root: &Path,
    profile: &oer_tools_chip_profile::Profile,
) -> Result<Vec<String>> {
    let Some(path) = profile
        .facts
        .rom
        .as_ref()
        .and_then(|rom| rom.summaries.as_ref())
    else {
        return Ok(Vec::new());
    };
    let summaries = parse_summaries(&std::fs::read_to_string(root.join(path))?)?;
    Ok(summaries.into_iter().map(|summary| summary.name).collect())
}

/// A core without an interrupt stack takes no interrupt: an entry that routes
/// a source to it would run a handler on a stack nobody bounded. An entry the
/// build left out (no handler) routes nothing, as the router binds only
/// entries with a handler.
fn reject_unstacked_cores(
    table: &[oer_tools_image_stack::TableEntry],
    harts: &[u32],
) -> Result<()> {
    match table
        .iter()
        .find(|entry| entry.handler.is_some() && !harts.contains(&entry.core))
    {
        Some(entry) => Err(format!(
            "the interrupt table binds {entry} (level {}) on core {}, whose interrupt \
             stack the image declares unused or the chip does not have",
            entry.level, entry.core
        )
        .into()),
        None => Ok(()),
    }
}

/// Bound every hart's interrupt stack of the runtime ELF bytes `elf`, with
/// the pinned ROM of the repository at `root`. A hart whose linked stack is
/// empty is one the image's stack policy declares unused, which the image
/// gate proved at build time; it has no stack to bound.
pub fn interrupt_stacks(
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    root: &Path,
    profile: &oer_tools_chip_profile::Profile,
    elf: Vec<u8>,
    taken: &oer_tools_image_stack::taken::Fact,
) -> Result<InterruptStacks> {
    let mut profile = profile.clone();
    if let Some(contract) = profile.facts.interrupts.as_mut() {
        let file = oer_tools_analysis_elf::Executable::read(&elf)?;
        let mut harts = Vec::new();
        for &hart in &contract.harts {
            let bounds = oer_tools_chip_profile::policy::StackBounds::runtime(
                hart,
                oer_chips_family_facts::stacks::Stack::Interrupt,
            );
            let range =
                oer_tools_analysis_elf::StorageBounds::range(&file, &bounds.bottom, &bounds.top)?;
            if range.is_none_or(|range| range.capacity != 0) {
                harts.push(hart);
            }
        }
        contract.harts = harts;
    }
    interrupt_stacks_of(&Image::of_bytes(
        parent,
        fs,
        root,
        &profile,
        elf,
        crate::stack::Link {
            stage: oer_chips_family_facts::generate::Stage::Runtime,
            taken,
            // A probe's bundle names no installed trap here; this reader
            // has no caller that declares one.
            installed: &[],
        },
    )?)
}

/// [`interrupt_stacks`] of an analysed runtime image.
pub fn interrupt_stacks_of(image: &Image) -> Result<InterruptStacks> {
    let Image {
        elf,
        analysis,
        functions,
        names,
        dwarf,
        resolutions,
        waker_functions,
        contract,
        ..
    } = image;
    // The lines this check asks for, from a reader of its own.
    let lines = oer_tools_image_stack::Lines::of(elf)?;
    let contract = contract
        .as_ref()
        .ok_or("the image's chip names no [memory] map or [interrupts] contract")?;
    let interrupts = &contract.interrupts;
    // The contract's numbers, one step inside.
    let field = |(offset, size): (u32, u32)| Field {
        offset: Offset::new(offset),
        size: Offset::new(size),
    };
    let mut control = crate::stack::budget::of_image();
    let facts = ImageFacts::new(elf, &[], &mut control)?;
    let mut table = interrupt_table(
        &facts,
        &interrupts.table_symbol,
        &TableLayout {
            entry: Offset::new(interrupts.table_entry_bytes),
            source: field(interrupts.table_source.into()),
            line: field(interrupts.table_line.into()),
            level: field(interrupts.table_level.into()),
            class: field(interrupts.table_class.into()),
            core: field(interrupts.table_core.into()),
            handler: Offset::new(interrupts.table_handler),
        },
        &mut control,
    )?;
    // The level tasks, a table of their own: each a member of its level,
    // strict as a hardware handler and alone there.
    table.extend(level_task_table(
        &facts,
        &interrupts.task_table_symbol,
        &TaskLayout {
            entry: Offset::new(interrupts.task_entry_bytes),
            line: field(interrupts.task_line.into()),
            level: field(interrupts.task_level.into()),
            core: field(interrupts.task_core.into()),
            handler: Offset::new(interrupts.task_handler),
        },
        &mut control,
    )?);
    reject_unstacked_cores(&table, &interrupts.harts)?;
    // Each hart's table holds `vector_table_hart_slots` words; each entry
    // must also return through the checked exit.
    let slots = interrupts.vector_table_hart_slots.max(1) as usize;
    let mut vectors = Vec::new();
    for (index, entry) in vector_table(&facts, &interrupts.vector_table_symbol, &mut control)?
        .into_iter()
        .enumerate()
    {
        let Some(entry) = entry else {
            continue;
        };
        vectors.push(Vector {
            hart: u32::try_from(index / slots)?,
            line: u32::try_from(index % slots)?,
            entry: interrupt_entry(&facts, entry, &mut control)?,
        });
    }
    let exception = trap_entry(
        &facts,
        image
            .roots
            .address(oer_chips_family_facts::generate::RootKind::ExceptionEntry)
            .ok_or("the runtime holds no declared exception entry")?,
        &mut control,
    )?;
    // The handler a slot calls is a direct call of the slot's own code: a
    // call site no inlined function owns. Calls from a handler inlined into
    // the slot are the handler's.
    let handlers = table
        .iter()
        .filter_map(|entry| entry.handler)
        .map(|slot| {
            let calls = analysis
                .functions
                .get(&slot)
                .map(|facts| {
                    facts
                        .transfers
                        .iter()
                        .filter_map(|transfer| {
                            let target = transfer.target?;
                            let own = lines
                                .inline_chain(transfer.site)
                                .map_or(true, |chain| chain.len() <= 1);
                            own.then_some(target)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (slot, calls)
        })
        .collect();
    let level_writers = level_writers(dwarf, &lines, interrupts)?;

    let inputs = Stacks {
        table: &table,
        cores: &interrupts.harts,
        vectors: &vectors,
        exception,
        exception_copies: oer_tools_image_stack::exception_copies(facts.file())?,
        resolutions,
    };
    let harts = oer_tools_image_stack::interrupt_stacks(analysis, &inputs)?;
    let panic_code = panic_path_code(analysis, names, resolutions, &contract.memory)?;
    let mut code_placement = CodePlacement::of(
        analysis,
        functions,
        &harts,
        &inputs,
        panic_reached(analysis, names, resolutions)?,
        &contract.memory,
    )?;
    let interrupt_code = code_placement.handler_code(analysis, names, &contract.memory);
    let parsed = oer_tools_analysis_elf::Executable::read(elf)?;
    let code_sections: Vec<_> = parsed
        .sections()
        .filter(|section| section.executable)
        .collect();
    let strict_data_of =
        |subject: String, reached: &BTreeSet<Address<Space>>| -> Result<CachedData> {
            let references: Vec<_> = cached_hook_references(
                &parsed,
                functions,
                reached,
                &contract.memory,
                &mut |function| value_accesses(&facts, function),
            )?
            .into_iter()
            .filter(|(_, _, target)| {
                !code_sections
                    .iter()
                    .any(|section| section.contains(u64::from(target.get())))
            })
            .collect();
            Ok(classes::cached_data(subject, &parsed, &references))
        };
    let mut hardware = Vec::new();
    let mut strict_data = Vec::new();
    for context in &mut code_placement.contexts {
        context.panics = handler_code(analysis, &context.strict, names, &contract.memory).panics;
        if context.class.is_none() {
            continue;
        }
        strict_data.push(strict_data_of(context.to_string(), &context.strict)?);
        // A hardware handler's level is strict throughout; an executor's
        // and a level task's up to their polls.
        if !classes::strict_throughout(context.class) {
            continue;
        }
        let resolutions = inputs.resolutions_for(analysis, context.hart, context.level);
        hardware.extend(classes::hardware_code(
            &context.to_string(),
            analysis,
            &context.strict,
            &resolutions,
            waker_functions,
        ));
    }
    let misplaced = classes::misplaced(&table);
    let terminal_data = terminal_data(
        &ImageCode {
            elf: &oer_tools_analysis_elf::Executable::read(elf)?,
            functions,
            analysis,
            names,
            resolutions,
            memory: &contract.memory,
        },
        &code_placement,
        &mut |function| value_accesses(&facts, function),
    )?;
    Ok(InterruptStacks {
        resources: image.resources.clone(),
        allocations: allocation::read(
            &oer_tools_analysis_elf::Executable::read(elf)?,
            interrupts,
            &contract.memory,
        )?,
        expression_limited_functions: analysis.expression_limited_functions(),
        traps: image.traps.clone(),
        names: report_names(image, &harts)?,
        image_refusals: image_refusals(resolutions),
        harts,
        handlers,
        summaries: analysis.summaries.clone(),
        frames: analysis
            .functions
            .iter()
            .map(|(&address, facts)| (address, facts.frame))
            .collect(),
        level_writers,
        handler_code: interrupt_code,
        code_placement,
        panic_code,
        terminal_data,
        contract: contract.clone(),
        table,
        misplaced,
        hardware,
        strict_data,
    })
}

/// The static references of the `reached` functions into cached memory,
/// each as its function, its instruction site and the address it reaches.
///
/// An address is named by the access, not by the address the code makes:
/// the value analysis of each function (the stack tool's
/// [`oer_tools_image_stack::inspect_function`]) gives every load, store and
/// atomic whose address is one exact value, the base the code made and
/// the offset it added. A compiler that merges small statics into one block
/// makes the block's base once and reaches each member by an offset; the
/// member is what is touched. An address a relocation makes that no access
/// of the same function reaches inside the relocation's own symbol is an
/// address passed on (to a call, a copy): it is named as made. The retained
/// relocations reveal compiler-created constants as well as globals. The
/// hook only receives metadata already safe for its context; unlike
/// task-only metadata extraction in the platform handler, none of its own
/// static references may depend on the cache.
pub(crate) fn cached_hook_references(
    elf: &oer_tools_analysis_elf::Executable<'_>,
    functions: &[oer_tools_image_stack::Function],
    reached: &BTreeSet<Address<Space>>,
    memory: &oer_chips_family_facts::Memory,
    accesses: &mut impl FnMut(&oer_tools_image_stack::Function) -> Result<Vec<Access>>,
) -> Result<Vec<Reference>> {
    use oer_tools_analysis_elf::Target;
    use oer_tools_analysis_riscv_program::rv32::{Role, kind};
    let cached = |target: Address<Space>| {
        let target = u64::from(target.get());
        target.checked_add(1).is_some_and(|end| {
            memory
                .cached()
                .iter()
                .any(|region| region.contains_range(target, end))
        })
    };
    let holder = |at: u64| {
        functions
            .get(..functions.partition_point(|function| u64::from(function.address.get()) <= at))
            .and_then(|before| before.last())
            .filter(|function| {
                at < u64::from(function.address.get()) + u64::from(function.size.get())
                    && reached.contains(&function.address)
            })
    };
    // Each reached function's made addresses: its site, the address and the
    // extent of the symbol (or section) the relocation names.
    let mut made: BTreeMap<Address<Space>, Vec<Made>> = BTreeMap::new();
    for section in elf.sections().filter(|section| section.executable) {
        for relocation in elf.relocations(section.index)? {
            if matches!(
                kind(relocation.r_type).role,
                Role::Hint | Role::PcRelativeLow
            ) {
                continue;
            }
            let Some(function) = holder(relocation.at) else {
                continue;
            };
            let target = Address::of_field("relocation target", elf.target_address(&relocation)?)?;
            if !cached(target) {
                continue;
            }
            let extent = match relocation.target {
                Target::Symbol(index) => {
                    let symbol = elf.symbol_at(index)?;
                    extent(
                        Address::of_field("symbol address", symbol.address)?,
                        symbol.size.max(1),
                    )?
                }
                Target::Section(index) => {
                    let section = elf.section(index)?;
                    extent(
                        Address::of_field("section address", section.address)?,
                        section.size,
                    )?
                }
                Target::Absolute | Target::Other => extent(target, 1)?,
            };
            made.entry(function.address).or_default().push((
                Address::of_field("relocation offset", relocation.at)?,
                target,
                extent,
            ));
        }
    }
    let mut references = BTreeSet::new();
    for function in functions
        .iter()
        .filter(|function| made.contains_key(&function.address))
    {
        let exact = accesses(function)?;
        let made = made.get(&function.address).map_or(&[][..], Vec::as_slice);
        for (site, target) in named(made, &exact) {
            if cached(target) {
                references.insert((function.address, site, target));
            }
        }
    }
    Ok(references.into_iter().collect())
}

/// A static reference: the function, the instruction site in it and the
/// address it references.
pub(crate) type Reference = (Address<Space>, Address<Space>, Address<Space>);

/// An access the value analysis holds as one exact address: its site and
/// the address.
pub(crate) type Access = (Address<Space>, Address<Space>);

/// An address a relocation makes: its site, the address, and the extent of
/// the symbol (or section) the relocation names.
type Made = (
    Address<Space>,
    Address<Space>,
    (Address<Space>, Address<Space>),
);

/// The extent of `size` bytes from `start`, its end held at the top of the
/// space as the ELF's 64-bit sum was before it.
fn extent(start: Address<Space>, size: u64) -> Result<(Address<Space>, Address<Space>)> {
    Ok((
        start,
        start
            .checked_add(Offset::of_field("extent size", size)?)
            .unwrap_or(Address::new(u32::MAX)),
    ))
}

/// One function's references, each a site and the address it names: every
/// exact access, and each `made` address (its site, the address, the extent
/// of the symbol its relocation names) that no access reaches inside that
/// extent: an address passed on, not accessed here.
fn named(made: &[Made], exact: &[Access]) -> Vec<Access> {
    let mut names: Vec<Access> = exact.to_vec();
    for &(site, target, (start, end)) in made {
        if !exact
            .iter()
            .any(|&(_, accessed)| (start..end).contains(&accessed))
        {
            names.push((site, target));
        }
    }
    names
}

/// The accesses of `function` whose address the value analysis of the
/// stack tool ([`oer_tools_image_stack::inspect_function`]) holds as one
/// exact value: the base the code made and the offset it added, by site.
pub(crate) fn value_accesses(
    facts: &ImageFacts<'_>,
    function: &oer_tools_image_stack::Function,
) -> Result<Vec<Access>> {
    let mut accesses = Accesses::default();
    oer_tools_image_stack::inspect_function(
        facts,
        function,
        &oer_tools_analysis_riscv_model::UnknownCallBehavior,
        // The psABI preserves sp and the saved registers across calls: a base
        // made before a call is the same base after it.
        oer_tools_analysis_riscv_analysis::ResearchOptions {
            abi: Some(oer_tools_analysis_riscv_model::CallAbi::RiscvInteger),
            ..oer_tools_analysis_riscv_analysis::ResearchOptions::default()
        },
        &mut crate::stack::budget::of_image(),
        &mut accesses,
    )?;
    Ok(accesses.exact)
}

/// The accesses of one function whose address the value analysis holds as
/// one exact value, by instruction site.
#[derive(Default)]
struct Accesses {
    exact: Vec<Access>,
}

impl oer_tools_analysis_riscv_model::FunctionSink for Accesses {
    fn record(
        &mut self,
        record: &oer_tools_analysis_riscv_model::FunctionRecord,
        _: &mut oer_tools_analysis_riscv_model::Work,
    ) -> oer_tools_analysis_riscv_model::Result<()> {
        use oer_tools_analysis_riscv_model::{AbstractValue, FunctionRecord};
        if let FunctionRecord::MemoryAccess {
            offset,
            address:
                AbstractValue::Constant { value: address } | AbstractValue::ImageAddress { address },
            ..
        } = record
            && let Ok(site) = Address::of_field("access offset", *offset)
        {
            self.exact.push((site, Address::new(*address)));
        }
        Ok(())
    }
}

/// What [`terminal_data`] reads of an image: its linked file and
/// functions, its analysis and names, and the memory map.
pub(crate) struct ImageCode<'a> {
    pub(crate) elf: &'a oer_tools_analysis_elf::Executable<'a>,
    pub(crate) functions: &'a [oer_tools_image_stack::Function],
    pub(crate) analysis: &'a Analysis,
    pub(crate) names: &'a crate::stack::Names,
    pub(crate) resolutions: &'a oer_tools_image_stack::Resolutions,
    pub(crate) memory: &'a oer_chips_family_facts::Memory,
}

/// The references into cached data of the code that must not depend on the
/// cache: each hardware level's strict code, the exception entry's strict
/// code, the panic entry's reach and the panic hook's (the fatal path lies
/// in these), each as its function, its instruction site and the address
/// it reaches, the exact accesses by `accesses`. Code targets are not data
/// and are left out.
pub(crate) fn terminal_data(
    image: &ImageCode<'_>,
    code_placement: &CodePlacement,
    accesses: &mut impl FnMut(&oer_tools_image_stack::Function) -> Result<Vec<Access>>,
) -> Result<Vec<Reference>> {
    let mut reached = BTreeSet::new();
    for context in &code_placement.contexts {
        if matches!(context.class, None | Some(Class::Hardware)) {
            reached.extend(context.strict.iter().copied());
        }
    }
    reached.extend(panic_reached(
        image.analysis,
        image.names,
        image.resolutions,
    )?);
    if let Some(hook) = panic_hook(image.names) {
        reached.extend(image.analysis.bound_with(hook, image.resolutions)?.reached);
    }
    let code: Vec<_> = image
        .elf
        .sections()
        .filter(|section| section.executable)
        .collect();
    Ok(
        cached_hook_references(image.elf, image.functions, &reached, image.memory, accesses)?
            .into_iter()
            .filter(|(_, _, target)| {
                !code
                    .iter()
                    .any(|section| section.contains(u64::from(target.get())))
            })
            .collect(),
    )
}

/// The image's panic hook, found by any of its names: an alias that sorts
/// first leaves it found.
pub(crate) fn panic_hook(names: &crate::stack::Names) -> Option<Address<Space>> {
    names
        .addresses(|name| name == "oer_platform_panic_hook")
        .next()
}

fn panic_path_code(
    analysis: &Analysis,
    names: &crate::stack::Names,
    resolutions: &oer_tools_image_stack::Resolutions,
    memory: &oer_chips_family_facts::Memory,
) -> Result<HandlerCode> {
    Ok(handler_code(
        analysis,
        &panic_reached(analysis, names, resolutions)?,
        names,
        memory,
    ))
}

fn panic_reached(
    analysis: &Analysis,
    names: &crate::stack::Names,
    resolutions: &oer_tools_image_stack::Resolutions,
) -> Result<BTreeSet<Address<Space>>> {
    let mut reached = BTreeSet::new();
    // A panic entry is one by any of its names.
    for address in names.addresses(crate::panics::panic_entry) {
        reached.extend(analysis.bound_with(address, resolutions)?.reached);
    }
    Ok(reached)
}

/// What the functions in `reached` do that interrupt context should not.
fn handler_code(
    analysis: &Analysis,
    reached: &BTreeSet<Address<Space>>,
    names: &crate::stack::Names,
    memory: &oer_chips_family_facts::Memory,
) -> HandlerCode {
    let panicking =
        |address: Address<Space>| names.any(address, |name| name.starts_with("core::panicking::"));
    let mut code = HandlerCode::default();
    for &function in reached {
        let Some(facts) = analysis.functions.get(&function) else {
            continue;
        };
        code.float
            .extend(facts.float_sites.iter().map(|&site| (function, site)));
        if !panicking(function) {
            code.panics.extend(
                facts
                    .transfers
                    .iter()
                    .filter_map(|transfer| transfer.target)
                    .filter(|&target| panicking(target))
                    .map(|target| (function, target)),
            );
        }
        let at = (u64::from(function.get()), u64::from(function.get()) + 4);
        if memory
            .cached()
            .iter()
            .any(|region| region.contains_range(at.0, at.1))
        {
            code.cached.push(function);
        }
    }
    code.panics.sort_unstable();
    code.panics.dedup();
    code
}

/// Where a CLIC level or route writer runs outside the functions it may run
/// inside, or a writer of which the DWARF shows no copy. Each copy's inline
/// chain must hold one of the writer's contexts.
fn level_writers(
    dwarf: &Dwarf,
    lines: &oer_tools_image_stack::Lines,
    interrupts: &oer_chips_family_facts::InterruptContract,
) -> Result<Vec<String>> {
    let writers: Vec<&str> = interrupts
        .level_writers
        .iter()
        .map(|writer| writer.writer.as_str())
        .collect();
    let copies = dwarf.instances(&writers);
    let mut problems = Vec::new();
    for level_writer in &interrupts.level_writers {
        let (writer, contexts) = (&level_writer.writer, &level_writer.contexts);
        let starts = &copies[writer.as_str()];
        if starts.is_empty() {
            problems.push(format!("the DWARF shows no copy of `{writer}`"));
        }
        for &start in starts {
            let chain = lines.inline_chain(start)?;
            if !chain.iter().any(|function| contexts.contains(function)) {
                problems.push(format!(
                    "`{writer}` at {start:#010x} runs inside {}",
                    chain.last().map_or("no function", String::as_str)
                ));
            }
        }
    }
    Ok(problems)
}

#[cfg(test)]
pub(crate) mod tests {
    use oer_portable_address_space::Address;
    #[test]
    fn a_table_entry_for_a_core_without_an_interrupt_stack_is_refused() {
        let entry = |core| TableEntry {
            kind: oer_tools_image_stack::Kind::Routed {
                source: 7,
                class: Class::Executor,
            },
            line: 16,
            level: 2,
            core,
            handler: Some(Address::new(0x4000_0000)),
        };
        reject_unstacked_cores(&[entry(0), entry(0)], &[0]).unwrap();
        reject_unstacked_cores(&[entry(0), entry(1)], &[0, 1]).unwrap();
        let error = reject_unstacked_cores(&[entry(0), entry(1)], &[0])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("source 7") && error.contains("on core 1"),
            "{error}"
        );
        let left_out = TableEntry {
            handler: None,
            ..entry(1)
        };
        reject_unstacked_cores(&[entry(0), left_out], &[0]).unwrap();
        // A level task runs on its core's interrupt stack too.
        let task = TableEntry {
            kind: oer_tools_image_stack::Kind::Task,
            line: 34,
            ..entry(1)
        };
        let error = reject_unstacked_cores(&[entry(0), task], &[0])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("the level task of line 34") && error.contains("on core 1"),
            "{error}"
        );
    }

    use super::*;
    use oer_tools_image_stack::Assumption;

    pub(crate) use super::fixture::{contract, partial};

    /// The `TIMER` slot's handler: in the contract's SRAM.
    fn timer() -> u32 {
        contract().memory.sram.origin() + 0x1000
    }

    pub(super) fn stacks(handlers: Vec<(u32, Vec<u32>)>) -> InterruptStacks {
        InterruptStacks {
            resources: Box::new(crate::stack::budget::resources(0, Default::default())),
            allocations: BTreeMap::new(),
            expression_limited_functions: 0,
            traps: Default::default(),
            harts: Vec::new(),
            summaries: BTreeSet::new(),
            handlers: handlers
                .into_iter()
                .map(|(handler, called)| {
                    (
                        Address::new(handler),
                        called.into_iter().map(Address::new).collect(),
                    )
                })
                .collect(),
            names: BTreeMap::from([(Address::new(timer()), "TIMER".to_owned())]),
            image_refusals: Vec::new(),
            frames: BTreeMap::new(),
            level_writers: Vec::new(),
            handler_code: HandlerCode::default(),
            code_placement: CodePlacement::default(),
            panic_code: HandlerCode::default(),
            terminal_data: Vec::new(),
            contract: contract(),
            table: Vec::new(),
            misplaced: Vec::new(),
            hardware: Vec::new(),
            strict_data: Vec::new(),
        }
    }

    #[test]
    fn a_guard_larger_than_its_linked_stack_leaves_no_usable_bytes_but_a_refusal() {
        let mut stacks = partial(1000);
        stacks.allocations.insert(
            0,
            LinkedStack {
                bottom: u64::from(stacks.contract.memory.sram.origin()),
                bytes: Offset::new(1024),
                guard_bytes: Offset::new(4096),
                from_bound: false,
            },
        );
        let error = stacks.usable_bytes(0).unwrap_err().to_string();
        assert!(
            error.contains("hart 0's IRQ guard exceeds its allocation"),
            "{error}"
        );
        // The guard as large as its stack leaves zero, which is no refusal.
        if let Some(stack) = stacks.allocations.get_mut(&0) {
            stack.bytes = Offset::new(4096);
        }
        assert_eq!(stacks.usable_bytes(0).ok(), Some(Offset::new(0)));
    }

    #[test]
    fn allocation_uses_a_proven_bound_in_every_build_and_reports_its_source() {
        let mut stacks = partial(1000);
        let select = |stacks: &InterruptStacks| {
            crate::linker::irq_stacks::select(stacks, &[], &std::collections::BTreeMap::new())
                .map(|mut planned| planned.remove(0))
        };
        // No proof and no declaration: no size.
        assert!(select(&stacks).is_err());
        stacks.harts[0].bytes = Some(Offset::new(1000));
        let product = select(&stacks).unwrap();
        assert!(product.from_bound);
        assert_eq!(product.bytes, 6144);
        stacks.allocations.insert(
            0,
            LinkedStack {
                bottom: u64::from(stacks.contract.memory.sram.origin()),
                bytes: Offset::new(product.bytes),
                guard_bytes: Offset::new(product.guard_bytes),
                from_bound: true,
            },
        );
        assert_eq!(stacks.usable_bytes(0).ok(), Some(Offset::new(2048)));
        assert!(stacks.check(Required::Product).is_ok());
        assert!(
            stacks
                .render()
                .contains("0\t1000\t100 (10%)\t4096\t6144\tproven bound")
        );
        stacks.harts[0].bytes = Some(Offset::new(1900));
        assert!(stacks.check(Required::Product).is_err());
    }

    #[test]
    fn a_handler_called_from_outside_sram_fails_the_gate() {
        let sram = timer();
        let cached = contract().memory.flash_xip.origin();
        // A slot whose handler was inlined into it calls nothing itself.
        assert!(
            stacks(vec![(sram, Vec::new())])
                .check(Required::Product)
                .is_ok()
        );
        assert!(
            stacks(vec![(sram, vec![sram + 0x40])])
                .check(Required::Product)
                .is_ok()
        );
        for policy in [Required::Product, Required::Diagnostic] {
            let error = stacks(vec![(sram, vec![cached])])
                .check(policy)
                .unwrap_err()
                .to_string();
            assert!(error.contains("`TIMER`"), "{error}");
            assert!(stacks(vec![(cached, Vec::new())]).check(policy).is_err());
        }
    }

    #[test]
    fn panic_helpers_and_transitive_hook_callees_must_be_uncached() {
        use oer_tools_image_stack::{FrameSource, Function, FunctionFacts, Transfer, TransferKind};
        let memory = contract().memory;
        let sram = memory.sram.origin() + 0x1000;
        let cached = memory.psram.unwrap().origin() + 0x1000;
        let facts = |address, name: &str, callee: Option<u32>| FunctionFacts {
            function: Function {
                address,
                size: Offset::new(4),
                names: vec![name.to_owned()],
                section: oer_tools_analysis_elf::SectionIndex::new(0),
            },
            frame: Some(Offset::new(0)),
            source: Some(FrameSource::Observed),
            observed: Some(Offset::new(0)),
            complete: true,
            expression_limited: false,
            limit_events: [0; 2],
            terminal_recursive_callees: false,
            code_facts: BTreeMap::new(),
            transfers: callee
                .map(|target| Transfer {
                    site: Address::new(address.get()),
                    target: Some(Address::new(target)),
                    kind: TransferKind::Tail,
                    source: None,
                    table: None,
                    load: None,
                })
                .into_iter()
                .collect(),
            site_depths: BTreeMap::new(),
            call_arguments: BTreeMap::new(),
            table_bases: BTreeMap::new(),
            jump_tables: Vec::new(),
            unresolved_registers: BTreeMap::new(),
            level_drops: Vec::new(),
            trap_state_writes: Vec::new(),
            float_sites: Vec::new(),
            holes: Vec::new(),
            alternate_links: Vec::new(),
            alternate_return: None,
            keeps_sp: false,
            edges: Vec::new(),
        };
        for entry in [
            "core::option::unwrap_failed",
            "core::option::expect_failed",
            "core::result::unwrap_failed",
            "core::slice::index::slice_index_order_fail",
            "core::cell::panic_already_borrowed",
            "__rustc::rust_begin_unwind",
            "oer_platform_panic_hook",
        ] {
            // No interrupt calls this entry. Its own path still must be
            // checked, including a helper outlined outside SRAM.
            for root in [sram, cached] {
                let leaf = sram + 0x40;
                let helper = if root == sram { cached } else { leaf };
                let mut analysis = Analysis {
                    traps: Default::default(),
                    functions: BTreeMap::from([
                        (
                            Address::new(root),
                            facts(
                                oer_portable_address_space::Address::new(root),
                                entry,
                                Some(helper),
                            ),
                        ),
                        (
                            Address::new(helper),
                            facts(
                                oer_portable_address_space::Address::new(helper),
                                "outlined_helper",
                                None,
                            ),
                        ),
                    ]),
                    code: Vec::new(),
                    summaries: BTreeSet::new(),
                };
                let names = BTreeMap::from([
                    (Address::new(root), entry.to_owned()),
                    (Address::new(helper), "outlined_helper".to_owned()),
                ]);
                let resolutions = oer_tools_image_stack::Resolutions::new();
                let mut report = stacks(Vec::new());
                report.names = names.clone();
                report.panic_code = panic_path_code(
                    &analysis,
                    &names
                        .iter()
                        .map(|(&address, name)| (address, name.clone()))
                        .collect(),
                    &resolutions,
                    &memory,
                )
                .unwrap();
                for policy in [Required::Product, Required::Diagnostic] {
                    let error = report.check(policy).unwrap_err().to_string();
                    assert!(error.contains("panic path"), "{entry}: {error}");
                    assert!(error.contains("cached memory"), "{entry}: {error}");
                }
                // Moving the whole path into uncached SRAM makes it pass.
                analysis.functions = BTreeMap::from([
                    (
                        Address::new(sram),
                        facts(
                            oer_portable_address_space::Address::new(sram),
                            entry,
                            Some(leaf),
                        ),
                    ),
                    (
                        Address::new(leaf),
                        facts(
                            oer_portable_address_space::Address::new(leaf),
                            "outlined_helper",
                            None,
                        ),
                    ),
                ]);
                let names = BTreeMap::from([
                    (Address::new(sram), entry.to_owned()),
                    (Address::new(leaf), "outlined_helper".to_owned()),
                ]);
                report.panic_code = panic_path_code(
                    &analysis,
                    &names
                        .iter()
                        .map(|(&address, name)| (address, name.clone()))
                        .collect(),
                    &resolutions,
                    &memory,
                )
                .unwrap();
                assert!(report.check(Required::Product).is_ok());
            }
        }
    }

    #[test]
    fn a_merged_block_s_member_is_named_by_its_access_not_by_the_base_made() {
        let at = Address::new;
        // A block of two 4-byte statics at 0x5000_0400 and 0x5000_0404,
        // whose base the code makes once and whose second it touches.
        let block = (at(0x5000_0400), at(0x5000_0408));
        let made = [(at(0x1000), at(0x5000_0400), block)];
        assert_eq!(
            named(&made, &[(at(0x1008), at(0x5000_0404))]),
            [(at(0x1008), at(0x5000_0404))]
        );
        // An address made and passed on, no access inside its symbol: named
        // as made, beside an access elsewhere.
        let constant = (at(0x5000_1000), at(0x5000_1010));
        let passed = [(at(0x1010), at(0x5000_1000), constant)];
        assert_eq!(
            named(&passed, &[(at(0x1008), at(0x5000_0404))]),
            [(at(0x1008), at(0x5000_0404)), (at(0x1010), at(0x5000_1000))]
        );
    }

    #[test]
    fn the_value_analysis_gives_an_access_its_base_and_its_offset() {
        use crate::stack::tests::{Code, RET, image};
        let image = image(
            &[Code {
                name: "handler",
                words: vec![
                    0x5005_4537, // lui a0, 0x50054
                    0x4005_0513, // addi a0, a0, 0x400
                    0x0045_2583, // lw a1, 4(a0)
                    RET,
                ],
                frame: Some(0),
            }],
            &[],
        );
        let facts =
            ImageFacts::new(&image.elf, &[], &mut crate::stack::budget::of_image()).unwrap();
        let function = image
            .functions
            .iter()
            .find(|function| image.symbol("handler") == Some(function.address))
            .unwrap();
        assert_eq!(
            value_accesses(&facts, function).unwrap(),
            [(
                Address::new(function.address.get() + 8),
                Address::new(0x5005_4404)
            )]
        );
    }

    #[test]
    fn a_base_made_before_a_call_is_the_same_base_after_it() {
        use crate::stack::tests::{
            Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, image,
        };
        let leaf = TEXT + 4 * 9;
        let image = image(
            &[
                Code {
                    name: "handler",
                    words: vec![
                        SP_DOWN_16,
                        SAVE_RA,
                        0x5005_44b7, // lui s1, 0x50054
                        0x4004_8493, // addi s1, s1, 0x400
                        call(TEXT + 16, leaf),
                        0x0044_a583, // lw a1, 4(s1)
                        LOAD_RA,
                        SP_UP_16,
                        RET,
                    ],
                    frame: Some(16),
                },
                Code {
                    name: "leaf",
                    words: vec![RET],
                    frame: Some(0),
                },
            ],
            &[],
        );
        let facts =
            ImageFacts::new(&image.elf, &[], &mut crate::stack::budget::of_image()).unwrap();
        let function = image
            .functions
            .iter()
            .find(|function| image.symbol("handler") == Some(function.address))
            .unwrap();
        assert!(value_accesses(&facts, function).unwrap().contains(&(
            Address::new(function.address.get() + 20),
            Address::new(0x5005_4404)
        )));
    }

    #[test]
    fn an_sram_hook_cannot_copy_a_compiler_constant_from_cached_memory() {
        let mut report = stacks(Vec::new());
        let hook = timer();
        let constant = Address::new(report.contract.memory.psram.unwrap().origin() + 0x1000);
        report
            .names
            .insert(Address::new(hook), "oer_platform_panic_hook".to_owned());
        report.terminal_data = vec![(Address::new(hook), Address::new(hook + 4), constant)];
        assert!(report.panic_code.cached.is_empty());
        for policy in [Required::Product, Required::Diagnostic] {
            let error = report.check(policy).unwrap_err().to_string();
            assert!(
                error.contains("terminal path references cached data"),
                "{error}"
            );
            assert!(error.contains("oer_platform_panic_hook"), "{error}");
        }
        report.terminal_data.clear();
        assert!(report.check(Required::Product).is_ok());
    }

    #[test]
    fn a_partial_bound_passes_only_where_the_policy_allows_it_and_its_part_fits() {
        assert!(partial(1000).check(Required::Product).is_err());
        let warnings = partial(1000).check(Required::Diagnostic).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings.iter().any(|warning| warning.contains("1000 + ?")),
            "{warnings:?}"
        );
        // The proven part alone must fit the usable stack with the margin.
        let over = partial(0).usable_bytes(0).unwrap().get();
        assert!(partial(over).check(Required::Diagnostic).is_err());
    }

    #[test]
    fn an_image_without_a_crates_facts_names_it_in_the_open_sites() {
        use crate::stack::tests::{image_without, program};
        let image = image_without(
            &program(false),
            oer_tools_image_stack::taken::Unit {
                name: "oer_portable_waker".into(),
                file: "deps/oer_portable_waker-0123.taken.json".into(),
                coverage: oer_tools_image_stack::taken::Coverage::Missing {
                    why: "written by another driver".into(),
                },
            },
        );
        let root = image.symbol("indirect").unwrap();
        let bound = image.analysis.bound_with(root, &image.resolutions).unwrap();
        let mut report = partial(bound.partial.get());
        let mut level = report.harts[0].exception.clone();
        level.level = 2;
        level.bound = bound;
        report.harts[0].levels.push(level);
        report.names = report_names(&image, &report.harts).unwrap();
        report.image_refusals = image_refusals(&image.resolutions);
        let sites = report.open_sites(0);
        assert!(
            sites.iter().any(|site| site.contains(
                "oer_portable_waker (deps/oer_portable_waker-0123.taken.json): written by \
                 another driver"
            )),
            "{sites:?}"
        );
        assert!(
            sites.iter().all(|site| !site.contains("at 0x00000000 in")),
            "{sites:?}"
        );
    }

    #[test]
    fn an_open_site_of_missing_facts_names_the_crate_its_file_and_why() {
        let reason = oer_tools_image_stack::Reason::FactsMissing;
        let mut report = partial(0);
        report.harts[0].exception.bound.unresolved =
            vec![(oer_tools_image_stack::Place::Image, reason)];
        report.image_refusals = vec![(
            reason,
            "oer_portable_waker (deps/oer_portable_waker-0123.taken.json): written by \
             another driver"
                .to_owned(),
        )];
        assert_eq!(
            report.open_sites(0),
            [format!(
                "exception: {reason}: oer_portable_waker \
                 (deps/oer_portable_waker-0123.taken.json): written by another driver"
            )]
        );
    }

    #[test]
    fn a_refused_interrupt_stack_names_every_site_that_leaves_it_open() {
        use crate::stack::tests::{image, program};

        let image = image(&program(false), &[]);
        let root = image.symbol("indirect").unwrap();
        let bound = image.analysis.bound_with(root, &image.resolutions).unwrap();
        let &(site, reason) = bound.unresolved.first().unwrap();
        let mut report = partial(bound.partial.get());
        let mut level = report.harts[0].exception.clone();
        level.level = 2;
        level.bound = bound;
        report.harts[0].levels.push(level);
        let unknown = 0xffff_fffc;
        report.harts[0].exception.bound.unresolved = vec![(
            oer_tools_image_stack::Place::Site(Address::new(unknown)),
            reason,
        )];
        report.names = report_names(&image, &report.harts).unwrap();
        let sites = report.open_sites(0);
        assert_eq!(
            sites,
            [
                format!("level 2: {reason} at {site} in indirect+0xc"),
                format!("exception: {reason} at {unknown:#010x} in {unknown:#010x}"),
            ]
        );
        // Another hart has none.
        assert!(report.open_sites(1).is_empty());
        let error =
            crate::linker::irq_stacks::select(&report, &[], &std::collections::BTreeMap::new())
                .unwrap_err()
                .to_string();
        assert!(error.contains("left open by 2 site(s)"), "{error}");
        for line in &sites {
            assert!(error.contains(line.as_str()), "{error}");
        }
    }

    #[test]
    fn unresolved_irq_sites_name_the_owning_function_and_offset() {
        use crate::stack::tests::{image, program};

        let image = image(&program(false), &[]);
        let root = image.symbol("indirect").unwrap();
        let bound = image.analysis.bound_with(root, &image.resolutions).unwrap();
        let &(site, reason) = bound.unresolved.first().unwrap();
        let mut report = partial(bound.partial.get());
        let mut level = report.harts[0].exception.clone();
        level.level = 2;
        level.bound = bound;
        report.harts[0].levels.push(level);
        // Also retain exception sites and addresses outside every function.
        let unknown = 0xffff_fffc;
        report.harts[0].exception.bound.unresolved = vec![
            (oer_tools_image_stack::Place::Function(root), reason),
            (
                oer_tools_image_stack::Place::Site(Address::new(unknown)),
                reason,
            ),
        ];
        report.names = report_names(&image, &report.harts).unwrap();

        let expected = format!("unresolved {reason} at {site} in indirect+0xc");
        let text = report.render();
        assert!(text.contains(&expected), "{text}");
        assert!(
            text.contains(&format!("at {root:#010x} in indirect\n")),
            "{text}"
        );
        assert!(
            text.contains(&format!("at {unknown:#010x} in {unknown:#010x}")),
            "{text}"
        );
        let error = report.check(Required::Product).unwrap_err().to_string();
        assert!(error.contains(&expected), "{error}");
        // A diagnostic image still reports its partial bound without promoting it.
        assert!(!report.check(Required::Diagnostic).unwrap().is_empty());
    }

    #[test]
    fn a_bound_on_an_admitted_assumption_passes_conditional() {
        let mut stacks = partial(1000);
        stacks.harts[0].bytes = Some(Offset::new(1000));
        stacks.allocations.insert(
            0,
            LinkedStack {
                bottom: 0,
                bytes: Offset::new(0x8000 + 4096),
                guard_bytes: Offset::new(4096),
                from_bound: true,
            },
        );
        assert!(stacks.render().contains(", proven\n"));
        assert!(stacks.render().contains("\tproven bound\n"));
        stacks.harts[0]
            .exception
            .bound
            .assumptions
            .insert(Assumption::ExecutorInvariant);
        // The gate names it in a warning and the report; neither the hart nor
        // the size source of its allocation reads proven.
        let report = stacks.render();
        assert!(
            report.contains(", conditional (ExecutorInvariant)\n"),
            "{report}"
        );
        assert!(
            report.contains("\tconditional bound (ExecutorInvariant)\n"),
            "{report}"
        );
        assert!(!report.contains("proven"), "{report}");
        let warnings = stacks.check(Required::Product).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("executor invariant")),
            "{warnings:?}"
        );
        assert!(stacks.render().contains("assumes the executor invariant"));
    }

    #[test]
    fn a_handler_that_can_lower_the_level_leaves_its_hart_conditional() {
        // A bound with no instruction that lowers the level is checked.
        let mut stacks = partial(1000);
        stacks.harts[0].bytes = Some(Offset::new(1000));
        assert!(stacks.check(Required::Product).is_ok());
        assert!(stacks.render().contains("nesting: checked"));
        // One such instruction breaks the sum over levels: no proof, and a
        // warning under the diagnostic policy.
        stacks.harts[0].exception.bound.level_drops = vec![(
            Address::new(0x2f00_1000),
            oer_tools_image_stack::LevelDrop::Return,
        )];
        let error = stacks.check(Required::Product).unwrap_err().to_string();
        assert!(error.contains("conditional"), "{error}");
        let warnings = stacks.check(Required::Diagnostic).unwrap();
        assert!(warnings[0].contains("nesting rule"), "{warnings:?}");
        assert!(stacks.render().contains("a trap return at 0x2f001000"));
    }

    #[test]
    fn a_level_writer_outside_its_contexts_fails_every_policy() {
        let mut stacks = partial(1000);
        stacks.harts[0].bytes = Some(Offset::new(1000));
        assert!(stacks.render().contains("levels: checked"));
        stacks.level_writers =
            vec!["`esp_hal::interrupt::map_raw` at 0x2f001000 runs inside main".into()];
        for required in [Required::Product, Required::Diagnostic] {
            let error = stacks.check(required).unwrap_err().to_string();
            assert!(error.contains("table levels are not checked"), "{error}");
        }
        assert!(stacks.render().contains("levels: not checked"));
    }

    #[test]
    fn floating_point_in_a_handler_fails_and_the_rest_is_reported() {
        let mut stacks = partial(1000);
        stacks.harts[0].bytes = Some(Offset::new(1000));
        stacks.handler_code.panics = vec![(Address::new(0x2f00_1000), Address::new(0x4000_0000))];
        stacks.handler_code.cached = vec![Address::new(0x4000_0000)];
        assert!(stacks.check(Required::Product).is_ok());
        let report = stacks.render();
        assert!(
            report.contains("1 calls into the panic machinery"),
            "{report}"
        );
        assert!(report.contains("1 functions in cached memory"), "{report}");
        stacks.handler_code.float = vec![(Address::new(0x2f00_1000), Address::new(0x2f00_1004))];
        let error = stacks.check(Required::Diagnostic).unwrap_err().to_string();
        assert!(error.contains("floating point at 0x2f001004"), "{error}");
    }

    #[test]
    fn the_margin_is_a_share_of_the_bound() {
        assert_eq!(
            contract().irq_stack_with_margin(Offset::new(1000)).unwrap(),
            1000 + 1000 * u64::from(contract().irq_margin_percent) / 100
        );
    }
}
