//! The program of the passes, compiled as the image pipeline compiles an image: its Cargo profile,
//! its flags and the harts' extensions, by the pipeline's own functions. It is linked by the
//! toolchain's linker, for it is no image: nothing places it and nothing checks its stacks.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use oer_build_chip_facts::MisalignedAccess;
use oer_build_image_build::instrumentation::Instrumentation;
use oer_build_image_build::target_features::TargetFeatures;
use oer_build_image_build::{Level, cargo, compiler};
use oer_host_os_process::Parent;

use serde_json::Value;

use crate::Result;
use crate::programs::{Bus, Program};
use crate::spread;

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

/// A program built, and what the harts that it is compiled for do with a misaligned access.
pub(crate) struct Built {
    pub(crate) elf: Vec<u8>,
    pub(crate) misaligned: MisalignedAccess,
}

/// What one command of Cargo's builds together: programs of one package, chip and image, behind one bus.
fn alike(of: &Program) -> (&str, &str, Option<&str>, Bus, &[String]) {
    let image = of.image.as_deref();
    (&of.package, &of.chip, image, of.bus, &of.features)
}

/// What the compiler of one program takes as it is linked, in kilobytes: 780 MB were seen.
const A_LINK: u64 = 1_000_000;

/// The commands that go beside each other where each links so many programs at the most: as many as the memory that
/// `meminfo` (`/proc/meminfo`'s text) has free holds for one of `checkouts`, and one at least.
fn at_once(meminfo: Option<&str>, links: usize, checkouts: u64) -> NonZeroUsize {
    let free = meminfo.and_then(|info| {
        let line = info
            .lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))?;
        line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
    });
    let links = u64::try_from(links).unwrap_or(u64::MAX);
    let each = A_LINK.saturating_mul(links).saturating_mul(checkouts);
    let commands = free.and_then(|free| free.checked_div(each)).unwrap_or(1);
    let commands = usize::try_from(commands).unwrap_or(usize::MAX);
    NonZeroUsize::new(commands).unwrap_or(NonZeroUsize::MIN)
}

/// What the harts of `chip` do with a misaligned access, for a program that was built already.
pub(crate) fn misaligned(root: &Path, chip: &str) -> Result<MisalignedAccess> {
    let profile = oer_build_image_build::profile(&oer_host_os_files::Host, root, chip)?;
    Ok(profile.facts.misaligned_access)
}

/// The `programs` of the checkout at `root`, whose `cargo metadata` is `workspace`, built now, in their order. Those that are
/// [`alike`] are built by one command, for which the packages below them are compiled once; the others beside it, each in a
/// directory of its own, for Cargo holds one for itself. So many of `checkouts` are built at once.
pub(crate) fn programs(
    parent: Parent,
    root: &Path,
    workspace: &Value,
    programs: &[Program],
    checkouts: u64,
) -> Result<Vec<Built>> {
    let mut groups: Vec<Vec<&Program>> = Vec::new();
    for of in programs {
        let group = groups
            .iter_mut()
            .find(|group| group.iter().any(|one| alike(one) == alike(of)));
        match group {
            Some(group) => group.push(of),
            None => groups.push(vec![of]),
        }
    }
    let links = groups.iter().map(Vec::len).max().unwrap_or(1);
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok();
    let commands = at_once(meminfo.as_deref(), links, checkouts);
    let built = spread::spread(&groups, commands, |group| {
        together(parent, root, workspace, group).map_err(|error| error.to_string())
    })?;
    let mut by_name = BTreeMap::new();
    for (group, built) in groups.iter().zip(built) {
        by_name.extend(group.iter().map(|of| &of.name).zip(built?));
    }
    let taken = programs.iter().map(|of| {
        let built = by_name.remove(&of.name);
        built.ok_or_else(|| format!("two programs are named {}", of.name).into())
    });
    taken.collect()
}

/// The programs of `group`, which are [`alike`], built by one command.
fn together(
    parent: Parent,
    root: &Path,
    workspace: &Value,
    group: &[&Program],
) -> Result<Vec<Built>> {
    let of = *group.first().ok_or("a group has a program")?;
    let files = &oer_host_os_files::Host;
    let profile = oer_build_image_build::profile(files, root, &of.chip)?;
    let target = oer_build_chip_profile::rust_target(files, root, &of.chip)?;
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
    let cache: PathBuf = root
        .join("target/passes")
        .join(of.image.as_deref().unwrap_or(&of.package));
    let level = Level::Size.profile();
    let elf = |of: &Program| cache.join(&target).join(level).join(&of.name);
    let mut own = Vec::new();
    if of.bus == Bus::Devices {
        let script = cache.join("devices.ld");
        std::fs::create_dir_all(&cache)?;
        // Cargo reads no script of the link: behind another one the programs are made anew, for they are not there.
        if std::fs::read_to_string(&script).ok().as_deref() != Some(LAYOUT) {
            for elf in group.iter().map(|of| elf(of)).filter(|elf| elf.exists()) {
                std::fs::remove_file(elf)?;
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
        .args(["build", "--quiet", "--locked", "-p", &of.package])
        .args(group.iter().flat_map(|of| ["--bin", &of.name]))
        .args(["--features", &of.features.join(",")])
        .args(["--profile", level, "--target", &target])
        .env("CARGO_TARGET_DIR", &cache)
        // A user's Cargo may have one directory of what lies between for all targets, and that is held for one command too.
        .env("CARGO_BUILD_BUILD_DIR", &cache)
        .env("CARGO_INCREMENTAL", "0")
        // The pipeline's flags are unstable ones, and it enables them so.
        .env("RUSTC_BOOTSTRAP", "1")
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    oer_build_image_build::manifest::hand_radio(&mut command, workspace, of.image.as_deref())?;
    oer_host_os_process::run(parent, &mut command)?;
    let read = |of: &&Program| {
        let elf = elf(of);
        let bytes = std::fs::read(&elf).map_err(|error| format!("{}: {error}", elf.display()))?;
        Ok(Built {
            elf: bytes,
            misaligned: profile.facts.misaligned_access,
        })
    };
    group.iter().map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As many commands go at once as the free memory holds, for each checkout its share, and one where nothing is known.
    #[test]
    fn the_free_memory_bounds_what_is_built_at_once() {
        let info = "MemTotal: 32000000 kB\nMemFree: 1000 kB\nMemAvailable:   12500000 kB\n";
        for (meminfo, links, checkouts, commands) in [
            (Some(info), 1, 1, 12),
            (Some(info), 3, 1, 4),
            (Some(info), 3, 2, 2),
            (Some(info), 20, 1, 1),
            (Some("MemTotal: 32000000 kB\n"), 1, 1, 1),
            (None, 1, 1, 1),
        ] {
            assert_eq!(at_once(meminfo, links, checkouts).get(), commands);
        }
    }
}
