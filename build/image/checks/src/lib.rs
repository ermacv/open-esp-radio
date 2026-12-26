//! The checks of an image: the stack check ([`stack`]), the
//! interrupt-stack check ([`interrupts`]), the placement check
//! ([`placement`]), and the post-link input check ([`linker`]) the image
//! linker (`oer-image-linker`) runs in place of `rust-lld`.
//!
//! The checks an image build runs when its caller requests them are
//! assembled here.
//!
//! [`Gates`] are the checks an image build runs. An image that goes on a board has to
//! pass [`Enforced::for_a_board`], whichever command builds it.
//! Every check reads what it needs from the chip profile and the stack
//! policy, whatever the chip's boot kind. A requested check whose data is
//! absent is a [`CheckResult::MissingContract`], which fails an enforced check: a
//! missing table never proves that a property does not apply.
#![expect(clippy::string_slice, reason = "the sites are the host line's debt")]
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod codegen;
pub mod copies;
mod futures;
pub mod hot_reach;
pub mod interrupt_masks;
pub mod interrupts;
pub mod linker;
pub mod panics;
pub mod placement;
mod polls;
pub mod roots;
pub mod sections;
pub mod sizes;
pub mod stack;
pub mod stretches;
#[cfg(feature = "test-support")]
pub mod test_support;

/// The set of a file that declares every name the decoder decodes.
#[cfg(test)]
pub(crate) fn every_decoded() -> oer_analysis_riscv_decode::Extensions {
    match oer_analysis_riscv_decode::FileSet::read(Some(
        "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp",
    )) {
        Ok(oer_analysis_riscv_decode::FileSet::Declared(declared)) => declared.set,
        other => panic!("the tests' string declares a set: {other:?}"),
    }
}

use std::{collections::BTreeSet, path::Path};

use crate::interrupts::Required;
use oer_build_chip_profile::{Profile, policy::StackPolicy};
use oer_build_image_bundle::{CheckResult, CheckedElf};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// What a check of one of an image's ELF files reads.
pub struct CheckInput<'a> {
    /// The file system the image, its inputs and its reports are in.
    pub fs: &'a dyn oer_os_files::FileSystem,
    /// The tree the image is built from.
    pub root: &'a Path,
    pub profile: &'a Profile,
    pub policy: &'a StackPolicy,
    /// The chip's frame coverage reviews
    /// ([`stack::CoveragePolicy::of`] its facts).
    pub reviews: &'a stack::CoveragePolicy,
    pub elf: &'a Path,
    /// The staged runtime's flattened image, beside its ELF.
    pub flat: Option<&'a Path>,
    /// The bundle's directory, where reports go.
    pub output: &'a Path,
    /// The stage-two ELF the bootstrap enters, for the bootstrap's `handoff`.
    pub stage_two_elf: Option<&'a Path>,
    /// The crate layers and the image's panic budget, for the panic check.
    pub panics: Option<&'a panics::Contract>,
    /// The compiler's taken-address facts of this ELF's link.
    pub taken: &'a oer_build_image_stack::taken::Fact,
    /// The trap entries the image installs in place of the chip's.
    pub installed: &'a [crate::roots::InstalledTrap],
    /// The functions that wait on a word behind the data cache on purpose.
    pub cached_polls: &'a [String],
    /// The clock each check's time is measured by.
    pub clock: oer_build_image_report::steps::Clock<'a>,
}

use oer_build_image_report::{Part, StackReport};

/// What the checks passed with.
#[derive(Clone, Debug, Default)]
pub struct CheckOutcome {
    /// Measurements of the same analysis the checks used.
    pub sizes: Option<oer_build_image_report::memory::Measurements>,
    /// Every requested check, by name, with its result.
    pub results: Vec<(String, CheckResult)>,
    /// The frame coverage reviews (their symbols) a stack check applied.
    pub coverage_reviews: BTreeSet<String>,
    /// Partial or conditional results they passed with.
    pub warnings: Vec<String>,
    /// The parts of the image's record the checks made, each written as
    /// its text report, in the record's order
    /// ([`oer_build_image_report::Order`]).
    pub parts: Vec<oer_build_image_report::Part>,
    /// The time each check took, by its name, in the order they ran.
    pub steps: Vec<oer_build_image_report::steps::Step>,
}

impl CheckOutcome {
    /// Keep `part` at its place among the parts; [`CheckOutcome::write`]
    /// writes the reports, so a check that makes parts touches no file.
    pub(crate) fn add(&mut self, part: oer_build_image_report::Part) {
        oer_build_image_report::place(&mut self.parts, part);
    }

    /// Take `piece`'s findings after this outcome's own: its results,
    /// reviews and warnings in their order, its parts each at
    /// its place, and its measurements added to these (a piece's stacks
    /// are its own keys).
    fn absorb(&mut self, piece: CheckOutcome) {
        self.results.extend(piece.results);
        for part in piece.parts {
            self.add(part);
        }
        self.coverage_reviews.extend(piece.coverage_reviews);
        self.warnings.extend(piece.warnings);
        self.steps.extend(piece.steps);
        match (&mut self.sizes, piece.sizes) {
            (Some(measured), Some(more)) => {
                measured.allocated_stacks.extend(more.allocated_stacks);
                measured.bounds.extend(more.bounds);
                measured.resources.partial_bounds = measured
                    .resources
                    .partial_bounds
                    .saturating_add(more.resources.partial_bounds);
            }
            (measured @ None, more) => *measured = more,
            (Some(_), None) => {}
        }
    }

    /// Write each part's text report into `output` in `fs`, in the parts'
    /// order.
    pub(crate) fn write(&self, fs: &dyn oer_os_files::FileSystem, output: &Path) -> Result<()> {
        for part in &self.parts {
            crate::write_over(fs, output.join(part.file()), part.render())?;
        }
        Ok(())
    }
}

/// The ROM's code of `profile`'s chip, which no image calls into.
fn forbidden_rom(
    profile: &oer_build_chip_profile::Profile,
) -> Option<oer_build_chip_facts::Region> {
    profile.facts.rom_code()
}

/// An audit of the runtime ELF that the caller adds to the checks.
pub type Audit = Box<dyn Fn(&oer_analysis_elf::Executable<'_>) -> Result<()> + Send + Sync>;

/// One check a developer can request.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Check {
    /// Every recorded function frame in runtime and bootstrap.
    Frames,
    /// The task and bootstrap stacks and the frame coverage.
    Stack,
    /// The image's placement in the chip's memory map.
    Placement,
    /// Each hart's interrupt stack, proven.
    Interrupts,
    /// The panic sites each root reaches, by layer, against the image's reporting budget.
    Panics,
    /// The runtime's copies of a constant size, against the policy's limits.
    Copies,
    /// What each future holds of its own across a wait, against the policy's limit.
    Futures,
    /// The loops that load one address again and again.
    Polls,
}

impl Check {
    /// Every check.
    const ALL: [Self; 8] = [
        Self::Frames,
        Self::Stack,
        Self::Placement,
        Self::Interrupts,
        Self::Panics,
        Self::Copies,
        Self::Futures,
        Self::Polls,
    ];

    /// Whether an image that breaks it goes on no board. One is a report: the panic budgets,
    /// which `CLAUDE.md` counts against a target and holds no build by.
    const fn refuses(self) -> bool {
        match self {
            Self::Frames
            | Self::Stack
            | Self::Placement
            | Self::Interrupts
            | Self::Copies
            | Self::Futures
            | Self::Polls => true,
            Self::Panics => false,
        }
    }
}

/// Which requested checks must pass for the build to succeed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Enforced {
    /// Every requested check, including the caller's audit.
    All,
    /// Only the named built-in checks; the caller's audit remains a report.
    Only(BTreeSet<Check>),
    /// Every check is reported; failures become warnings.
    #[default]
    Reported,
}

impl Enforced {
    /// What every image passes before it goes on a board: each check but those that only report.
    pub fn for_a_board() -> Self {
        Self::Only(
            Check::ALL
                .into_iter()
                .filter(|check| check.refuses())
                .collect(),
        )
    }

    /// Whether the requested check `name` must pass. An audit is enforced
    /// only by [`Enforced::All`].
    pub fn requires(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(checks) => {
                let check = match name {
                    FRAMES => Check::Frames,
                    STACK => Check::Stack,
                    INTERRUPTS => Check::Interrupts,
                    PLACEMENT => Check::Placement,
                    PANICS => Check::Panics,
                    COPIES => Check::Copies,
                    FUTURES => Check::Futures,
                    POLLS => Check::Polls,
                    _ => return false,
                };
                checks.contains(&check)
            }
            Self::Reported => false,
        }
    }
}

/// The checks of one image build.
#[derive(Default)]
pub struct Gates {
    /// Which requested checks fail the build when they do not pass;
    /// the others are reported as warnings.
    pub enforced: Enforced,
    /// Every recorded frame, held to the move limit or to its exception's ceiling.
    pub frames: bool,
    /// The task and bootstrap stacks.
    pub stack: bool,
    /// The image's placement in the chip's memory map.
    pub placement: bool,
    /// The interrupt code placement and stack policy, when checked.
    pub interrupts: Option<Required>,
    /// The panic sites of the stack and interrupt roots, by layer, compared
    /// with the image's reporting budget ([`panics`]).
    pub panics: bool,
    /// The runtime's copies of a constant size, held to the policy's limits
    /// ([`copies::held`]).
    pub copies: bool,
    /// What each future holds of its own across a wait, held to the policy's
    /// limit ([`futures::held`]).
    pub futures: bool,
    /// No hart waits in a loop on a word behind the data cache ([`polls::held`]).
    pub polls: bool,
    /// The caller's own audit of the runtime ELF.
    pub audit: Option<Audit>,
}

impl Gates {
    /// Every check, with interrupt code and stacks held to `interrupts`.
    pub fn all(interrupts: Required) -> Self {
        Self {
            enforced: Enforced::All,
            frames: true,
            stack: true,
            placement: true,
            interrupts: Some(interrupts),
            panics: true,
            copies: true,
            futures: true,
            polls: true,
            audit: None,
        }
    }

    /// The checks `checks` names, with the product interrupt policy.
    pub fn of(checks: &[Check]) -> Self {
        Self {
            enforced: Enforced::All,
            frames: checks.contains(&Check::Frames),
            stack: checks.contains(&Check::Stack),
            placement: checks.contains(&Check::Placement),
            interrupts: checks
                .contains(&Check::Interrupts)
                .then_some(Required::Product),
            panics: checks.contains(&Check::Panics),
            copies: checks.contains(&Check::Copies),
            futures: checks.contains(&Check::Futures),
            polls: checks.contains(&Check::Polls),
            audit: None,
        }
    }
}

/// The names of the checks.
pub const STACK: &str = "stack";
const FRAMES: &str = "frames";
const INTERRUPTS: &str = "interrupts";
const PLACEMENT: &str = "placement";
const PANICS: &str = "panics";
const COPIES: &str = "copies";
const FUTURES: &str = "futures";
const POLLS: &str = "polls";
const AUDIT: &str = "audit";

/// The code sections of the mask ROM, from `profile`'s pinned `[rom]` ELF at
/// `root`, fetched under `parent` when the store lacks it; none for a chip
/// without one.
fn rom_code(
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    root: &Path,
    profile: &Profile,
) -> Result<Vec<oer_build_chip_facts::Region>> {
    let Some(rom) = &profile.facts.rom else {
        return Ok(Vec::new());
    };
    let bytes = fs.read(&oer_build_pins_artifacts::artifacts::ensure(
        parent,
        fs,
        root,
        &profile.facts.id,
        &rom.elf,
    )?)?;
    let elf = oer_analysis_elf::Executable::read(&bytes)?;
    elf.sections()
        .filter(|section| section.allocated && section.executable && section.size > 0)
        .map(|section| {
            Ok(oer_build_chip_facts::Region::new(
                u32::try_from(section.address)?,
                u32::try_from(section.size)?,
            )?)
        })
        .collect()
}

/// The result of an analysis that ran: passed, or failed with its error.
/// What several runtime checks read, computed once before any runs.
struct Shared {
    /// The interrupt stacks: a prerequisite of every runtime image.
    interrupts: crate::interrupts::InterruptStacks,
    /// What the image linker placed.
    linked: oer_build_image_report::interrupts::Linked,
    /// The task stacks' audit, where the stack check runs; its failure is
    /// that check's.
    audit: Option<Result<crate::stack::StackAudit>>,
}

impl Shared {
    fn of(
        image: &crate::stack::Image,
        input: &CheckInput<'_>,
        linked: &linker::strict::Placement,
        stack_runs: bool,
    ) -> Result<Self> {
        let audit = stack_runs.then(|| -> Result<crate::stack::StackAudit> {
            let mut audit = crate::stack::StackAudit::of(
                input.reviews,
                image,
                input.policy,
                &input.policy.runtime_stacks(),
            )?;
            for allocation in &linked.stacks {
                audit
                    .size_sources
                    .insert(allocation.hart, linker::stack::SizeSource::of(allocation));
            }
            Ok(audit)
        });
        Ok(Self {
            interrupts: crate::interrupts::interrupt_stacks_of(image)?,
            linked: linked.linked(),
            audit,
        })
    }

    /// Each hart's levels and its exception, by their reports' labels.
    fn levels(&self) -> Vec<(String, &oer_build_image_stack::Bound)> {
        self.interrupts
            .harts
            .iter()
            .flat_map(|hart| {
                hart.levels
                    .iter()
                    .map(|level| (format!("hart{}-P{}", hart.core, level.level), &level.bound))
                    .chain([(
                        format!("hart{}-exception", hart.core),
                        &hart.exception.bound,
                    )])
            })
            .collect()
    }

    /// The indirect sites of the interrupt levels' roots, where the
    /// interrupt check runs, and of the task stacks' roots, where their
    /// audit holds.
    fn sites(
        &self,
        image: &crate::stack::Image,
        interrupts: bool,
        policy: &StackPolicy,
    ) -> crate::stack::sites::Report {
        let mut sites = crate::stack::sites::Report::default();
        if interrupts {
            for (label, bound) in self.levels() {
                sites.add(image, &label, bound);
            }
        }
        if let Some(Ok(audit)) = &self.audit {
            for (label, bound) in audit.roots(policy) {
                sites.add(image, &label, bound);
            }
        }
        sites
    }
}

/// What a runtime check in a thread reads: the image and what is shared,
/// all by reference.
#[derive(Clone, Copy)]
struct Context<'a> {
    image: &'a crate::stack::Image,
    shared: &'a Shared,
    policy: &'a StackPolicy,
    profile: &'a Profile,
    clock: oer_build_image_report::steps::Clock<'a>,
}

/// One check's piece of the outcome and the time it took.
struct Piece {
    outcome: CheckOutcome,
    step: oer_build_image_report::steps::Step,
}

impl Context<'_> {
    /// The roots whose longest path is read, each with its label: every
    /// interrupt level and exception, then the task roots.
    fn entries(
        self,
    ) -> Vec<(
        String,
        oer_portable_values_address_space::Address<oer_portable_values_address_space::Image>,
    )> {
        self.shared
            .levels()
            .into_iter()
            .map(|(label, bound)| (label, bound.root))
            .chain(
                self.image
                    .resolutions
                    .task_roots()
                    .iter()
                    .enumerate()
                    .map(|(index, &root)| (format!("T{index}"), root)),
            )
            .collect()
    }

    /// `check` run as the step `name`, into a piece of its own.
    fn timed(
        self,
        name: &str,
        check: impl FnOnce(Self, &mut CheckOutcome) -> Result<()>,
    ) -> Result<Piece> {
        let start = (self.clock)();
        let mut outcome = CheckOutcome::default();
        check(self, &mut outcome)?;
        Ok(Piece {
            outcome,
            step: oer_build_image_report::steps::Step {
                name: name.to_owned(),
                took: (self.clock)().saturating_sub(start),
            },
        })
    }
}

/// The cores: a memory-safety prerequisite, independent of the optional checks.
fn cores(context: Context<'_>, piece: &mut CheckOutcome) -> Result<()> {
    let cores = crate::stack::cores::audit_runtime(context.image, context.policy, context.profile)?;
    piece.add(Part::Cores { cores });
    Ok(())
}

/// The generic functions by the code of their instances: a report that decides
/// nothing.
fn generics(image: &crate::stack::Image) -> oer_build_image_report::generics::Generics {
    let mut generics = oer_build_image_report::generics::Generics::default();
    for function in &image.functions {
        if let Some(name) = image.names.label(function.address) {
            generics.count(name, u64::from(function.size.get()));
        }
    }
    generics
}

/// The instructions that mask interrupts and the longest stretches: reports
/// that decide nothing.
fn masks_and_stretches(context: Context<'_>, piece: &mut CheckOutcome) -> Result<()> {
    let image = context.image;
    let masks = crate::interrupt_masks::sites(image)?;
    let roots = context.entries();
    piece.add(Part::Generics {
        generics: generics(image),
    });
    // In the order the bundle lists them.
    piece.add(Part::Masks {
        masks: crate::interrupt_masks::part(&masks),
    });
    piece.add(Part::Stretches {
        stretches: crate::stretches::part(image, &roots, &masks),
    });
    Ok(())
}

/// The interrupt check, held to `required`.
fn interrupts_check(
    context: Context<'_>,
    required: crate::interrupts::Required,
    piece: &mut CheckOutcome,
) {
    let (image, stacks) = (context.image, &context.shared.interrupts);
    let result = ran((|| -> Result<()> {
        let mut measured = oer_build_image_report::memory::Measurements::default();
        sizes::interrupts(&mut measured, image, stacks)?;
        piece.sizes = Some(measured);
        let levels = context.shared.levels();
        let report = crate::stack::reachability::Report::new(image, context.policy);
        let roots = levels
            .iter()
            .map(|(label, bound)| report.root(label, bound))
            .collect::<Result<Vec<_>>>()?;
        crate::stack::rom::audit_forbidden(
            image,
            forbidden_rom(context.profile),
            levels.iter().map(|(label, bound)| (label.clone(), *bound)),
        )?;
        piece.add(report.part(StackReport::Interrupt, roots, Vec::new()));
        // A report beside the interrupt stack's; it decides nothing.
        match crate::stack::profile::profiles(image, &levels) {
            Ok(profiles) => piece.add(Part::StackProfiles {
                stack: StackReport::Interrupt,
                profiles,
            }),
            Err(error) => piece.warnings.push(format!(
                "{}: {error}",
                StackReport::Interrupt.profile_file()
            )),
        }
        let placement = crate::interrupts::InterruptPlacement::of(image, stacks, context.profile)?;
        // A report beside the placement; it decides nothing.
        match crate::hot_reach::part(image, stacks, &placement) {
            Ok(reach) => piece.add(Part::HotReach { reach }),
            Err(error) => piece
                .warnings
                .push(format!("runtime-hot-reach.txt: {error}")),
        }
        let linked = &context.shared.linked;
        piece.add(Part::InterruptStack {
            stack: Box::new(stacks.part(
                placement.code(),
                Some(placement.data()),
                Some(linked.clone()),
            )),
        });
        piece.add(Part::InterruptPlacement {
            placement: Box::new(placement.part(linked.clone())),
        });
        piece.warnings.extend(stacks.check(required)?);
        Ok(())
    })());
    piece.results.push((INTERRUPTS.to_owned(), result));
}

/// The task stacks' check, on their shared audit.
fn stack_check(context: Context<'_>, piece: &mut CheckOutcome) -> Result<()> {
    let image = context.image;
    let result = match &context.shared.audit {
        Some(Ok(audit)) => ran((|| -> Result<()> {
            piece
                .coverage_reviews
                .extend(audit.coverage.applied.iter().cloned());
            crate::stack::rom::audit_forbidden(
                image,
                forbidden_rom(context.profile),
                audit.roots(context.policy),
            )?;
            let mut measured = oer_build_image_report::memory::Measurements::default();
            for stack in &audit.stacks {
                sizes::task(&mut measured, image, stack)?;
            }
            piece.sizes = Some(measured);
            piece.add(Part::MainStacks {
                elf: CheckedElf::Runtime,
                stacks: audit.record(),
            });
            piece.add(audit.reachability(image, context.policy, StackReport::Runtime)?);
            // A report beside the stack's; it decides nothing.
            match crate::stack::profile::profiles(image, &audit.roots(context.policy)) {
                Ok(profiles) => piece.add(Part::StackProfiles {
                    stack: StackReport::Runtime,
                    profiles,
                }),
                Err(error) => piece
                    .warnings
                    .push(format!("{}: {error}", StackReport::Runtime.profile_file())),
            }
            piece.warnings.extend(audit.check()?);
            Ok(())
        })()),
        Some(Err(error)) => CheckResult::Failed(error.to_string()),
        None => CheckResult::Failed("the task stacks' audit did not run".to_owned()),
    };
    piece.results.push((STACK.to_owned(), result));
    Ok(())
}

/// The panic check of `elf` over `roots`, held to `contract`, or the result
/// that stands in for it when the roots or the contract are missing.
fn panics_of(
    image: &crate::stack::Image,
    contract: Option<&panics::Contract>,
    elf: CheckedElf,
    roots: std::result::Result<Vec<panics::Root>, CheckResult>,
    outcome: &mut CheckOutcome,
) {
    let result = match (roots, contract) {
        (Err(result), _) => result,
        (Ok(_), None) => CheckResult::MissingContract(
            "the image build supplies no panic contract (crate layers and budget)".to_owned(),
        ),
        (Ok(roots), Some(contract)) => {
            let report = panics::Report {
                elf,
                roots,
                names: &image.names,
            };
            outcome.add(Part::Panics {
                elf,
                panics: report.part(contract),
            });
            outcome.warnings.extend(report.warnings(contract));
            CheckResult::Passed
        }
    };
    outcome.results.push((PANICS.to_owned(), result));
}

/// The frame check of `elf`: no frame above `policy`'s move limit, nor above the ceiling of an
/// exception of it.
fn frames_of(
    image: &crate::stack::Image,
    policy: &StackPolicy,
    elf: CheckedElf,
    outcome: &mut CheckOutcome,
) {
    let (part, audit) = crate::stack::frames::audit(image, policy, elf);
    outcome.add(part);
    outcome.results.push((FRAMES.to_owned(), ran(audit)));
}

fn ran(analysis: Result<()>) -> CheckResult {
    match analysis {
        Ok(()) => CheckResult::Passed,
        Err(error) => CheckResult::Failed(error.to_string()),
    }
}

impl Gates {
    /// The names of the checks requested of `elf`; each gets a result in
    /// the outcome of [`Gates::runtime`] or [`Gates::bootstrap`].
    pub fn requested(&self, elf: CheckedElf) -> Vec<String> {
        match elf {
            CheckedElf::Runtime => [
                (self.frames, FRAMES),
                (self.stack, STACK),
                (self.interrupts.is_some(), INTERRUPTS),
                (self.placement, PLACEMENT),
                (self.panics, PANICS),
                (self.copies, COPIES),
                (self.futures, FUTURES),
                (self.polls, POLLS),
                (self.audit.is_some(), AUDIT),
            ]
            .into_iter()
            .filter(|(requested, _)| *requested)
            .map(|(_, name)| name.to_owned())
            .collect(),
            // A staged boot's bootstrap has its own stack.
            CheckedElf::Bootstrap => [
                (self.frames, FRAMES),
                (self.stack, STACK),
                (self.panics, PANICS),
            ]
            .into_iter()
            .filter(|(requested, _)| *requested)
            .map(|(_, name)| name.to_owned())
            .collect(),
        }
    }

    /// Every requested check gets a result: an analysis that runs passes or
    /// fails; one whose chip data or policy is absent is a missing
    /// contract, never "not applicable".
    pub fn runtime(
        &self,
        parent: oer_os_process::Parent,
        input: &CheckInput<'_>,
    ) -> Result<CheckOutcome> {
        let outcome = self.runtime_parts(parent, input)?;
        outcome.write(input.fs, input.output)?;
        Ok(outcome)
    }

    /// The runtime's checks, their parts kept and no report written.
    fn runtime_parts(
        &self,
        parent: oer_os_process::Parent,
        input: &CheckInput<'_>,
    ) -> Result<CheckOutcome> {
        let mut laps = oer_build_image_report::steps::Laps::start(input.clock);
        let mut outcome = CheckOutcome::default();
        let mut image_profile = input.policy.runtime_profile(input.profile)?;
        // The image linker sized each task stack; its range is exactly that
        // size.
        let linked = linker::strict::Placement::read(input.fs, input.output)?;
        for allocation in &linked.stacks {
            let oer_build_chip_profile::policy::StackBounds { bottom, top } =
                oer_build_chip_profile::policy::StackBounds::runtime(
                    allocation.hart,
                    oer_build_chip_facts::stacks::Stack::Main,
                );
            let names = [bottom, top];
            image_profile
                .facts
                .placement
                .as_mut()
                .ok_or("task stacks require placement rules")?
                .range
                .iter_mut()
                .find(|rule| rule.range == names)
                .ok_or_else(|| format!("hart {} has no task stack rule", allocation.hart))?
                .bytes = Some(u64::from(allocation.bytes));
        }
        let profile = &image_profile;
        let chip = |table: &str| {
            format!(
                "soc/espressif/{}/facts/chip.toml names no {table}",
                profile.facts.id
            )
        };
        let missing = |what: String| CheckResult::MissingContract(what);
        // What each analysis needs.
        let rom = profile.facts.rom.is_some();
        let stacks = input.policy.stacks().is_ok();
        let interrupts = profile.facts.memory.is_some() && profile.facts.interrupts.is_some();
        let stack_runs = self.stack && rom && stacks;
        let frames_run = self.frames && rom;
        let interrupts_run = self.interrupts.is_some() && rom && interrupts;
        if self.stack && !stack_runs {
            outcome.results.push((
                STACK.to_owned(),
                missing(if rom {
                    "the image's stack policy names no stacks".to_owned()
                } else {
                    chip("[rom] ELF")
                }),
            ));
        }
        if self.interrupts.is_some() && !interrupts_run {
            outcome.results.push((
                INTERRUPTS.to_owned(),
                missing(if rom {
                    chip("[memory] map or [interrupts] contract")
                } else {
                    chip("[rom] ELF")
                }),
            ));
        }
        if self.frames && !frames_run {
            outcome
                .results
                .push((FRAMES.to_owned(), missing(chip("[rom] ELF"))));
        }
        // One analysis serves every check: the image is read once and
        // handed out by reference, never changed after.
        let image = crate::stack::Image::read(
            parent,
            input.fs,
            input.root,
            profile,
            input.elf,
            crate::stack::Link {
                stage: oer_build_chip_facts::roots::Stage::Runtime,
                taken: input.taken,
                installed: input.installed,
            },
        )
        .and_then(|mut image| {
            image.hold_isr_stacks_to(input.policy)?;
            Ok(image)
        })
        .map_err(|error| format!("image analysis failed: {error}"))?;
        laps.lap("runtime: image analysis");
        outcome
            .warnings
            .extend(image.not_decoded_warning("runtime"));
        // What several checks read, computed once before any runs: the
        // interrupt stacks (a prerequisite of every runtime image), what the
        // image linker placed, the task stacks' audit and the roots.
        panics::known_by_name(&image.analysis, &image.names)?;
        let shared = Shared::of(&image, input, &linked, stack_runs)?;
        let interrupt_check = self.interrupts.filter(|_| interrupts_run);
        let interrupt_roots =
            interrupt_check.map(|_| panics::interrupt_roots(&image, &shared.interrupts));
        let stack_roots = shared
            .audit
            .as_ref()
            .and_then(|audit| audit.as_ref().ok())
            .map(|audit| panics::stack_roots(&image, audit, input.policy));
        laps.lap("runtime: the shared analyses");
        // Each check is a function of the image and what is shared, run in a
        // thread of its own; their pieces are gathered in a fixed order.
        let context = Context {
            image: &image,
            shared: &shared,
            policy: input.policy,
            profile,
            clock: input.clock,
        };
        let pieces: Vec<Result<Piece>> = std::thread::scope(|scope| {
            let mut threads = Vec::new();
            threads.push(scope.spawn(|| context.timed("runtime: cores", cores)));
            threads.push(scope.spawn(|| {
                context.timed(
                    "runtime: interrupt masks and stretches",
                    masks_and_stretches,
                )
            }));
            threads.push(scope.spawn(|| {
                context.timed("runtime: polls", |context, piece| {
                    let result = match &context.profile.facts.memory {
                        None => CheckResult::MissingContract(
                            "the chip's facts name no memory map".to_owned(),
                        ),
                        Some(memory) => {
                            match polls::part(context.image, &memory.cached(), input.root) {
                                Err(error) => CheckResult::Failed(error.to_string()),
                                Ok(polls) => {
                                    let result = ran(polls::held(&polls, input.cached_polls));
                                    piece.add(Part::Polls { polls });
                                    result
                                }
                            }
                        }
                    };
                    if self.polls {
                        piece.results.push((POLLS.to_owned(), result));
                    }
                    Ok(())
                })
            }));
            threads.push(scope.spawn(|| {
                context.timed("runtime: sizes", |context, piece| {
                    piece.sizes = Some(sizes::measure(context.image, context.profile)?);
                    Ok(())
                })
            }));
            if frames_run {
                threads.push(scope.spawn(|| {
                    context.timed("runtime: frames", |context, piece| {
                        frames_of(context.image, context.policy, CheckedElf::Runtime, piece);
                        Ok(())
                    })
                }));
            }
            if let Some(required) = interrupt_check {
                threads.push(scope.spawn(move || {
                    context.timed("runtime: interrupts", move |context, piece| {
                        interrupts_check(context, required, piece);
                        Ok(())
                    })
                }));
            }
            if stack_runs {
                threads.push(scope.spawn(|| context.timed("runtime: stack", stack_check)));
            }
            if self.panics || self.copies || self.futures {
                let roots = match (stack_runs && interrupts_run, &stack_roots, &interrupt_roots) {
                    (false, _, _) => Err(missing(
                        "the panic and copy checks read the roots of the stack and \
                         interrupts checks, which do not both run"
                            .to_owned(),
                    )),
                    (true, Some(stack), Some(interrupts)) => {
                        let mut roots = stack.clone();
                        roots.extend(interrupts.iter().cloned());
                        Ok(roots)
                    }
                    (true, _, _) => Err(CheckResult::Failed(
                        "the stack or interrupts analysis did not reach its roots".to_owned(),
                    )),
                };
                let reach = roots.clone();
                let interrupt_labels: Vec<String> = interrupt_roots
                    .iter()
                    .flatten()
                    .map(|root| root.label.clone())
                    .collect();
                threads.push(scope.spawn(move || {
                    context.timed("runtime: copies", move |context, piece| {
                        // A report beside the panic sites, from the same analysis
                        // and roots, and the check of the copies' size.
                        match copies::part(
                            context.image,
                            input.root,
                            reach.as_ref().ok().map(Vec::as_slice),
                            &context.entries(),
                        ) {
                            Ok(copies) => {
                                // The futures and the large values their
                                // polls copy, read against these copies.
                                match futures::of(
                                    context.image,
                                    &copies,
                                    input.root,
                                    context.policy.max_future_own_bytes,
                                ) {
                                    Ok(futures) => {
                                        if self.futures {
                                            piece.results.push((
                                                FUTURES.to_owned(),
                                                ran(futures::held(&futures)),
                                            ));
                                        }
                                        piece.add(Part::Futures { futures });
                                    }
                                    Err(error) => {
                                        let error = format!("runtime-futures.txt: {error}");
                                        if self.futures {
                                            piece.results.push((
                                                FUTURES.to_owned(),
                                                CheckResult::Failed(error),
                                            ));
                                        } else {
                                            piece.warnings.push(error);
                                        }
                                    }
                                }
                                if self.copies {
                                    let limits = copies::Limits {
                                        any: context.policy.max_copy_bytes,
                                        interrupt: context.policy.max_interrupt_copy_bytes,
                                        interrupts: &interrupt_labels,
                                    };
                                    let result = match &reach {
                                        Ok(_) => ran(copies::held(&copies, &limits)),
                                        Err(missing) => missing.clone(),
                                    };
                                    piece.results.push((COPIES.to_owned(), result));
                                }
                                piece.add(Part::Copies { copies });
                            }
                            Err(error) => {
                                let error = format!("runtime-copies.txt: {error}");
                                if self.futures {
                                    piece.results.push((
                                        FUTURES.to_owned(),
                                        CheckResult::Failed(error.clone()),
                                    ));
                                }
                                if self.copies {
                                    piece
                                        .results
                                        .push((COPIES.to_owned(), CheckResult::Failed(error)));
                                } else {
                                    piece.warnings.push(error);
                                }
                            }
                        }
                        Ok(())
                    })
                }));
                if self.panics {
                    threads.push(scope.spawn(move || {
                        context.timed("runtime: panics", move |context, piece| {
                            panics_of(
                                context.image,
                                input.panics,
                                CheckedElf::Runtime,
                                roots,
                                piece,
                            );
                            Ok(())
                        })
                    }));
                }
            }
            threads
                .into_iter()
                .map(|thread| {
                    thread
                        .join()
                        .unwrap_or_else(|_| Err("a check's thread panicked".into()))
                })
                .collect()
        });
        laps.lap("runtime: the checks, in threads (their span)");
        // The indirect sites the interrupt stacks' and the task stacks'
        // roots take, a part of their own after the stack's.
        let sites = shared.sites(&image, interrupt_check.is_some(), input.policy);
        let pieces = pieces.into_iter().collect::<Result<Vec<Piece>>>()?;
        let mut steps = Vec::new();
        for piece in pieces {
            steps.push(piece.step);
            outcome.absorb(piece.outcome);
        }
        if !sites.is_empty() {
            outcome.add(Part::IndirectSites {
                elf: CheckedElf::Runtime,
                sites: sites.part(),
            });
        }
        laps.lap("runtime: indirect sites");
        laps.extend(steps);
        if self.panics && !outcome.results.iter().any(|(name, _)| name == PANICS) {
            outcome.results.push((
                PANICS.to_owned(),
                missing(
                    "the panic check counts the roots of the stack and interrupts checks, \
                     which do not run"
                        .to_owned(),
                ),
            ));
        }
        if self.placement {
            let result = match (&profile.facts.memory, &profile.facts.placement) {
                (Some(memory), Some(placement)) => ran((|| -> Result<()> {
                    let rom = if placement
                        .interrupt_handlers
                        .contains(&oer_build_chip_facts::HandlerRegion::Rom)
                    {
                        rom_code(parent, input.fs, input.root, profile)?
                    } else {
                        Vec::new()
                    };
                    let contract = crate::placement::Contract {
                        memory,
                        placement,
                        interrupts: profile.facts.interrupts.as_ref(),
                        rom: &rom,
                    };
                    let placement = crate::placement::audit(&contract, input.elf, input.flat)?;
                    outcome.add(Part::Placement { placement });
                    Ok(())
                })()),
                _ => missing(chip("[memory] map or [placement] contract")),
            };
            outcome.results.push((PLACEMENT.to_owned(), result));
            laps.lap("runtime: placement");
        }
        if let Some(audit) = &self.audit {
            let result = ran((|| -> Result<()> {
                audit(&oer_analysis_elf::Executable::read(
                    &input.fs.read(input.elf)?,
                )?)
            })());
            outcome.results.push((AUDIT.to_owned(), result));
            laps.lap("runtime: audit");
        }
        outcome.steps = laps.steps();
        Ok(outcome)
    }

    /// Check a staged boot's bootstrap ELF.
    pub fn bootstrap(
        &self,
        parent: oer_os_process::Parent,
        input: &CheckInput<'_>,
    ) -> Result<CheckOutcome> {
        let outcome = self.bootstrap_parts(parent, input)?;
        outcome.write(input.fs, input.output)?;
        Ok(outcome)
    }

    /// The bootstrap's checks, their parts kept and no report written.
    fn bootstrap_parts(
        &self,
        parent: oer_os_process::Parent,
        input: &CheckInput<'_>,
    ) -> Result<CheckOutcome> {
        let mut laps = oer_build_image_report::steps::Laps::start(input.clock);
        let mut outcome = CheckOutcome::default();
        if !self.stack && !self.frames && !self.panics {
            return Ok(outcome);
        }
        if input.profile.facts.rom.is_none() {
            let missing = CheckResult::MissingContract(format!(
                "soc/espressif/{}/facts names no ROM layer with a [rom] ELF",
                input.profile.facts.id
            ));
            for name in self.requested(CheckedElf::Bootstrap) {
                outcome.results.push((name, missing.clone()));
            }
            return Ok(outcome);
        }
        let image = match crate::stack::Image::read(
            parent,
            input.fs,
            input.root,
            input.profile,
            input.elf,
            crate::stack::Link {
                stage: oer_build_chip_facts::roots::Stage::Bootstrap,
                taken: input.taken,
                installed: input.installed,
            },
        ) {
            Ok(image) => image,
            Err(error) => {
                for name in self.requested(CheckedElf::Bootstrap) {
                    outcome.results.push((
                        name,
                        CheckResult::Failed(format!("the image analysis failed: {error}")),
                    ));
                }
                return Ok(outcome);
            }
        };
        laps.lap("bootstrap: image analysis");
        let mut outcome = self.bootstrap_image(input, image, &mut laps)?;
        outcome.steps = laps.steps();
        Ok(outcome)
    }

    fn bootstrap_image(
        &self,
        input: &CheckInput<'_>,
        mut image: crate::stack::Image,
        laps: &mut oer_build_image_report::steps::Laps<'_>,
    ) -> Result<CheckOutcome> {
        let mut outcome = CheckOutcome {
            sizes: Some(sizes::measure(&image, input.profile)?),
            ..CheckOutcome::default()
        };
        outcome
            .warnings
            .extend(image.not_decoded_warning("bootstrap"));
        laps.lap("bootstrap: sizes");
        if self.frames {
            frames_of(&image, input.policy, CheckedElf::Bootstrap, &mut outcome);
            laps.lap("bootstrap: frames");
        }
        if !self.stack {
            if self.panics {
                outcome.results.push((
                    PANICS.to_owned(),
                    CheckResult::MissingContract(
                        "the panic check counts the roots of the stack check, which does not run"
                            .to_owned(),
                    ),
                ));
            }
            return Ok(outcome);
        }
        let mut stack_roots = None;
        let result = if input.policy.stacks().is_err() {
            CheckResult::MissingContract("the image's stack policy names no stacks".to_owned())
        } else {
            match (|| -> Result<Option<Vec<String>>> {
                let Some(stack) = input.policy.stacks()?.bootstrap_stack else {
                    return Ok(None);
                };
                crate::stack::cores::audit_bootstrap(&image, input.profile)?;
                let handoff = match &stack.handoff {
                    Some(symbol) => {
                        let stage_two = input.stage_two_elf.ok_or(
                            "the bootstrap policy names a handoff, but no stage-two ELF is given",
                        )?;
                        let boot_hart = input
                            .profile
                            .facts
                            .interrupts
                            .as_ref()
                            .ok_or("handoff needs hart geometry")?
                            .boot_hart;
                        input
                            .policy
                            .stack(boot_hart)
                            .ok_or("boot task stack is missing")?;
                        let top = oer_build_chip_profile::policy::StackBounds::runtime(
                            boot_hart,
                            oer_build_chip_facts::stacks::Stack::Main,
                        )
                        .top;
                        let stage_two = input.fs.read(stage_two).map_err(|error| {
                            format!("cannot read {}: {error}", stage_two.display())
                        })?;
                        Some(image.end_path_at_stage_two(symbol, &stage_two, &top)?)
                    }
                    None => None,
                };
                let mut audit = crate::stack::StackAudit::of(
                    input.reviews,
                    &image,
                    input.policy,
                    &[oer_build_chip_profile::policy::StackRoot::bootstrap(stack)?],
                )?;
                outcome
                    .coverage_reviews
                    .extend(audit.coverage.applied.iter().cloned());
                crate::stack::rom::audit_forbidden(
                    &image,
                    forbidden_rom(input.profile),
                    audit.roots(input.policy),
                )?;
                audit.handoff = handoff;
                stack_roots = Some(crate::panics::stack_roots(&image, &audit, input.policy));
                if let Some(measured) = &mut outcome.sizes {
                    for stack in &audit.stacks {
                        sizes::task(measured, &image, stack)?;
                    }
                }
                let mut sites = crate::stack::sites::Report::default();
                for (label, bound) in audit.roots(input.policy) {
                    sites.add(&image, &label, bound);
                }
                outcome.add(Part::MainStacks {
                    elf: CheckedElf::Bootstrap,
                    stacks: audit.record(),
                });
                outcome.add(audit.reachability(&image, input.policy, StackReport::Bootstrap)?);
                // A report beside the stack's; it decides nothing.
                match crate::stack::profile::profiles(&image, &audit.roots(input.policy)) {
                    Ok(profiles) => outcome.add(Part::StackProfiles {
                        stack: StackReport::Bootstrap,
                        profiles,
                    }),
                    Err(error) => outcome.warnings.push(format!(
                        "{}: {error}",
                        StackReport::Bootstrap.profile_file()
                    )),
                }
                outcome.add(Part::IndirectSites {
                    elf: CheckedElf::Bootstrap,
                    sites: sites.part(),
                });
                audit.check().map(Some)
            })() {
                Ok(Some(warnings)) => {
                    outcome.warnings.extend(warnings);
                    CheckResult::Passed
                }
                Ok(None) => CheckResult::MissingContract(
                    "the image's stack policy names no bootstrap stack".to_owned(),
                ),
                Err(error) => CheckResult::Failed(error.to_string()),
            }
        };
        outcome.results.push((STACK.to_owned(), result));
        laps.lap("bootstrap: stack");
        if self.panics {
            let roots = stack_roots.ok_or_else(|| {
                CheckResult::Failed(
                    "the bootstrap stack analysis did not reach its root".to_owned(),
                )
            });
            panics_of(
                &image,
                input.panics,
                CheckedElf::Bootstrap,
                roots,
                &mut outcome,
            );
            laps.lap("bootstrap: panics");
        }
        Ok(outcome)
    }
}

/// Write `bytes` as the file `path` in `fs`, a plain write as
/// `std::fs::write` makes: a new file, or the one already there emptied and
/// written. A directory under the name is refused.
pub(crate) fn write_over(
    fs: &dyn oer_os_files::FileSystem,
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
) -> Result<()> {
    let path = path.as_ref();
    let named = |error: std::io::Error| -> Box<dyn std::error::Error + Send + Sync> {
        format!("{}: {error}", path.display()).into()
    };
    oer_os_files::write(fs, path, bytes.as_ref(), oer_os_files::NEW_FILE_MODE).map_err(named)
}

#[cfg(test)]
mod write_over_tests {
    use oer_os_files::{FileSystem as _, Memory};

    #[test]
    fn a_report_written_again_replaces_the_last_build_s_and_a_new_one_is_created() {
        let fs = Memory::default();
        fs.put(
            "/out/report.txt".as_ref(),
            b"the last build's report, longer",
        )
        .unwrap();
        super::write_over(&fs, "/out/report.txt", b"this build's").unwrap();
        assert_eq!(
            fs.read("/out/report.txt".as_ref()).unwrap(),
            b"this build's"
        );
        super::write_over(&fs, "/out/new.txt", b"first").unwrap();
        assert_eq!(fs.read("/out/new.txt".as_ref()).unwrap(), b"first");
        // A directory under the name is not removed for the report.
        fs.put("/out/held/inner".as_ref(), b"").unwrap();
        assert!(super::write_over(&fs, "/out/held", b"x").is_err());
        assert_eq!(fs.read("/out/held/inner".as_ref()).unwrap(), b"");
    }
}

#[cfg(test)]
mod enforcement_tests {
    use super::*;

    #[test]
    fn constructors_enforce_every_requested_check_and_default_reports() {
        for gates in [
            Gates::all(Required::Product),
            Gates::of(&[Check::Interrupts]),
        ] {
            assert_eq!(gates.enforced, Enforced::All);
        }
        let gates = Gates::default();
        assert_eq!(gates.enforced, Enforced::Reported);
        assert!(gates.requested(CheckedElf::Runtime).is_empty());
        let frames = Gates::of(&[Check::Frames]);
        for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
            assert_eq!(frames.requested(elf), [FRAMES]);
            assert!(
                Gates::all(Required::Diagnostic)
                    .requested(elf)
                    .contains(&FRAMES.to_owned())
            );
        }
    }

    #[test]
    fn only_enforces_the_named_checks_and_never_the_audit() {
        for (check, name) in [
            (Check::Frames, FRAMES),
            (Check::Stack, STACK),
            (Check::Interrupts, INTERRUPTS),
            (Check::Placement, PLACEMENT),
            (Check::Panics, PANICS),
            (Check::Copies, COPIES),
            (Check::Futures, FUTURES),
            (Check::Polls, POLLS),
        ] {
            let enforced = Enforced::Only([check].into());
            for requested in [
                FRAMES, STACK, INTERRUPTS, PLACEMENT, PANICS, COPIES, FUTURES, POLLS, AUDIT,
            ] {
                assert_eq!(enforced.requires(requested), requested == name);
                assert!(Enforced::All.requires(requested));
                assert!(!Enforced::Reported.requires(requested));
            }
        }
        assert!(!Enforced::Only(BTreeSet::new()).requires(AUDIT));
    }

    #[test]
    fn a_board_is_refused_an_image_by_each_check_but_the_panic_budgets() {
        let board = Enforced::for_a_board();
        for name in [FRAMES, STACK, INTERRUPTS, PLACEMENT, COPIES, FUTURES, POLLS] {
            assert!(board.requires(name), "{name}");
        }
        assert!(!board.requires(PANICS));
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::CheckOutcome;
    use oer_build_image_report::{CheckedElf, Part};

    fn sites(elf: CheckedElf) -> Part {
        Part::IndirectSites {
            elf,
            sites: oer_build_image_report::sites::IndirectSites::default(),
        }
    }

    /// The pieces of the threaded checks are absorbed in the threads'
    /// order and the runtime's indirect sites added after them all; the
    /// parts still stand in the record's order.
    #[test]
    fn absorbed_and_added_parts_stand_at_their_places() {
        let mut copies = CheckOutcome::default();
        copies.add(Part::Copies {
            copies: oer_build_image_report::copies::Copies {
                entries: Vec::new(),
                roots: None,
                sites: Vec::new(),
                paths: Vec::new(),
            },
        });
        let mut outcome = CheckOutcome::default();
        outcome.add(sites(CheckedElf::Bootstrap));
        outcome.absorb(copies);
        outcome.add(sites(CheckedElf::Runtime));
        let files: Vec<&str> = outcome.parts.iter().map(Part::file).collect();
        assert_eq!(
            files,
            [
                "runtime-indirect-sites.txt",
                "runtime-copies.txt",
                "bootstrap-indirect-sites.txt",
            ]
        );
    }
}
