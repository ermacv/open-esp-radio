//! Read the existing bounds, never call or reproduce their graph walk. What
//! they reach is the record's ([`oer_tools_image_report::stack::Reachability`]).
use oer_tools_analysis_address::Address;
use std::collections::{BTreeMap, BTreeSet};

use oer_tools_chip_profile::policy::StackPolicy;
use oer_tools_image_report::stack::{Hole, Observed, ReachedRoot, Witness, WitnessStep};
use oer_tools_image_report::{Part, StackReport};
use oer_tools_image_stack::Bound;

use super::Image;

/// Standalone probes have no post-build stack gate. Analyse each linked
/// boot entry (deduplicating aliases), without introducing a build verdict.
///
/// `elf` names the probe's ELF, the stem its reports take and its link's
/// facts.
pub fn probe(
    parent: oer_tools_os_process::Parent,
    environment: super::Environment<'_>,
    root: &std::path::Path,
    profile: &oer_tools_chip_profile::Profile,
    policy: &StackPolicy,
    elf: ProbeElf<'_>,
) -> super::Result<()> {
    let ProbeElf {
        path: elf,
        output,
        taken,
    } = elf;
    // The probe images are runtime images.
    let image = Image::read(
        parent,
        environment.fs,
        root,
        profile,
        elf,
        super::Link {
            // The probe images are runtime images.
            stage: oer_chips_family_facts::generate::Stage::Runtime,
            taken,
            // A probe's report reads no manifest declaration.
            installed: &[],
        },
    )?;
    let report = Report::new(&image, policy);
    let mut roots = Vec::new();
    let mut omitted = Vec::new();
    let mut entries = BTreeSet::new();
    for symbol in ["runtime_main", "bootstrap_main", "main", "_start"] {
        if let Some(address) = image.symbol(symbol)
            && entries.insert(address)
        {
            let bound = image.analysis.bound_with(address, &image.resolutions)?;
            roots.push(report.root(&format!("entry:{symbol}"), &bound)?);
        }
    }
    for (index, &address) in image.resolutions.task_roots().iter().enumerate() {
        let bound = image.analysis.bound_with(address, &image.resolutions)?;
        roots.push(report.root(&format!("T{index}"), &bound)?);
    }
    if image
        .contract
        .as_ref()
        .is_some_and(|contract| image.symbol(&contract.interrupts.table_symbol).is_some())
    {
        let stacks = crate::interrupts::interrupt_stacks_of(&image)?;
        for hart in &stacks.harts {
            for level in &hart.levels {
                roots.push(
                    report.root(&format!("hart{}-P{}", hart.core, level.level), &level.bound)?,
                );
            }
            roots.push(report.root(
                &format!("hart{}-exception", hart.core),
                &hart.exception.bound,
            )?);
        }
    } else {
        omitted.push("IRQ contexts: no staged interrupt table; no IRQ completeness claim.".into());
    }
    oer_tools_os_durable::create_directories(
        environment.fs,
        output,
        oer_tools_os_durable::jsonl::Durability::Cached,
    )?;
    let part = report.part(StackReport::Runtime, roots, omitted);
    crate::write_over(environment.fs, output.join(part.file()), part.render())?;
    Ok(())
}

/// Linked implementations selected by policy, plus explicit unmatched selectors.
pub struct Report<'a> {
    image: &'a Image,
    targets: BTreeMap<u32, BTreeSet<String>>,
    unmatched: Vec<&'a str>,
}

pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().expect("split always has one item");
    let Some(mut remaining) = name.strip_prefix(first) else {
        return false;
    };
    let rest: Vec<_> = parts.collect();
    if rest.is_empty() {
        return remaining.is_empty();
    }
    for (index, part) in rest.iter().enumerate() {
        if index + 1 == rest.len() {
            return remaining.ends_with(part);
        }
        let Some(at) = remaining.find(part) else {
            return false;
        };
        remaining = &remaining[at + part.len()..];
    }
    true
}

impl<'a> Report<'a> {
    pub fn new(image: &'a Image, policy: &'a StackPolicy) -> Self {
        let mut targets = BTreeMap::<u32, BTreeSet<String>>::new();
        let mut unmatched = Vec::new();
        // Inspect aliases as well as the display name, including ROM companions.
        let patterns: BTreeSet<_> = image
            .observed_functions
            .iter()
            .chain(&policy.observed_functions)
            .collect();
        for pattern in patterns {
            let mut found = false;
            for (&address, facts) in &image.analysis.functions {
                let names: BTreeSet<_> = facts
                    .function
                    .names
                    .iter()
                    .map(|name| oer_tools_analysis_elf::demangle(name))
                    .filter(|name| matches(pattern, name))
                    .collect();
                if !names.is_empty() {
                    found = true;
                    targets.entry(address.get()).or_default().extend(names);
                }
            }
            if !found {
                unmatched.push(pattern.as_str());
            }
        }
        Self {
            image,
            targets,
            unmatched,
        }
    }

    /// The record's part of `roots` of `stack`, and what it does not
    /// report, a line each.
    pub fn part(&self, stack: StackReport, roots: Vec<ReachedRoot>, omitted: Vec<String>) -> Part {
        Part::Reachability {
            stack,
            reachability: oer_tools_image_report::stack::Reachability {
                analysis_resources: crate::stack::budget::resources_json(&self.image.resources),
                observed: self
                    .targets
                    .iter()
                    .map(|(&address, aliases)| Observed {
                        address,
                        aliases: aliases.iter().cloned().collect(),
                    })
                    .collect(),
                unmatched: self
                    .unmatched
                    .iter()
                    .map(|&pattern| pattern.to_owned())
                    .collect(),
                roots,
                omitted,
            },
        }
    }

    /// What the root `label` of `bound` reaches of the observed functions.
    ///
    /// # Errors
    ///
    /// A reached function has no first-discovery witness.
    pub fn root(&self, label: &str, bound: &Bound) -> super::Result<ReachedRoot> {
        let mut witnesses = Vec::new();
        for &address in self.targets.keys() {
            if !bound.reached.contains(&Address::new(address)) {
                continue;
            }
            let witness = bound.witness(Address::new(address)).ok_or_else(|| {
                format!("{label}: the reached function {address:#010x} has no witness")
            })?;
            witnesses.push(Witness {
                target: address,
                steps: witness
                    .into_iter()
                    .map(|(callee, parent)| WitnessStep {
                        caller: parent.caller.get(),
                        site: parent.site.get(),
                        callee: callee.get(),
                        callee_function: self.image.function_at(callee),
                    })
                    .collect(),
            });
        }
        Ok(ReachedRoot {
            label: label.to_owned(),
            entry: bound.root.get(),
            entry_function: self.image.function_at(bound.root),
            witnesses,
            holes: bound
                .unresolved
                .iter()
                .map(|&(place, reason)| Hole {
                    site: place.address().map(Address::get),
                    reason: reason.to_string(),
                    function: place.address().map_or_else(
                        || "the image".to_owned(),
                        |site| self.image.function_at(site),
                    ),
                })
                .collect(),
            assumptions: bound.assumptions.iter().map(ToString::to_string).collect(),
        })
    }
}

#[cfg(test)]
mod tests;

/// A probe's ELF: its path, the stem of its reports and its link's facts.
#[derive(Clone, Copy, Debug)]
pub struct ProbeElf<'a> {
    pub path: &'a std::path::Path,
    pub output: &'a std::path::Path,
    pub taken: &'a oer_tools_image_stack::taken::Fact,
}
