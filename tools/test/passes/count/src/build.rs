//! The programs of the passes, compiled as the image pipeline compiles that of an image's role
//! (`oer_build_image_build::role`): several at once, as the memory has room.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use oer_build_chip_facts::MisalignedAccess;
use oer_build_image_build::role;
use oer_host_os_process::Parent;

use serde_json::Value;

use crate::Result;
use crate::programs::{Bus, Program};
use crate::spread;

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
    let names: Vec<_> = group.iter().map(|of| of.name.as_str()).collect();
    let programs = role::Programs {
        package: &of.package,
        names: &names,
        features: &of.features,
        chip: &of.chip,
        behind: match of.bus {
            Bus::Nothing => role::Behind::Nothing,
            Bus::Devices => role::Behind::Devices,
        },
        image: of.image.as_deref(),
    };
    let command = programs.command(parent, root, workspace)?;
    let misaligned = misaligned(root, &of.chip)?;
    let elfs = command.run(|command| oer_host_os_process::run(parent, command))?;
    let read = |elf: &PathBuf| {
        let elf = std::fs::read(elf).map_err(|error| format!("{}: {error}", elf.display()))?;
        Ok(Built { elf, misaligned })
    };
    elfs.iter().map(read).collect()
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
