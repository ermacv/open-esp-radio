#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! An image's record: everything the image pipeline's checks and reports
//! know about one image build, one typed value, written beside the image as
//! [`FILE`]. What it holds:
//!
//! - the build's provenance;
//! - the memory of each ELF, as the checks measure it ([`memory`]);
//! - the analysis: each gate with its verdict and the warnings the checks
//!   passed with, or why the image was not analysed;
//! - the time each step of the build took ([`steps`]).
//!
//! The image pipeline writes it. The size comparison (`cargo fw sizes`)
//! reads it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Append a line to the `String` `out`: what `writeln!` does to one, which
/// cannot fail.
macro_rules! push_line {
    ($out:expr, $($arg:tt)*) => {{
        $out.push_str(&format!($($arg)*));
        $out.push('\n');
    }};
}

pub mod copies;
pub mod harts;
pub mod hot;
pub mod interrupts;
pub mod masks;
pub mod memory;
pub mod panics;
pub mod placement;
pub mod sites;
pub mod stack;
pub mod steps;

pub use oer_tools_image_bundle::{CheckResult, CheckedElf, Purpose};

/// The record's file name, beside the image's bundle.
pub const FILE: &str = "report.json";
/// The record's format; a reader refuses another.
pub const SCHEMA: u32 = 2;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// One image build's record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema: u32,
    pub provenance: Provenance,
    pub memory: Sizes,
    pub analysis: Analysis,
    /// The time each step of the build took, in the order they ended
    /// ([`steps`]); none for a record a size refresh rewrote.
    pub steps: Vec<steps::Step>,
}

/// What the image was built from and with.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub commit: String,
    pub dirty: bool,
    pub rustc: String,
    pub chip: String,
    pub package: String,
    pub binary: String,
    pub target: String,
    pub profile: String,
    pub profile_settings: String,
    pub features: Vec<String>,
    pub default_features: bool,
    /// The instrumentation classes the build compiled, by name, from the
    /// package's declaration and the features it enabled.
    pub instrumentation: Vec<String>,
    pub purpose: Purpose,
    pub layout_seed: Option<u32>,
    /// Values may contain stand credentials: record digests, never plaintext.
    pub configuration_sha256: BTreeMap<String, Option<String>>,
    pub stack_policy: String,
    pub stack_policy_sources: BTreeMap<String, String>,
    /// Actual compiler flags set on each Cargo command, with the checkout
    /// prefix normalized so two checkouts can be compared.
    pub flags: BTreeMap<String, BTreeMap<String, String>>,
}

/// The memory of the image's ELF files and the sizes of its files.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sizes {
    /// The type inventory's threshold ([`memory::TYPE_MIN_BYTES`]) the
    /// measurements were taken with.
    pub type_min_bytes: u64,
    pub elfs: BTreeMap<String, memory::Measurements>,
    pub image_files: BTreeMap<String, u64>,
    pub embedded_payloads: Vec<EmbeddedPayload>,
}

/// A byte-verified copy of a payload already measured through its own ELF.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedPayload {
    pub source_file: String,
    pub elf: String,
    pub section: String,
    pub address: u64,
    pub bytes: u64,
    pub sha256: String,
}

/// The analysis of the image: each gate's verdict and the warnings the
/// checks passed with; or none, and why (a record a size refresh rewrites
/// from an old build has its memory alone).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", tag = "state")]
pub enum Analysis {
    Analyzed(Analyzed),
    NotAnalyzed { reason: String },
}

/// What the checks of an analysed image found.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Analyzed {
    /// Every requested check of every ELF, in the order they ran.
    pub gates: Vec<Gate>,
    /// What the checks passed with: partial or conditional bounds,
    /// frames above their limit, budgets to lower.
    pub warnings: Vec<String>,
    /// What the checks found that a report shows, each part its report's,
    /// in the order the checks made them.
    pub parts: Vec<Part>,
}

/// A part of the analysis: what one text report beside the image prints
/// ([`Part::file`], [`Part::render`]).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "part", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Part {
    /// What makes up each bound of one stack report.
    StackProfiles {
        stack: StackReport,
        profiles: stack::Profiles,
    },
    /// One ELF's recorded frames against the move limit.
    Frames {
        elf: CheckedElf,
        frames: stack::Frames,
    },
    /// Which observed functions one stack report's roots reach.
    Reachability {
        stack: StackReport,
        reachability: stack::Reachability,
    },
    /// One ELF's task stacks.
    TaskStacks {
        elf: CheckedElf,
        stacks: stack::TaskStacks,
    },
    /// The runtime's critical section confined to one hart.
    CriticalSection { section: harts::CriticalSection },
    /// The runtime's cores and their stacks.
    Cores { cores: harts::Cores },
    /// The runtime's instructions that mask interrupts.
    Masks { masks: masks::Masks },
    /// The runtime's longest stretches.
    Stretches { stretches: masks::Stretches },
    /// The indirect sites one ELF's roots take.
    IndirectSites {
        elf: CheckedElf,
        sites: sites::IndirectSites,
    },
    /// The panic sites one ELF's roots reach.
    Panics {
        elf: CheckedElf,
        panics: panics::Panics,
    },
    /// The runtime's memory copy call sites.
    Copies { copies: copies::Copies },
    /// The runtime's hot code calling cold, and SRAM code nothing hot
    /// reaches.
    HotReach { reach: hot::HotReach },
    /// The runtime's placement against the chip's contract.
    Placement { placement: placement::Placement },
    /// The bootstrap's cache-off placement.
    BootstrapPlacement {
        placement: placement::BootstrapPlacement,
    },
    /// The bootstrap's application image as the vendor's loader maps it.
    BootstrapLoader { loader: placement::BootstrapLoader },
    /// The runtime's interrupt stacks.
    /// Boxed: by far the largest part.
    InterruptStack {
        stack: Box<interrupts::InterruptStack>,
    },
    /// The runtime's interrupt code's placement. Boxed: the second largest
    /// part.
    InterruptPlacement {
        placement: Box<interrupts::InterruptPlacement>,
    },
}

/// The stacks a stack report covers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StackReport {
    /// The runtime's task stacks.
    Runtime,
    /// The bootstrap's stack.
    Bootstrap,
    /// The interrupt levels and the exception of each hart.
    Interrupt,
}

impl StackReport {
    /// The name of the report of the stacks' profiles.
    pub fn profile_file(self) -> &'static str {
        match self {
            Self::Runtime => "runtime-stack-profile.txt",
            Self::Bootstrap => "bootstrap-stack-profile.txt",
            Self::Interrupt => "interrupt-stack-profile.txt",
        }
    }

    /// The name of the report of what the stacks' roots reach.
    pub fn reachability_file(self) -> &'static str {
        match self {
            Self::Runtime => "runtime-reachability.txt",
            Self::Bootstrap => "bootstrap-reachability.txt",
            Self::Interrupt => "interrupt-reachability.txt",
        }
    }
}

/// The name of the report of `elf`'s recorded frames.
pub fn frames_file(elf: CheckedElf) -> &'static str {
    match elf {
        CheckedElf::Runtime => "runtime-frames.txt",
        CheckedElf::Bootstrap => "bootstrap-frames.txt",
    }
}

/// The name of the report of `elf`'s panic sites.
pub fn panics_file(elf: CheckedElf) -> &'static str {
    match elf {
        CheckedElf::Runtime => "runtime-panics.txt",
        CheckedElf::Bootstrap => "bootstrap-panics.txt",
    }
}

/// The name of the report of `elf`'s task stacks.
pub fn task_stacks_file(elf: CheckedElf) -> &'static str {
    match elf {
        CheckedElf::Runtime => "runtime-stack.txt",
        CheckedElf::Bootstrap => "bootstrap-stack.txt",
    }
}

impl Part {
    /// The name of the text report the part prints.
    pub fn file(&self) -> &'static str {
        match self {
            Self::StackProfiles { stack, .. } => stack.profile_file(),
            Self::Frames { elf, .. } => frames_file(*elf),
            Self::Reachability { stack, .. } => stack.reachability_file(),
            Self::TaskStacks { elf, .. } => task_stacks_file(*elf),
            Self::CriticalSection { .. } => "critical-section.txt",
            Self::Cores { .. } => "cores.txt",
            Self::Masks { .. } => "interrupt-masks.txt",
            Self::Stretches { .. } => "runtime-stretches.txt",
            Self::IndirectSites { elf, .. } => match elf {
                CheckedElf::Runtime => "runtime-indirect-sites.txt",
                CheckedElf::Bootstrap => "bootstrap-indirect-sites.txt",
            },
            Self::Panics { elf, .. } => panics_file(*elf),
            Self::Copies { .. } => "runtime-copies.txt",
            Self::HotReach { .. } => "runtime-hot-reach.txt",
            Self::Placement { .. } => "placement.txt",
            Self::BootstrapPlacement { .. } => "bootstrap-placement.txt",
            Self::BootstrapLoader { .. } => "bootstrap-loader.txt",
            Self::InterruptStack { .. } => "interrupt-stack.txt",
            Self::InterruptPlacement { .. } => "interrupt-placement.txt",
        }
    }

    /// The text of the part's report.
    pub fn render(&self) -> String {
        match self {
            Self::StackProfiles { profiles, .. } => profiles.render(),
            Self::Frames { frames, .. } => frames.render(),
            Self::Reachability { reachability, .. } => reachability.render(),
            Self::TaskStacks { stacks, .. } => stacks.render(),
            Self::CriticalSection { section } => section.render(),
            Self::Cores { cores } => cores.render(),
            Self::Masks { masks } => masks.render(),
            Self::Stretches { stretches } => stretches.render(),
            Self::IndirectSites { sites, .. } => sites.render(),
            Self::Panics { panics, .. } => panics.render(),
            Self::Copies { copies } => copies.render(),
            Self::HotReach { reach } => reach.render(),
            Self::Placement { placement } => placement.render(),
            Self::BootstrapPlacement { placement } => placement.render(),
            Self::BootstrapLoader { loader } => loader.render(),
            Self::InterruptStack { stack } => stack.render(),
            Self::InterruptPlacement { placement } => placement.render(),
        }
    }
}

impl Analyzed {
    /// What a build prints to warn its reader: each gate that does not
    /// apply or that did not pass and reports only, then the warnings the
    /// checks passed with.
    pub fn warnings(&self) -> Vec<String> {
        self.gates
            .iter()
            .filter_map(|gate| match &gate.verdict {
                Verdict::Passed(Pass::NotApplicable(reason)) => {
                    Some(format!("check `{}` does not apply: {reason}", gate.check))
                }
                Verdict::ReportOnly(_) => Some(format!(
                    "check `{}` ({:?}) did not pass (reported only): {}",
                    gate.check,
                    gate.elf,
                    gate.verdict.result()
                )),
                Verdict::Passed(Pass::Holds) | Verdict::Refused(_) => None,
            })
            .chain(self.warnings.iter().cloned())
            .collect()
    }
}

/// One requested check of one ELF and its verdict.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gate {
    pub elf: CheckedElf,
    pub check: String,
    pub verdict: Verdict,
}

/// Whether a check that does not pass stops the build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Enforcement {
    Enforced,
    ReportedOnly,
}

/// A gate's verdict.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "verdict", content = "result")]
pub enum Verdict {
    /// The check passed.
    Passed(Pass),
    /// The check did not pass and is enforced: the build failed.
    Refused(Finding),
    /// The check did not pass and reports only.
    ReportOnly(Finding),
}

/// How a check passed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "result", content = "reason")]
pub enum Pass {
    /// The image holds the property.
    Holds,
    /// The property does not apply to this image, for the reason given.
    NotApplicable(String),
}

/// Why a check did not pass.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "result", content = "reason")]
pub enum Finding {
    /// The check ran and the image does not hold the property.
    Failed(String),
    /// The chip data or policy the check needs is absent.
    MissingContract(String),
}

impl Verdict {
    /// The verdict of a check's `result` under `enforcement`.
    pub fn of(result: CheckResult, enforcement: Enforcement) -> Self {
        let finding = match result {
            CheckResult::Passed => return Self::Passed(Pass::Holds),
            CheckResult::NotApplicable(reason) => return Self::Passed(Pass::NotApplicable(reason)),
            CheckResult::Failed(reason) => Finding::Failed(reason),
            CheckResult::MissingContract(what) => Finding::MissingContract(what),
        };
        match enforcement {
            Enforcement::Enforced => Self::Refused(finding),
            Enforcement::ReportedOnly => Self::ReportOnly(finding),
        }
    }

    /// What the check found.
    pub fn result(&self) -> CheckResult {
        match self {
            Self::Passed(Pass::Holds) => CheckResult::Passed,
            Self::Passed(Pass::NotApplicable(reason)) => CheckResult::NotApplicable(reason.clone()),
            Self::Refused(finding) | Self::ReportOnly(finding) => match finding {
                Finding::Failed(reason) => CheckResult::Failed(reason.clone()),
                Finding::MissingContract(what) => CheckResult::MissingContract(what.clone()),
            },
        }
    }
}

impl Report {
    /// The record of `directory` in `fs`, refused where its format is not
    /// this reader's.
    pub fn read(fs: &dyn oer_tools_os_durable::FileSystem, directory: &Path) -> Result<Self> {
        Self::from_bytes(&fs.read(&directory.join(FILE))?)
    }

    /// The record `bytes` hold, refused where its format is not this
    /// reader's or it measures no ELF.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes)?;
        if value.get("schema").and_then(serde_json::Value::as_u64) != Some(u64::from(SCHEMA)) {
            return Err(format!(
                "the image record's format is not {SCHEMA}; rebuild the image or refresh its \
                 record with cargo fw sizes-refresh"
            )
            .into());
        }
        let report: Self = serde_json::from_value(value)?;
        if report.memory.type_min_bytes != memory::TYPE_MIN_BYTES {
            return Err("the image record's type inventory threshold is not this reader's".into());
        }
        if report.memory.elfs.is_empty() {
            return Err("the image record measures no ELF".into());
        }
        Ok(report)
    }

    /// What a build prints to warn its reader ([`Analyzed::warnings`]);
    /// nothing for a record not analysed.
    pub fn warnings(&self) -> Vec<String> {
        match &self.analysis {
            Analysis::Analyzed(analyzed) => analyzed.warnings(),
            Analysis::NotAnalyzed { .. } => Vec::new(),
        }
    }

    /// The record's bytes as [`FILE`] holds them: pretty JSON and a line end.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests;
