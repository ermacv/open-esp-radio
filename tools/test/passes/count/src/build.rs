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
const PACKAGE: &str = "oer-tools-test-passes-program";

/// The program of a checkout, and what the harts that it is compiled for do with a misaligned
/// access.
pub(crate) struct Program {
    pub(crate) elf: Vec<u8>,
    pub(crate) misaligned: MisalignedAccess,
}

/// The program of the checkout at `root`, built now; none where it has no such package.
pub(crate) fn program(parent: Parent, root: &Path) -> Result<Option<Program>> {
    if !root.join("tools/test/passes/program/Cargo.toml").is_file() {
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
    let flags = compiler::rustflags(
        Vec::new(),
        policy.max_move_bytes,
        &linker,
        &Instrumentation::default(),
        TargetFeatures::of(&profile.facts.isa, profile.facts.misaligned_access, &target)?,
    )?;
    let cache: PathBuf = root.join("target/passes");
    let level = Level::Size.profile();
    let mut command = cargo::command(parent);
    command
        .current_dir(root)
        .args(["build", "--quiet", "--locked", "-p", PACKAGE])
        .args(["--profile", level, "--target", &target])
        .env("CARGO_TARGET_DIR", &cache)
        .env("CARGO_INCREMENTAL", "0")
        // The pipeline's flags are unstable ones, and it enables them so.
        .env("RUSTC_BOOTSTRAP", "1")
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    oer_os_process::run(parent, &mut command)?;
    let elf = cache.join(&target).join(level).join(PACKAGE);
    let elf = std::fs::read(&elf).map_err(|error| format!("{}: {error}", elf.display()))?;
    Ok(Some(Program {
        elf,
        misaligned: profile.facts.misaligned_access,
    }))
}
