//! The links of a chip's staged images: what a build script prints for the
//! binary it links and what the image pipeline hands the image linker.
//!
//! The scripts under `chips/family/platform/layout/linker` read every
//! address, size and header constant through `--defsym` symbols, from the
//! chip's [`StagedLayout`], so the linked images, the bootstrap and the host
//! auditor share one definition. The chip's own scripts (its ROM symbols,
//! its stacks' sections, its DMA window) are written into a directory of the
//! caller's and searched there.

extern crate std;

use crate::{StagedLayout, stacks};
use alloc::{format, string::String, vec::Vec};
use oer_tools_chip_facts::stacks::{Stack, size_environment, size_variable};
use oer_tools_chip_facts::{Facts, Region, Vectors};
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

/// The shared linker scripts.
fn shared_linker_dir() -> PathBuf {
    root().join("chips/family/platform/layout/linker")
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
    fn defsym(&mut self, name: &str, value: u32) {
        self.arguments.push(format!("--defsym={name}={value}"));
    }

    fn region(&mut self, name: &str, region: Region) {
        self.defsym(&format!("{name}_ORIGIN"), region.origin());
        self.defsym(&format!("{name}_LENGTH"), region.length());
    }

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

/// The names of one hart's stack sizes: the linker variables the shared
/// scripts read and the environment variables an image gives them by
/// (`oer_tools_chip_facts::stacks`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackSizes {
    pub task: String,
    pub interrupt: String,
    pub task_environment: String,
    pub interrupt_environment: String,
}

/// Each hart's stack size names, in hart order.
pub fn stack_sizes(vectors: &Vectors) -> Vec<StackSizes> {
    (0..vectors.harts)
        .map(|hart| StackSizes {
            task: size_variable(hart, Stack::Main),
            interrupt: size_variable(hart, Stack::Isr),
            task_environment: size_environment(hart, Stack::Main),
            interrupt_environment: size_environment(hart, Stack::Isr),
        })
        .collect()
}

/// A tracked chip as its links read it: its layout, its facts and the files
/// they come from.
struct Chip {
    layout: StagedLayout,
    facts: Facts,
    files: Vec<PathBuf>,
}

impl Chip {
    fn tracked(id: &str) -> LinkResult<Self> {
        let (layout, names) = StagedLayout::tracked(id)?;
        let (facts, _) = oer_tools_chip_facts::tracked::facts(id)?;
        let root = root();
        Ok(Self {
            layout,
            facts,
            files: names.iter().map(|name| root.join(name)).collect(),
        })
    }

    /// Write the chip's own scripts into `dir`: its ROM symbols, its stacks'
    /// sections and its register model's DMA window.
    fn write_scripts(&self, dir: &Path) -> LinkResult<Vec<PathBuf>> {
        let rom = self.facts.rom.as_ref().ok_or("the chip has no ROM facts")?;
        let script = dir.join(&rom.linker_script);
        std::fs::create_dir_all(script.parent().ok_or("the ROM script has a directory")?)?;
        std::fs::write(&script, crate::rom_script(rom)?)?;
        let vectors = Vectors::of(&self.facts)?;
        std::fs::write(
            dir.join("oer-staged-runtime-stacks.x"),
            stacks::linker(&vectors),
        )?;
        let window = root().join(format!(
            "chips/{}/platform/layout/linker/dma-window.x",
            self.facts.id
        ));
        if !window.is_file() {
            return Err(format!(
                "the chip's generated {} is missing; run `cargo registers generate`",
                window.display()
            )
            .into());
        }
        std::fs::copy(&window, dir.join("dma-window.x"))?;
        Ok(alloc::vec![window])
    }
}

fn link(
    out: &mut Link,
    layout: &StagedLayout,
    chip_linker_dir: &Path,
    scripts: &[&str],
    entry: &str,
) -> LinkResult<()> {
    let shared = shared_linker_dir();
    for script in core::iter::once(&"dwarf.x").chain(scripts) {
        let path = shared.join(script);
        if !path.is_file() {
            return Err(format!("shared linker script {} is missing", path.display()).into());
        }
        out.files.push(path);
    }
    out.search.push(shared);
    out.search.push(chip_linker_dir.to_path_buf());
    // `--emit-relocs` keeps the link's relocations in the ELF: the stack
    // analysis reads jump tables, function addresses and calls from them
    // instead of reconstructing them from machine code.
    let rom = format!("-T{}", layout.rom_script);
    for argument in [
        rom.as_str(),
        "-Tdwarf.x",
        entry,
        "--nmagic",
        "--emit-relocs",
    ] {
        out.arguments.push(argument.into());
    }
    out.defsym("MMU_PAGE_BYTES", layout.mmu_page_bytes);
    out.defsym("BOOT_STAGE_WORD", layout.boot_stage_word);
    for (name, region) in [
        ("SRAM", layout.sram),
        ("BOOTSTRAP_SRAM", layout.bootstrap_sram),
        ("PSRAM", layout.psram),
        ("RUNTIME_PSRAM", layout.runtime_psram),
        ("RETAINED", layout.retained),
    ] {
        out.region(name, region);
    }
    Ok(())
}

/// Link binary `bin` as a stage-two runtime of the tracked chip `id` from
/// its build script: the chip's scripts in the build's `OUT_DIR`, the
/// image's choices from the build's environment.
pub fn configure_runtime(id: &str, bin: &str) -> LinkResult<()> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Cargo sets OUT_DIR")?);
    runtime_link(id, &out, &|variable| std::env::var(variable).ok())?.print(bin);
    Ok(())
}

/// The linker arguments of a stage-two runtime of the tracked chip `id`, for
/// the image pipeline to hand the image linker: the chip's scripts are
/// written into `dir`, and `variable` reads the image's stack allocations
/// and layout seed.
pub fn runtime_link_arguments(
    id: &str,
    dir: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Vec<String>> {
    Ok(runtime_link(id, dir, variable)?.linker_arguments())
}

fn runtime_link(
    id: &str,
    dir: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Link> {
    let chip = Chip::tracked(id)?;
    let mut out = runtime(
        &chip.layout,
        &stack_sizes(&Vectors::of(&chip.facts)?),
        dir,
        variable,
    )?;
    out.files.extend(chip.write_scripts(dir)?);
    out.files.extend(chip.files);
    Ok(out)
}

/// What linking a stage-two runtime of `layout` takes: code and data in
/// PSRAM, task stacks in the region the chip's facts name, interrupt
/// entries, stacks and DMA state in internal SRAM. `variable` reads the
/// image's stack allocations and layout seed; `stacks` names each hart's
/// stack sizes, in hart order.
pub fn runtime(
    layout: &StagedLayout,
    stacks: &[StackSizes],
    chip_linker_dir: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> LinkResult<Link> {
    let mut out = Link::default();
    for (hart, names) in stacks.iter().enumerate() {
        // Without the image's allocation the boot hart takes the analysis
        // placeholder and every other hart none.
        let default_task = if hart == layout.boot_hart as usize {
            layout.analysis_stack_bytes
        } else {
            0
        };
        let task = stack_allocation(
            &mut out,
            variable,
            &names.task_environment,
            default_task,
            layout.stacks.length(),
            layout.alignments.stack_bytes,
        )?;
        let irq = stack_allocation(
            &mut out,
            variable,
            &names.interrupt_environment,
            isr_default(task, layout.analysis_isr_stack_bytes),
            layout.sram.length(),
            layout.alignments.stack_bytes,
        )?;
        out.defsym(&names.task, task);
        out.defsym(&names.interrupt, irq);
    }
    link(
        &mut out,
        layout,
        chip_linker_dir,
        &["runtime/link.x", "runtime/memory.x", "runtime/sections.x"],
        "-Truntime/link.x",
    )?;
    // A section no rule places is an error, not an orphan the linker puts
    // somewhere: a mistyped `.dma.bss.*` name would otherwise leave a DMA
    // static outside the checked range.
    out.arguments.push("--orphan-handling=error".into());
    for (name, value) in [
        ("STAGE_TWO_MAGIC", layout.stage_two_magic),
        ("STAGE_TWO_ABI_VERSION", layout.stage_two_abi_version),
        ("STAGE_TWO_HEADER_BYTES", layout.stage_two_header_bytes),
        ("HART_COUNT", layout.harts),
        ("RETAINED_RESERVED_TAIL", layout.retained_reserved_tail),
        (
            "ENTRY_LOOP_STEP_BYTES",
            layout.alignments.entry_loop_step_bytes,
        ),
        (
            "VECTOR_TABLE_ALIGNMENT_BYTES",
            layout.alignments.vector_table_bytes,
        ),
    ] {
        out.defsym(name, value);
    }
    out.variables.push(LAYOUT_SEED_ENV.into());
    let seed = layout_seed(variable(LAYOUT_SEED_ENV).as_deref())?;
    out.arguments.extend(shuffle_arguments(seed));
    Ok(out)
}

/// A hart's interrupt allocation without an explicit one: the stack
/// policy's analysis `placeholder` for a hart with a task stack (the resolved
/// `task` allocation, the image's included), none for a hart without. The
/// image linker's second link supplies the sized allocation.
fn isr_default(task: u32, placeholder: u32) -> u32 {
    if task == 0 { 0 } else { placeholder }
}

fn stack_allocation(
    out: &mut Link,
    variable: &dyn Fn(&str) -> Option<String>,
    key: &str,
    default: u32,
    memory: u32,
    alignment: u32,
) -> LinkResult<u32> {
    let value = variable(key);
    out.variables.push(key.into());
    match value {
        Some(value) => Ok(image_stack_bytes(&value, memory, alignment)
            .map_err(|error| format!("{key}: {error}"))?),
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
pub fn layout_seed(value: Option<&str>) -> Result<Option<u32>, String> {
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
pub fn shuffle_arguments(seed: Option<u32>) -> Vec<String> {
    seed.into_iter()
        .flat_map(|seed| {
            [".text.*", ".rodata.*"].map(|glob| format!("--shuffle-sections={glob}={seed}"))
        })
        .collect()
}

/// Link binary `bin` as the Flash-resident bootstrap of the tracked chip
/// `id` from its build script, the chip's scripts in the build's `OUT_DIR`.
pub fn configure_bootstrap(id: &str, bin: &str) -> LinkResult<()> {
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Cargo sets OUT_DIR")?);
    let chip = Chip::tracked(id)?;
    let mut out = bootstrap(&chip.layout, &dir)?;
    out.files.extend(chip.write_scripts(&dir)?);
    out.files.extend(chip.files);
    out.print(bin);
    Ok(())
}

/// What linking the Flash-resident bootstrap of `layout` takes.
pub fn bootstrap(layout: &StagedLayout, chip_linker_dir: &Path) -> LinkResult<Link> {
    let mut out = Link::default();
    link(
        &mut out,
        layout,
        chip_linker_dir,
        &[
            "bootstrap/link.x",
            "bootstrap/memory.x",
            "bootstrap/sections.x",
            "bootstrap/flash-sections.x",
        ],
        "-Tbootstrap/link.x",
    )?;
    out.region("BOOTSTRAP_FLASH_XIP", layout.bootstrap_flash_text);
    out.defsym(
        "IMAGE_SEGMENT_HEADER_BYTES",
        layout.image_segment_header_bytes,
    );
    out.defsym(
        "SECOND_STAGE_LOADER_START",
        layout.second_stage_loader_start,
    );
    out.defsym(
        "FLASH_TUNING_REFERENCE_BYTES",
        layout.flash_tuning_reference_bytes,
    );
    for (name, value) in [
        (
            "FLASH_TUNING_PAGE_BYTES",
            layout.alignments.flash_tuning_page_bytes,
        ),
        (
            "ENTRY_LOOP_STEP_BYTES",
            layout.alignments.entry_loop_step_bytes,
        ),
        (
            "IMAGE_SEGMENT_ALIGNMENT_BYTES",
            layout.alignments.image_segment_bytes,
        ),
        ("STACK_ALIGNMENT_BYTES", layout.alignments.stack_bytes),
    ] {
        out.defsym(name, value);
    }
    Ok(out)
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
