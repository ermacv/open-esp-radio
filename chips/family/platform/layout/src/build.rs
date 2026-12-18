//! Cargo build-script helpers that bind a chip's [`Layout`] to the shared
//! linker scripts.
//!
//! The scripts under `chips/family/platform/layout/linker` read every address, size and
//! header constant through `--defsym` symbols, so the linked images, the
//! bootstrap and the host auditor share one definition. The chip's own
//! `linker` directory holds only its ROM symbol script
//! ([`Layout::rom_script`]).

extern crate std;

use crate::{Layout, LinkAlignments, Region, stage_two};
use std::{path::Path, println};

/// The shared linker scripts, in this crate.
fn shared_linker_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("linker")
}

/// What linking a binary of a layout takes: its linker arguments and search
/// directories, and the files and environment variables a build script
/// reruns on. A build script prints it ([`Link::print`]); the image
/// pipeline hands its arguments to the image linker
/// ([`Link::linker_arguments`]).
#[derive(Debug, Default)]
pub struct Link {
    arguments: std::vec::Vec<std::string::String>,
    search: std::vec::Vec<std::path::PathBuf>,
    files: std::vec::Vec<std::path::PathBuf>,
    variables: std::vec::Vec<std::string::String>,
}

impl Link {
    fn defsym(&mut self, name: &str, value: u32) {
        self.arguments.push(std::format!("--defsym={name}={value}"));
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
    pub fn linker_arguments(&self) -> std::vec::Vec<std::string::String> {
        self.search
            .iter()
            .map(|directory| std::format!("-L{}", directory.display()))
            .chain(self.arguments.iter().cloned())
            .collect()
    }
}

fn link(
    out: &mut Link,
    layout: &Layout,
    runtime_psram: Region,
    chip_linker_dir: &Path,
    scripts: &[&str],
    entry: &str,
) -> Result<(), std::string::String> {
    let shared = shared_linker_dir();
    let rom = chip_linker_dir.join(layout.rom_script);
    if !rom.is_file() {
        return Err(std::format!(
            "the chip's ROM script {} is missing; pass the chip's `linker` directory",
            rom.display()
        ));
    }
    out.files.push(rom);
    for script in std::iter::once(&"dwarf.x").chain(scripts) {
        let path = shared.join(script);
        if !path.is_file() {
            return Err(std::format!(
                "shared linker script {} is missing",
                path.display()
            ));
        }
        out.files.push(path);
    }
    out.search.push(shared);
    out.search.push(chip_linker_dir.to_path_buf());
    // `--emit-relocs` keeps the link's relocations in the ELF: the stack
    // analysis reads jump tables, function addresses and calls from them
    // instead of reconstructing them from machine code.
    let rom = std::format!("-T{}", layout.rom_script);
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
        ("RUNTIME_PSRAM", runtime_psram),
        ("RETAINED", layout.retained),
    ] {
        out.defsym(&std::format!("{name}_ORIGIN"), region.origin());
        out.defsym(&std::format!("{name}_LENGTH"), region.length());
    }
    Ok(())
}

/// The names of one hart's stack sizes: the linker variables the shared
/// scripts read and the environment variables an image gives them by. They
/// are the family's facts' (`oer_chips_family_facts::stacks`), which the
/// chip's layout build generates: this crate names no stack.
pub struct StackSizes {
    pub task: &'static str,
    pub interrupt: &'static str,
    pub task_environment: &'static str,
    pub interrupt_environment: &'static str,
}

/// Links binary `bin` as a stage-two runtime of `layout` from its build
/// script ([`runtime`] with the build's environment).
pub fn configure_runtime(
    bin: &str,
    layout: &Layout,
    alignments: &LinkAlignments,
    runtime_psram: Region,
    chip_linker_dir: &Path,
    stacks: &[StackSizes],
) -> Result<(), std::boxed::Box<dyn std::error::Error>> {
    runtime(
        layout,
        alignments,
        runtime_psram,
        chip_linker_dir,
        stacks,
        &|variable| std::env::var(variable).ok(),
    )?
    .print(bin);
    Ok(())
}

/// What linking a stage-two runtime of `layout` takes: code and data in
/// PSRAM, task stacks in the region the chip's facts name, interrupt
/// entries, stacks and DMA state in internal SRAM. The chip binding evaluates `layout.runtime_psram()` in a const
/// initializer and passes that admitted subregion as `runtime_psram`;
/// `variable` reads the image's stack allocations and layout seed; `stacks`
/// names each hart's stack sizes, in hart order.
pub fn runtime(
    layout: &Layout,
    alignments: &LinkAlignments,
    runtime_psram: Region,
    chip_linker_dir: &Path,
    stacks: &[StackSizes],
    variable: &dyn Fn(&str) -> Option<std::string::String>,
) -> Result<Link, std::boxed::Box<dyn std::error::Error>> {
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
            names.task_environment,
            default_task,
            layout.stacks.length(),
            alignments.stack_bytes,
        )?;
        let irq = stack_allocation(
            &mut out,
            variable,
            names.interrupt_environment,
            isr_default(task, layout.analysis_isr_stack_bytes),
            layout.sram.length(),
            alignments.stack_bytes,
        )?;
        out.defsym(names.task, task);
        out.defsym(names.interrupt, irq);
    }
    link(
        &mut out,
        layout,
        runtime_psram,
        chip_linker_dir,
        &["runtime/link.x", "runtime/memory.x", "runtime/sections.x"],
        "-Truntime/link.x",
    )?;
    // The DMA window and address width the runtime's `sections.x` includes,
    // generated from the chip's register model.
    let window = chip_linker_dir.join("dma-window.x");
    if !window.is_file() {
        return Err(std::format!(
            "the chip's generated {} is missing; run `cargo registers generate`",
            window.display()
        )
        .into());
    }
    out.files.push(window);
    // A section no rule places is an error, not an orphan the linker puts
    // somewhere: a mistyped `.dma.bss.*` name would otherwise leave a DMA
    // static outside the checked range.
    out.arguments.push("--orphan-handling=error".into());
    for (name, value) in [
        ("STAGE_TWO_MAGIC", stage_two::MAGIC),
        ("STAGE_TWO_ABI_VERSION", stage_two::ABI_VERSION),
        ("STAGE_TWO_HEADER_BYTES", stage_two::HEADER_BYTES as u32),
        ("HART_COUNT", layout.harts),
        ("RETAINED_RESERVED_TAIL", layout.retained_reserved_tail),
        ("ENTRY_LOOP_STEP_BYTES", alignments.entry_loop_step_bytes),
        (
            "VECTOR_TABLE_ALIGNMENT_BYTES",
            alignments.vector_table_bytes,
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
    variable: &dyn Fn(&str) -> Option<std::string::String>,
    key: &str,
    default: u32,
    memory: u32,
    alignment: u32,
) -> Result<u32, std::boxed::Box<dyn std::error::Error>> {
    let value = variable(key);
    out.variables.push(key.into());
    match value {
        Some(value) => Ok(image_stack_bytes(&value, memory, alignment)
            .map_err(|error| std::format!("{key}: {error}"))?),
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
pub fn layout_seed(value: Option<&str>) -> Result<Option<u32>, std::string::String> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value.parse::<u32>() {
        Ok(0) | Err(_) => Err(std::format!(
            "{LAYOUT_SEED_ENV}={value:?} must be a nonzero decimal u32"
        )),
        Ok(seed) => Ok(Some(seed)),
    }
}

/// Linker arguments that shuffle ordinary code and read-only data by `seed`.
pub fn shuffle_arguments(seed: Option<u32>) -> std::vec::Vec<std::string::String> {
    seed.into_iter()
        .flat_map(|seed| {
            [".text.*", ".rodata.*"].map(|glob| std::format!("--shuffle-sections={glob}={seed}"))
        })
        .collect()
}

/// Links binary `bin` as the Flash-resident bootstrap of `layout`.
/// The chip binding passes the const-checked runtime PSRAM and bootstrap
/// Flash text subregions of `layout`, and the alignments its layout
/// generates beside `LAYOUT`.
pub fn configure_bootstrap(
    bin: &str,
    layout: &Layout,
    runtime_psram: Region,
    flash_text: Region,
    alignments: &LinkAlignments,
    chip_linker_dir: &Path,
) -> Result<(), std::string::String> {
    let mut out = Link::default();
    link(
        &mut out,
        layout,
        runtime_psram,
        chip_linker_dir,
        &[
            "bootstrap/link.x",
            "bootstrap/memory.x",
            "bootstrap/sections.x",
            "bootstrap/flash-sections.x",
        ],
        "-Tbootstrap/link.x",
    )?;
    out.defsym("BOOTSTRAP_FLASH_XIP_ORIGIN", flash_text.origin());
    out.defsym("BOOTSTRAP_FLASH_XIP_LENGTH", flash_text.length());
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
            alignments.flash_tuning_page_bytes,
        ),
        ("ENTRY_LOOP_STEP_BYTES", alignments.entry_loop_step_bytes),
        (
            "IMAGE_SEGMENT_ALIGNMENT_BYTES",
            alignments.image_segment_bytes,
        ),
        ("STACK_ALIGNMENT_BYTES", alignments.stack_bytes),
    ] {
        out.defsym(name, value);
    }
    out.print(bin);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_allocations_preserve_explicit_zero_and_reject_bad_geometry() {
        for bytes in [0, 16, 1048576] {
            assert_eq!(
                image_stack_bytes(&std::format!("{bytes}"), 1 << 24, 16),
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
