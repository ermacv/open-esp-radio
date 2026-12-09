//! The one image pipeline: `build(ImageSpec) -> ImageBundle`.
//!
//! Every firmware image of the repository, each a HIL image class, is built
//! here by the [`staged`] pipeline: the ESP-IDF bootloader loads the platform
//! bootstrap, which stages the packed runtime into PSRAM. [`esp_idf`] builds
//! the firmware catalog's ESP-IDF images (vendor references and peers) and
//! bundles them with their own bootloader.
//!
//! The pipeline compiles with the image compiler of `oer-image-toolchain` under the
//! image's stack policy (its move limit and stack reserves), run the
//! [`Gates`] the caller requests (the binary analyses of
//! `oer-tools-image-checks`: stacks, interrupts, placement), and encode
//! the complete flash contents at build time with the `espflash` library:
//! the application, the bootloader, the partition table and the OTA
//! selection, at the offsets of the chip's [`FlashMap`]. A flash only writes
//! a bundle's files (`ImageBundle::segments`).
#![expect(
    clippy::use_debug,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_in_result,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "host tool: the rule covers the code an image reaches"
)]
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
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

mod around;
pub mod build_log;
pub mod cargo;
pub mod compiler;
pub mod console;
mod critical_section;
pub mod encode;
pub mod esp_idf;
pub mod exclusion;
mod harts;
mod hot;
pub mod images;
mod installed_trap;
pub mod instrumentation;
mod irq_stack;
mod large_values;
mod manifest;
pub mod panic_budget;
pub mod probe;
pub mod sizes;
pub mod staged;
mod strict;
mod taken;
pub mod target_features;
pub mod task_stack;
mod test_support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
};

pub use build_log::{BuildLog, BuildStepFailed};

pub use cargo::LAYOUT_SEED_ENV;
pub use oer_chips_family_facts::{Boot, FlashMap};
use oer_tools_chip_profile::policy::StackPolicy;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

use oer_tools_image_bundle::{CheckRecord, CheckResult, CheckedElf};
pub use oer_tools_image_checks::{Check, CheckInput, CheckOutcome, Enforced, Gates};

/// What an image's code is optimised for: the product's size, or speed
/// (level 3). Each is a Cargo profile of the root `Cargo.toml`; the speed
/// profile inherits the size profile and differs in its level alone.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Level {
    #[default]
    Size,
    Speed,
}

impl Level {
    /// The level's Cargo profile.
    pub const fn profile(self) -> &'static str {
        match self {
            Self::Size => "firmware",
            Self::Speed => "firmware-speed",
        }
    }

    /// The level's name, as `cargo fw build --level` takes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Speed => "speed",
        }
    }
}

/// What to build.
pub struct ImageSpec {
    /// Whether this build may be flashed or is only for analysis.
    pub purpose: oer_tools_image_bundle::Purpose,
    /// The tree the image is built from: a checkout or a worktree.
    pub root: PathBuf,
    /// The chip id; its profile names the boot kind and the flash map.
    pub chip: String,
    pub application: Application,
    /// The image's stack policy (`stack.toml`), relative to `root`.
    pub stack_policy: PathBuf,
    /// The seed the runtime's code and read-only data are shuffled by;
    /// `None` keeps the linker's natural order.
    pub layout_seed: Option<NonZeroU32>,
    /// Variables the runtime's Cargo build sets (`Some`) or removes
    /// (`None`); the bootstrap's build removes every one.
    pub runtime_environment: Vec<(String, Option<String>)>,
    /// The bundle's directory; every build of an image has its own. The
    /// compile cache is `root`'s own [`compile_cache`].
    pub output: PathBuf,
    /// The checks to run; `None` runs none.
    pub checks: Option<Gates>,
    /// What the image's code is optimised for.
    pub level: Level,
}

/// The application crate of an image, a member of the root's one
/// workspace, whose `Cargo.lock` every image resolves against.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Application {
    pub package: String,
    pub binary: String,
    pub features: Vec<String>,
    pub default_features: bool,
}

impl Application {
    /// Cargo's feature arguments for this application.
    fn feature_arguments(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        if !self.default_features {
            arguments.push("--no-default-features".to_owned());
        }
        if !self.features.is_empty() {
            arguments.push("--features".to_owned());
            arguments.push(self.features.join(","));
        }
        arguments
    }
}

/// Build `spec`: the staged pipeline of its chip, with the instrumentation
/// classes and the task-stack declaration its application makes.
pub fn build(
    parent: oer_tools_os_process::Parent,
    spec: &ImageSpec,
) -> Result<oer_tools_image_bundle::ImageBundle> {
    let profile = profile(&oer_tools_os_durable::Host, &spec.root, &spec.chip)?;
    let instrumentation =
        instrumentation::Instrumentation::declared(parent, &spec.root, &spec.application)?;
    let task_stack = task_stack::declared(parent, &spec.root, &spec.application.package)?;
    let critical_section_hart =
        critical_section::declared(parent, &spec.root, &spec.application.package, &profile)?;
    let harts = harts::declared(parent, &spec.root, &spec.application, &profile)?;
    let irq_stacks = irq_stack::declared(parent, &spec.root, &spec.application.package, &profile)?;
    let panics = panic_budget::declared(parent, &spec.root, &spec.application.package)?;
    let hot = hot::declared(parent, &spec.root, &spec.application.package)?;
    let installed = installed_trap::declared(parent, &spec.root, &spec.application.package)?;
    // The bundle's output is this build's alone; the host's file system
    // holds it.
    let lease = exclusion::lease(&spec.output)?;
    staged::build(
        parent,
        &oer_tools_os_durable::Host,
        lease,
        spec,
        &profile,
        staged::Declared {
            instrumentation: &instrumentation,
            task_stack,
            critical_section_hart,
            harts: &harts,
            irq_stacks: &irq_stacks,
            installed: &installed,
            panics: &panics,
            hot,
        },
        |input, bundle| staged::cargo(parent, input, bundle),
    )
}

/// A runtime check that produces no image for the link-time gates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeCheck {
    Types,
    Clippy,
}

impl RuntimeCheck {
    pub fn subcommand(self) -> &'static str {
        match self {
            Self::Types => "check",
            Self::Clippy => "clippy",
        }
    }
}

/// Check the runtime of `spec` against the committed pins with the
/// image build's target, features and compiler configuration, without code
/// generation, in its compile cache. Lints that need monomorphization
/// (`large_assignments`) and the link-time gates still need [`build`].
pub fn check(
    parent: oer_tools_os_process::Parent,
    spec: &ImageSpec,
    check: RuntimeCheck,
) -> Result<()> {
    // A type check makes no ELF: a requested check would pass unexamined.
    if spec.checks.is_some() {
        return Err("a runtime check builds no image; its gates need a build".into());
    }
    let profile = profile(&oer_tools_os_durable::Host, &spec.root, &spec.chip)?;
    let harts = harts::declared(parent, &spec.root, &spec.application, &profile)?;
    let policy = StackPolicy::load(
        &oer_tools_os_durable::Host,
        &spec.root.join(&spec.stack_policy),
    )?
    .for_image(&harts)?;
    let instrumentation =
        instrumentation::Instrumentation::declared(parent, &spec.root, &spec.application)?;
    let cache = compile_cache(&spec.root, &instrumentation);
    // The image linker the flags name is this checkout's.
    let cache_lock = crate::compiler::lock_compile_cache(&cache)?;
    let mut command = runtime_command(
        parent,
        spec,
        &profile,
        check.subcommand(),
        &policy,
        &instrumentation,
    )?;
    command.env("CARGO_TARGET_DIR", &cache);
    cargo::ensure_fetched(parent, &spec.root)?;
    // Through the shared runner, so a caller's output policy (xtask logs
    // child output by default) applies to the type check too.
    oer_tools_os_process::run(parent, &mut command).map_err(|error| {
        format!(
            "the {} runtime {} failed: {error}",
            spec.application.package,
            check.subcommand()
        )
    })?;
    if let Some(line) = cache_lock
        .release_beside()
        .report("the runtime type check is done")
    {
        eprintln!("warning: {line}");
    }
    Ok(())
}

/// The profile of `chip` at `root` in `fs`, which must name its flash map.
pub fn profile(
    fs: &dyn oer_tools_os_durable::FileSystem,
    root: &Path,
    chip: &str,
) -> Result<oer_tools_chip_profile::Profile> {
    let profile = oer_tools_chip_profile::Profile::load(fs, root, chip)?;
    if profile.facts.flash.is_none() {
        return Err(
            format!("chips/{chip}/facts/chip.toml names no [flash] map for its images").into(),
        );
    }
    Ok(profile)
}

/// The Cargo `subcommand` (`build`, `check` or `clippy`) of `spec`'s runtime with the
/// image compiler of `policy` and the classes of `instrumentation`: the
/// application package for the chip's target with the firmware profile, its
/// features alone, against the committed pins.
fn runtime_command(
    parent: oer_tools_os_process::Parent,
    spec: &ImageSpec,
    profile: &oer_tools_chip_profile::Profile,
    subcommand: &str,
    policy: &StackPolicy,
    instrumentation: &instrumentation::Instrumentation,
) -> Result<oer_tools_os_process::Program> {
    let application = &spec.application;
    let mut command = cargo::command(parent);
    command
        .current_dir(&spec.root)
        .arg(subcommand)
        .args([
            "--locked",
            "-p",
            &application.package,
            "--bin",
            &application.binary,
        ])
        .args([
            "--profile",
            spec.level.profile(),
            "--target",
            &profile.facts.rust_target,
        ])
        .args(application.feature_arguments())
        .env("CARGO_INCREMENTAL", "0");
    for (name, value) in &spec.runtime_environment {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    if let Some(seed) = spec.layout_seed {
        command.env(LAYOUT_SEED_ENV, seed.to_string());
    }
    link_inputs(&mut command, profile);
    crate::compiler::configure(
        parent,
        &mut command,
        &crate::compiler::of_policy(
            policy,
            instrumentation,
            &spec.root,
            &linker_cache(&spec.root),
            &profile.facts.rust_target,
            crate::target_features::TargetFeatures::of(
                &profile.facts.isa,
                &profile.facts.rust_target,
            )?,
        ),
    )?;
    runtime_link(&mut command, spec)?;
    Ok(command)
}

/// Hand the image linker the chip's runtime layout of an image on the
/// application entry, whose build script names no chip: the arguments a
/// chip's layout crate prints for a probe or the bootstrap.
fn runtime_link(command: &mut oer_tools_os_process::Program, spec: &ImageSpec) -> Result<()> {
    let entry_feature = format!("oer/{}", spec.chip);
    if !spec.application.features.contains(&entry_feature) {
        return Ok(());
    }
    // The environment a build script of the image would read: the
    // command's own, which the stack policy and the layout seed set, before
    // the inherited one.
    let environment: Vec<(String, Option<String>)> = command
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let variable = |name: &str| match environment.iter().find(|(key, _)| key == name) {
        Some((_, value)) => value.clone(),
        None => std::env::var(name).ok(),
    };
    let arguments = match spec.chip.as_str() {
        "esp32s31" => oer_chips_esp32s31_platform_layout::build::runtime_link_arguments(&variable)
            .map_err(|error| format!("{}: {error}", spec.chip))?,
        chip => return Err(format!("no runtime layout of chip `{chip}`").into()),
    };
    let path = spec
        .root
        .join("target/fw/runtime-link")
        .join(format!("{}.args", spec.application.package));
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
    }
    std::fs::write(&path, arguments.join("\n"))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    command.env(oer_tools_image_checks::linker::RUNTIME_LINK_ENV, &path);
    Ok(())
}

/// Hand the image linker what it holds the link's inputs against: the
/// input sections the chip's staged boot zeroes, which it refuses
/// initialized bytes in, and the harts' ISA, which every object's declared
/// architecture is held against.
pub(crate) fn link_inputs(
    command: &mut oer_tools_os_process::Program,
    profile: &oer_tools_chip_profile::Profile,
) {
    command.env(crate::compiler::ZEROED_INPUTS_ENV, profile.zeroed_inputs());
    command.env(
        oer_tools_image_checks::linker::HARTS_ISA_ENV,
        &profile.facts.isa,
    );
}

/// The host's directory of the image build slots
/// ([`crate::compiler::host_build_root`]).
pub fn host_build_root() -> Result<PathBuf> {
    crate::compiler::host_build_root()
}

/// The firmware compile cache of the checkout at `root` for images built
/// with `instrumentation` ([`crate::compiler::compile_cache`]); a build
/// holds [`crate::compiler::lock_compile_cache`] from its Cargo run until
/// its ELF and dependency information are copied out.
pub fn compile_cache(root: &Path, instrumentation: &instrumentation::Instrumentation) -> PathBuf {
    crate::compiler::compile_cache(root, instrumentation)
}

/// The target directory of the image linker of the checkout at `root`;
/// its path is part of every image's encoded rustflags.
pub(crate) fn linker_cache(root: &Path) -> PathBuf {
    crate::compiler::linker_target(root)
}

pub use crate::compiler::seed_build_cache;

/// The output of `command`, a program that ends by itself, without
/// interpreting its status: its standard input closed, both outputs read
/// whole.
pub(crate) fn output(
    parent: oer_tools_os_process::Parent,
    command: &mut oer_tools_os_process::Program,
) -> Result<std::process::Output> {
    use oer_tools_os_process::Stream;
    command
        .stdin(Stream::null())
        .stdout(Stream::piped())
        .stderr(Stream::piped());
    oer_tools_os_process::owned::Child::spawn(parent, command)?
        .wait_with_output_until(oer_tools_os_process::deadline::Deadline::never())
}

/// The mode of a new file of the compile cache: its owner's alone.
const CACHE_FILE_MODE: u32 = 0o600;

/// Copy `source` to `target` in `fs` unless `target` already holds the same
/// bytes, so that an unchanged file keeps the timestamp Cargo compares. A
/// changed one is written plainly, a new file at [`CACHE_FILE_MODE`]; one
/// cut short differs from `source` and is written again by the next build.
fn replace_if_changed(
    fs: &dyn oer_tools_os_durable::FileSystem,
    source: &Path,
    target: &Path,
) -> Result<()> {
    let bytes = fs.read(source)?;
    if fs.read(target).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    oer_tools_os_durable::write(fs, target, &bytes, CACHE_FILE_MODE)
        .map_err(|error| format!("{}: {error}", target.display()).into())
}

/// What `path` itself names, without following a link: `None` when nothing
/// is there (`ENOENT`, such as an entry removed since it was listed); any
/// other error stays the error, as [`oer_tools_os_durable::FileSystem::kind`]
/// answers for what a link names.
pub(crate) fn entry_kind(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &Path,
) -> std::io::Result<Option<oer_tools_os_durable::Kind>> {
    match fs.symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.kind)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Write `bytes` as the new file `path` in `fs`: a file of a build's
/// emptied output, so one already there is refused.
pub(crate) fn write_new(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &Path,
    bytes: &[u8],
) -> Result<()> {
    fs.create_new(path, oer_tools_os_durable::NEW_FILE_MODE)?
        .write_all(bytes)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

/// Write `bytes` as the file `path` in `fs`, a plain write as
/// `std::fs::write` makes: a new file, or the one already there emptied and
/// written.
pub(crate) fn write_over(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &Path,
    bytes: &[u8],
) -> Result<()> {
    oer_tools_os_durable::write(fs, path, bytes, oer_tools_os_durable::NEW_FILE_MODE)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

/// Copy the compiled `source` out of the compile cache, which a later build
/// may overwrite, to `output/name`.
fn snapshot(source: &Path, output: &Path, name: &str) -> Result<PathBuf> {
    if !source.is_file() {
        return Err(format!("the build left no {name}: {}", source.display()).into());
    }
    let destination = output.join(name);
    std::fs::copy(source, &destination)?;
    Ok(destination)
}

#[cfg(test)]
mod tests;

/// Fold the outcome of the checks of `elf` into `bundle`: every requested
/// check's result into its `checks` record, the reports, summaries and
/// warnings beside it. A requested check without a result, or with one that
/// does not pass, fails the build if it is enforced (a warning otherwise),
/// after the results are written to
/// [`files::CHECKS`](oer_tools_image_bundle::files::CHECKS) in its directory in `fs`. An image
/// that declares its task stacks proven (`enforce_stack`) is also held to its
/// stack check.
pub(crate) fn apply_outcome(
    fs: &dyn oer_tools_os_durable::FileSystem,
    checks: &Gates,
    elf: CheckedElf,
    outcome: CheckOutcome,
    bundle: &mut oer_tools_image_bundle::ImageBundle,
    enforce_stack: bool,
) -> Result<()> {
    let mut failed = Vec::new();
    for name in checks.requested(elf) {
        let result = outcome
            .results
            .iter()
            .find(|(check, _)| *check == name)
            .map(|(_, result)| result.clone())
            .unwrap_or_else(|| CheckResult::Failed("the check produced no result".to_owned()));
        if let CheckResult::NotApplicable(reason) = &result {
            bundle
                .warnings
                .push(format!("check `{name}` does not apply: {reason}"));
        }
        if !result.passes() {
            if checks.enforced.requires(&name)
                || (enforce_stack && name == oer_tools_image_checks::STACK)
            {
                failed.push(format!("{name} ({elf:?}): {result}"));
            } else {
                bundle.warnings.push(format!(
                    "check `{name}` ({elf:?}) did not pass (reported only): {result}"
                ));
            }
        }
        bundle.checks.push(CheckRecord {
            elf,
            check: name,
            result,
        });
    }
    bundle.reports.extend(outcome.reports);
    bundle.rom_summaries.extend(outcome.rom_summaries);
    bundle.coverage_reviews.extend(outcome.coverage_reviews);
    bundle.warnings.extend(outcome.warnings);
    if failed.is_empty() {
        return Ok(());
    }
    let mut checks = serde_json::to_vec_pretty(&bundle.checks)?;
    checks.push(b'\n');
    write_over(
        fs,
        &bundle.path(oer_tools_image_bundle::files::CHECKS),
        &checks,
    )?;
    Err(format!("requested checks did not pass: {}", failed.join("; ")).into())
}
