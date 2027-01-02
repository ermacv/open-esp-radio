//! The links of a chip's staged images: what a build script prints for the
//! binary it links and what the image pipeline hands the image linker.
//!
//! Each stage links with its entry script (`runtime.x`, `bootstrap.x`) and
//! its module's part (`module.x`), all rendered from the facts
//! ([`crate::script`]) where the link is made: a build script's `OUT_DIR`,
//! or the directory the image pipeline names. A runtime's link adds its image's two parts
//! (`image.x`, `link.x`, [`crate::parts`]), which the image linker writes
//! beside its specification before each link: no value enters the link as
//! a `--defsym`.

extern crate std;

use crate::StagedLayout;
use crate::parts::{Datum, HartStacks, Source};
use alloc::{format, string::String, vec::Vec};
use oer_build_chip_facts::Vectors;
use oer_build_chip_facts::sections::Layout;
use oer_build_chip_facts::stacks::{
    Stack, region_environment, section_environment, size_environment,
};
use oer_build_chip_facts::{RuntimeRegion, StandardSection};
use std::{
    boxed::Box,
    error::Error,
    path::{Path, PathBuf},
    println,
};

/// A link's failure, as a build script reports it.
pub type LinkResult<T> = core::result::Result<T, Box<dyn Error>>;

/// The repository's root, from this crate's place in it.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What linking a binary of a layout takes: its linker arguments and search
/// directories, and the files and environment variables a build script
/// reruns on. A build script prints it ([`Link::print`]); the image
/// pipeline hands its arguments to the image linker
/// ([`Link::linker_arguments`]).
#[derive(Debug, Default)]
pub struct Link {
    arguments: Vec<String>,
    search: Vec<PathBuf>,
    files: Vec<PathBuf>,
    variables: Vec<String>,
}

impl Link {
    /// The build script's directives for binary `bin`.
    #[expect(
        clippy::print_stdout,
        reason = "the directives it prints are the build script's output to Cargo"
    )]
    pub fn print(&self, bin: &str) {
        for file in &self.files {
            println!("cargo:rerun-if-changed={}", file.display());
        }
        for variable in &self.variables {
            println!("cargo:rerun-if-env-changed={variable}");
        }
        for directory in &self.search {
            println!("cargo:rustc-link-search={}", directory.display());
        }
        for argument in &self.arguments {
            println!("cargo:rustc-link-arg-bin={bin}={argument}");
        }
    }

    /// The linker's arguments alone, the search directories as `-L`.
    pub fn linker_arguments(&self) -> Vec<String> {
        self.search
            .iter()
            .map(|directory| format!("-L{}", directory.display()))
            .chain(self.arguments.iter().cloned())
            .collect()
    }
}

/// The name of the entry script of the runtime, which the image linker
/// recognizes a runtime's link by.
pub const RUNTIME_SCRIPT: &str = "runtime.x";

/// The name of the bootstrap's entry script.
pub const BOOTSTRAP_SCRIPT: &str = "bootstrap.x";

/// The module layer among a chip's tracked facts files and the module's
/// name, its file stem.
pub fn module_layer(files: &[String]) -> crate::Result<(&str, String)> {
    let file = files
        .iter()
        .find(|file| file.contains("/facts/modules/"))
        .ok_or("the facts name no module layer")?;
    let name = Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| format!("{file}: a module layer has a name"))?;
    Ok((file, name.into()))
}

/// The part of the module's memory both entry scripts include.
const MODULE_SCRIPT: &str = "module.x";

/// The link of a stage of the tracked chip `id` with its entry script
/// `script`: the scripts rendered into `directory`, which is searched for
/// them, and the files they come from rerun on. `variable` reads the image's word of each task
/// stack's region.
fn link(
    id: &str,
    script: &str,
    directory: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Link> {
    let (scripts, files) = crate::script::tracked_with(
        id,
        |hart| stack_region(variable, hart),
        |section| region_of(variable, &section_environment(section)),
    )?;
    let entry = if script == RUNTIME_SCRIPT {
        scripts.runtime
    } else {
        scripts.bootstrap
    };
    for (name, text) in [(script, entry), (MODULE_SCRIPT, scripts.module)] {
        let path = directory.join(name);
        std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    let root = root();
    let mut out = Link::default();
    out.files.extend(files.iter().map(|file| root.join(file)));
    out.search.push(directory.to_path_buf());
    // `--emit-relocs` keeps the link's relocations in the ELF: the stack
    // analysis reads jump tables, function addresses and calls from them
    // instead of reconstructing them from machine code. A section no row
    // places is an error, not an orphan the linker puts somewhere.
    for argument in [
        format!("-T{script}"),
        "--nmagic".into(),
        "--emit-relocs".into(),
        "--orphan-handling=error".into(),
    ] {
        out.arguments.push(argument);
    }
    Ok(out)
}

/// The rows of the image that the build script which calls makes a part of: each standard
/// section in the region that the image's variable names, or in the chip's. The script runs
/// again where one changes.
pub fn image_rows(facts: &oer_build_chip_facts::Facts) -> crate::Result<Layout> {
    crate::script::placed(facts, |section| {
        let key = section_environment(section);
        std::println!("cargo:rerun-if-env-changed={key}");
        region_of(&|variable| std::env::var(variable).ok(), &key)
    })
}

/// The region the image names for hart `hart`'s task stack.
fn stack_region(
    variable: &dyn Fn(&str) -> Option<String>,
    hart: u32,
) -> crate::Result<Option<RuntimeRegion>> {
    region_of(variable, &region_environment(hart))
}

/// The region that the variable `key` names.
fn region_of(
    variable: &dyn Fn(&str) -> Option<String>,
    key: &str,
) -> crate::Result<Option<RuntimeRegion>> {
    variable(key)
        .map(|name| {
            RuntimeRegion::named(&name)
                .ok_or_else(|| format!("{key} is `sram` or `psram`, not {name:?}").into())
        })
        .transpose()
}

/// The build directory Cargo gives the build script that calls.
fn out_directory() -> LinkResult<PathBuf> {
    Ok(std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or("cargo sets OUT_DIR")?)
}

/// Link binary `bin` as a stage-two runtime of the tracked chip `id` from
/// its build script.
pub fn configure_runtime(id: &str, bin: &str) -> LinkResult<()> {
    runtime_link(id, &out_directory()?, &|variable| {
        std::env::var(variable).ok()
    })?
    .print(bin);
    Ok(())
}

/// The linker arguments of a stage-two runtime of the tracked chip `id`, for
/// the image pipeline to hand the image linker, its scripts rendered into
/// `directory`; `variable` reads the image's layout seed.
pub fn runtime_link_arguments(
    id: &str,
    directory: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Vec<String>> {
    Ok(runtime_link(id, directory, variable)?.linker_arguments())
}

/// The runtime's link: its entry script, the layout seed's shuffle, and
/// the image's stack variables, which the build reruns on and the image
/// linker reads ([`first_link_stacks`]).
fn runtime_link(
    id: &str,
    directory: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Link> {
    let mut out = link(id, RUNTIME_SCRIPT, directory, variable)?;
    let (facts, _) = oer_build_chip_facts::tracked::facts(id)?;
    for hart in 0..Vectors::of(&facts)?.harts {
        for stack in Stack::ALL {
            out.variables.push(size_environment(hart, stack));
        }
        out.variables.push(region_environment(hart));
    }
    out.variables
        .extend(StandardSection::ALL.map(section_environment));
    out.variables.push(LAYOUT_SEED_ENV.into());
    out.arguments.extend(seed_arguments(variable)?);
    Ok(out)
}

/// The link's arguments for the layout seed that `variable` reads: none without one.
pub fn seed_arguments(variable: &dyn Fn(&str) -> Option<String>) -> LinkResult<Vec<String>> {
    let seed = layout_seed(variable(LAYOUT_SEED_ENV).as_deref())?;
    Ok(shuffle_arguments(seed))
}

/// Each hart's stacks in a runtime's first link: the image's allocations
/// `variable` reads, or the stack policy's analysis placeholders, and no
/// guards; whether a stack is sized from its bound is known after that
/// link alone.
pub fn first_link_stacks(
    layout: &StagedLayout,
    harts: u32,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Vec<HartStacks>> {
    let policy = "the stack policy's analysis placeholder";
    let policy_file = "decisions/stack.toml";
    (0..harts)
        .map(|hart| {
            // Without the image's allocation the boot hart takes the
            // analysis placeholder and every other hart none.
            let default_task = if hart == layout.boot_hart {
                layout.analysis_stack_bytes
            } else {
                0
            };
            let task = stack_allocation(
                variable,
                &size_environment(hart, Stack::Main),
                Datum {
                    value: default_task,
                    source: Source::new(policy, policy_file),
                },
                match stack_region(variable, hart)? {
                    Some(RuntimeRegion::Sram) => layout.sram.length(),
                    Some(RuntimeRegion::Psram) => layout.runtime_psram.length(),
                    None => layout.stacks.length(),
                },
                layout.alignments.stack_bytes,
            )?;
            let interrupt = stack_allocation(
                variable,
                &size_environment(hart, Stack::Isr),
                Datum {
                    value: isr_default(task.value, layout.analysis_isr_stack_bytes),
                    source: Source::new(policy, policy_file),
                },
                layout.sram.length(),
                layout.alignments.stack_bytes,
            )?;
            let none = || Datum {
                value: 0,
                source: Source::new("the first link places no guard", "the image linker"),
            };
            Ok(HartStacks {
                hart,
                task,
                interrupt,
                task_guard: none(),
                interrupt_guard: none(),
                interrupt_from_bound: None,
            })
        })
        .collect()
}

/// A hart's interrupt allocation without an explicit one: the stack
/// policy's analysis `placeholder` for a hart with a task stack (the resolved
/// `task` allocation, the image's included), none for a hart without. The
/// image linker's second link supplies the sized allocation.
fn isr_default(task: u32, placeholder: u32) -> u32 {
    if task == 0 { 0 } else { placeholder }
}

fn stack_allocation(
    variable: &dyn Fn(&str) -> Option<String>,
    key: &str,
    default: Datum,
    memory: u32,
    alignment: u32,
) -> LinkResult<Datum> {
    match variable(key) {
        Some(value) => Ok(Datum {
            value: image_stack_bytes(&value, memory, alignment)
                .map_err(|error| format!("{key}: {error}"))?,
            source: Source::new(
                format!("`{key}`: the image's allocation"),
                "the image's build",
            ),
        }),
        None => Ok(default),
    }
}

fn image_stack_bytes(value: &str, memory: u32, alignment: u32) -> Result<u32, &'static str> {
    let bytes: u32 = value.parse().map_err(|_| "stack allocation is not a u32")?;
    if !bytes.is_multiple_of(alignment) || bytes >= memory {
        return Err(
            "stack allocation must be a multiple of the stack's alignment and fit its memory",
        );
    }
    Ok(bytes)
}

/// Environment variable that selects a reproducible alternative placement of
/// ordinary code and read-only data.
///
/// Throughput of code that runs from cached external memory depends on where
/// the linker happens to put each function: an unrelated dependency change
/// re-sorts them and moves the cost per byte by tens of percent. A seed makes
/// the linker shuffle the ordinary `.text.*` and `.rodata.*` input sections,
/// so a performance comparison can measure several placements of the same
/// source instead of one accidental one. The explicitly placed ISR, hot and
/// critical sections keep their names and so their placement. Unset, the
/// linker keeps its natural order.
pub const LAYOUT_SEED_ENV: &str = "OER_LAYOUT_SEED";

/// Parse a layout seed; zero is rejected because the linker reads it as
/// "random", which no build record could reproduce.
fn layout_seed(value: Option<&str>) -> Result<Option<u32>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value.parse::<u32>() {
        Ok(0) | Err(_) => Err(format!(
            "{LAYOUT_SEED_ENV}={value:?} must be a nonzero decimal u32"
        )),
        Ok(seed) => Ok(Some(seed)),
    }
}

/// Linker arguments that shuffle ordinary code and read-only data by `seed`.
fn shuffle_arguments(seed: Option<u32>) -> Vec<String> {
    seed.into_iter()
        .flat_map(|seed| {
            [".text.*", ".rodata.*"].map(|glob| format!("--shuffle-sections={glob}={seed}"))
        })
        .collect()
}

/// Link binary `bin` as the Flash-resident bootstrap of the tracked chip
/// `id` from its build script.
pub fn configure_bootstrap(id: &str, bin: &str) -> LinkResult<()> {
    link(id, BOOTSTRAP_SCRIPT, &out_directory()?, &|_| None)?.print(bin);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_allocations_preserve_explicit_zero_and_reject_bad_geometry() {
        for bytes in [0, 16, 1048576] {
            assert_eq!(
                image_stack_bytes(&format!("{bytes}"), 1 << 24, 16),
                Ok(bytes)
            );
        }
        for value in ["", "-1", "17", "16777216", "4294967296"] {
            assert!(image_stack_bytes(value, 1 << 24, 16).is_err(), "{value}");
        }
    }

    #[test]
    fn the_interrupt_default_follows_the_resolved_task_allocation() {
        // An image allocation of a hart whose default is zero still gets its
        // interrupt stack; a hart without a task stack gets none.
        assert_eq!(isr_default(0x4000, 0x8000), 0x8000);
        assert_eq!(isr_default(0, 0x8000), 0);
    }

    #[test]
    fn only_a_nonzero_seed_shuffles_and_it_is_reproducible() {
        assert_eq!(layout_seed(None), Ok(None));
        assert!(shuffle_arguments(None).is_empty());
        assert!(layout_seed(Some("0")).is_err());
        assert!(layout_seed(Some("-1")).is_err());
        assert!(layout_seed(Some("seven")).is_err());
        let seed = layout_seed(Some("7")).unwrap();
        assert_eq!(
            shuffle_arguments(seed),
            [
                "--shuffle-sections=.text.*=7",
                "--shuffle-sections=.rodata.*=7"
            ]
        );
    }
}
