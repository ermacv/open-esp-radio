//! A hart-local mask is a critical section only when one hart can acquire it.
//! Read per-hart roots through the existing resolved stack walk.

use oer_tools_analysis_riscv_decode::{Address, Image as Space};
use std::collections::{BTreeMap, BTreeSet};

use oer_tools_chip_profile::policy::StackPolicy;
use oer_tools_image_report::harts::{Caller, Confinement, CriticalRoot, CriticalSection};

use crate::{Result, interrupts::InterruptStacks, stack::Image};

// Include the macro's qualified DWARF paths: LTO may inline the exported shim.
const ENTRIES: &[&str] = &[
    "_critical_section_1_0_acquire",
    "_critical_section_1_0_release",
    "oer_chips_family_platform_runtime::critical::hart::_critical_section_1_0_acquire",
    "oer_chips_family_platform_runtime::critical::hart::_critical_section_1_0_release",
];

/// Functions containing an out-of-line or inlined critical-section entry.
fn callers(image: &Image) -> BTreeSet<Address<Space>> {
    let mut owners: BTreeSet<_> = image
        .analysis
        .functions
        .iter()
        .filter(|(_, facts)| {
            facts
                .function
                .names
                .iter()
                .any(|name| ENTRIES.contains(&name.as_str()))
        })
        .map(|(&address, _)| address)
        .collect();
    for start in image.dwarf.instances(ENTRIES).values().flatten() {
        if let Some((&address, facts)) = image.analysis.functions.range(..=*start).next_back()
            && start
                .checked_sub(address)
                .is_some_and(|offset| offset.get() < facts.function.size)
        {
            owners.insert(address);
        }
    }
    owners
}

/// Every entry, every handler (including shorter handlers at the same level),
/// and every hart's exception. Task polls and launch payloads are followed by
/// the same resolutions as the stack check, from their owning entry/handler.
pub(crate) fn roots(
    image: &Image,
    policy: &StackPolicy,
    table: &[oer_tools_image_stack::TableEntry],
    harts: &[oer_tools_image_stack::HartStack],
) -> Result<BTreeMap<(u32, Address<Space>), String>> {
    let mut roots = BTreeMap::new();
    for root in policy.runtime_task_stacks() {
        let hart = root.hart.ok_or("runtime task root has no hart")?;
        let address = image
            .symbol(root.root)
            .ok_or_else(|| format!("hart {hart} has no task entry `{}`", root.root))?;
        roots.insert((hart, address), format!("hart{hart}-entry:{}", root.root));
    }
    for entry in table {
        if let Some(handler) = entry.handler {
            roots.insert(
                (entry.core, handler),
                format!(
                    "hart{}-P{}-handler:{handler:#010x}",
                    entry.core, entry.level
                ),
            );
        }
    }
    for hart in harts {
        roots.insert(
            (hart.core, hart.exception.bound.root),
            format!("hart{}-exception", hart.core),
        );
    }
    Ok(roots)
}

/// This safety prerequisite is enforced even for diagnostic builds.
pub fn audit_runtime(
    image: &Image,
    policy: &StackPolicy,
    interrupts: &InterruptStacks,
    declared: u32,
) -> Result<CriticalSection> {
    if policy.task_stack(declared).is_none() {
        return Err(format!("critical-section-hart {declared} has no used task stack").into());
    }
    audit_roots(
        image,
        &roots(image, policy, &interrupts.table, &interrupts.harts)?,
        declared,
    )
}

fn audit_roots(
    image: &Image,
    roots: &BTreeMap<(u32, Address<Space>), String>,
    declared: u32,
) -> Result<CriticalSection> {
    let owners = callers(image);
    let mut section = CriticalSection {
        hart: declared,
        roots: Vec::new(),
        callers: Vec::new(),
    };
    for (&(hart, address), label) in roots {
        let root = |verdict| CriticalRoot {
            label: label.clone(),
            verdict,
        };
        if hart == declared {
            section.roots.push(root(Confinement::DeclaredHart));
            continue;
        }
        let bound = image.analysis.bound_with(address, &image.resolutions)?;
        if let Some(caller) = bound.reached.intersection(&owners).next() {
            return Err(format!("critical section confined to hart {declared}: {label} on hart {hart} reaches {} ({caller:#010x})", image.names.label(Address::new((*caller).get())).unwrap_or("unnamed")).into());
        }
        if let Some((site, reason)) = bound.unresolved.first() {
            return Err(format!("critical section confined to hart {declared}: cannot prove {label} on hart {hart} excludes it; unresolved {site:#010x}: {reason}").into());
        }
        section.roots.push(root(Confinement::ProvenUnreachable));
    }
    // Who holds an entry of the section, out of line or inlined: a
    // report, whatever the roots' verdicts.
    section.callers = owners
        .iter()
        .map(|&address| Caller {
            name: image.names.label(address).unwrap_or("unnamed").to_owned(),
            address: address.get(),
        })
        .collect();
    Ok(section)
}

#[cfg(test)]
mod tests;
