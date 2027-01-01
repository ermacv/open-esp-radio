//! The program of the passes, compiled as the image pipeline compiles an image: its Cargo profile,
//! its flags and the harts' extensions, by the pipeline's own functions. It is linked by the
//! toolchain's linker, for it is no image: nothing places it and nothing checks its stacks.

use std::path::{Path, PathBuf};

use oer_build_chip_facts::MisalignedAccess;
use oer_build_image_build::instrumentation::Instrumentation;
use oer_build_image_build::target_features::TargetFeatures;
use oer_build_image_build::{Level, cargo, compiler};
use oer_os_process::Parent;

use crate::Result;

/// The chip whose processor the program is compiled for.
const CHIP: &str = "esp32s31";

/// A program of the passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Of {
    /// Over the model of a port, which knows no chip.
    Model,
    /// Over the chip's own port.
    Chip,
    /// The same with the bridge between the engine and the network.
    Bridge,
    /// A station whole, on one hart.
    Station,
    /// An access point whole, on one hart.
    AccessPoint,
}

impl Of {
    /// All, in the order of the report.
    pub(crate) const ALL: [Self; 5] = [
        Self::Model,
        Self::Chip,
        Self::Bridge,
        Self::Station,
        Self::AccessPoint,
    ];

    const fn package(self) -> &'static str {
        match self {
            Self::Model => "oer-tools-test-passes-program",
            Self::Chip | Self::Bridge | Self::Station | Self::AccessPoint => {
                "oer-tools-test-passes-chip"
            }
        }
    }

    /// Its binary, of the package's.
    const fn binary(self) -> &'static str {
        match self {
            Self::Model | Self::Chip => self.package(),
            Self::Bridge => "oer-tools-test-passes-bridge",
            Self::Station => "oer-tools-test-passes-station",
            Self::AccessPoint => "oer-tools-test-passes-access-point",
        }
    }

    /// Whether it runs over the chip's own port.
    pub(crate) const fn is_over_the_chip(self) -> bool {
        matches!(
            self,
            Self::Chip | Self::Bridge | Self::Station | Self::AccessPoint
        )
    }

    /// The file of the package that a checkout has it by.
    const fn source(self) -> &'static str {
        match self {
            Self::Model | Self::Chip => "Cargo.toml",
            Self::Bridge => "src/bridge.rs",
            Self::Station => "src/station.rs",
            Self::AccessPoint => "src/served.rs",
        }
    }

    const fn folder(self) -> &'static str {
        match self {
            Self::Model => "tools/test/passes/program",
            Self::Chip | Self::Bridge | Self::Station | Self::AccessPoint => {
                "tools/test/passes/chip"
            }
        }
    }
}

/// What the link of a program over the chip's port adds to the linker's own layout: the memory that the MAC reaches lies where it
/// lies on the chip, and what an image's layout names has a place. No case enters an interrupt's stack, and
/// no address is looked up in a table of code. No descriptor lies where the bits that the MAC keeps
/// of an address are nought, which it reads as none. Each has a segment of its own,
/// for between them and the program lie the registers.
const LAYOUT: &str = "SECTIONS {
  .dma.bss 0x2f001000 (NOLOAD) : AT(0x2f001000) { *(.dma.bss .dma.bss.*) }
  .passes.stacks 0x2f100000 (NOLOAD) : AT(0x2f100000) {
    __runtime_stack_hart0_guard_start = .;
    . += 4096;
    __runtime_stack_hart0_bottom = .;
    . += 4096;
    __runtime_isr_stack_hart0_bottom = .;
    . += 1024;
    __runtime_isr_stack_hart0_guard_end = .;
    . += 3072;
    __runtime_isr_stack_hart0_top = .;
    __runtime_isr_stack_hart1_bottom = .;
    . += 4096;
    __runtime_isr_stack_hart1_top = .;
    __runtime_code_spans = .;
    __texts_name = . + 64;
    . += 128;
  }
} INSERT AFTER .bss;
";

/// The program of a checkout, and what the harts that it is compiled for do with a misaligned
/// access.
pub(crate) struct Program {
    pub(crate) elf: Vec<u8>,
    pub(crate) misaligned: MisalignedAccess,
}

/// The program `of` the checkout at `root`, built now; none where it has no such program.
pub(crate) fn program(parent: Parent, root: &Path, of: Of) -> Result<Option<Program>> {
    if !root.join(of.folder()).join(of.source()).is_file() {
        return Ok(None);
    }
    let files = &oer_os_files::Host;
    let profile = oer_build_image_build::profile(files, root, CHIP)?;
    let target = oer_build_chip_profile::rust_target(files, root, CHIP)?;
    let policy = oer_build_chip_profile::policy::StackPolicy::load(
        files,
        &root.join(profile.stack_policy()),
    )?;
    // rustc calls a linker of the image's flavor as `-flavor gnu …`, which the image linker takes
    // and the toolchain's `rust-lld` does; `gcc-ld/ld.lld`, its wrapper, names the flavor itself.
    let wrapper = oer_build_repository_toolchain::lld(parent)?;
    let linker = wrapper
        .ancestors()
        .nth(2)
        .ok_or("the toolchain's LLD lies in no directory")?
        .join(format!("rust-lld{}", std::env::consts::EXE_SUFFIX));
    let cache: PathBuf = root.join("target/passes");
    let level = Level::Size.profile();
    let elf = cache.join(&target).join(level).join(of.binary());
    let mut own = Vec::new();
    if of.is_over_the_chip() {
        let script = cache.join(of.binary()).with_extension("ld");
        std::fs::create_dir_all(&cache)?;
        // Cargo reads no script of the link: behind another one the program is made anew, for it is not there.
        if std::fs::read_to_string(&script).ok().as_deref() != Some(LAYOUT) {
            if elf.exists() {
                std::fs::remove_file(&elf)?;
            }
            std::fs::write(&script, LAYOUT)?;
        }
        own.extend([
            "-C".to_owned(),
            format!("link-arg=-T{}", script.display()),
            // The runtime's own entry: nothing before it is there.
            "-C".to_owned(),
            "link-arg=--entry=runtime_main".to_owned(),
        ]);
    }
    let flags = compiler::rustflags(
        own,
        policy.max_move_bytes,
        &linker,
        &Instrumentation::default(),
        TargetFeatures::of(&profile.facts.isa, profile.facts.misaligned_access, &target)?,
    )?;
    let mut command = cargo::command(parent);
    command
        .current_dir(root)
        .args(["build", "--quiet", "--locked", "-p", of.package()])
        .args(["--bin", of.binary()])
        .args(["--profile", level, "--target", &target])
        .env("CARGO_TARGET_DIR", &cache)
        .env("CARGO_INCREMENTAL", "0")
        // The pipeline's flags are unstable ones, and it enables them so.
        .env("RUSTC_BOOTSTRAP", "1")
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    oer_os_process::run(parent, &mut command)?;
    let elf = std::fs::read(&elf).map_err(|error| format!("{}: {error}", elf.display()))?;
    Ok(Some(Program {
        elf,
        misaligned: profile.facts.misaligned_access,
    }))
}
