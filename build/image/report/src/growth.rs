//! What grew and shrank between two records' memory, section by section:
//! `CLAUDE.md`, "Sizes"; growth is reported, never a stop. `cargo fw
//! sizes` prints it a pair of images, and `cargo fw compare` with the
//! rest of the two records.

use std::collections::{BTreeMap, BTreeSet};

use crate::memory::{Measurements, Section};
use crate::{Provenance, Report, Result};

/// Whether two records' memory differ.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Verdict {
    #[default]
    Same,
    Report,
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Same => "same",
            Self::Report => "report",
        })
    }
}

/// Whether two builds are of one image, so that their sizes compare: the
/// commit, its dirt and the stacks' allocation flags may differ.
fn compatible(a: &Provenance, b: &Provenance) -> bool {
    a.chip == b.chip
        && a.package == b.package
        && a.binary == b.binary
        && a.target == b.target
        && a.profile == b.profile
        && a.profile_settings == b.profile_settings
        && a.features == b.features
        && a.default_features == b.default_features
        && a.instrumentation == b.instrumentation
        && a.purpose == b.purpose
        && a.layout_seed == b.layout_seed
        && a.configuration_sha256 == b.configuration_sha256
        && a.rustc == b.rustc
        && a.stack_policy == b.stack_policy
        && compiler_flags(&a.flags) == compiler_flags(&b.flags)
}

/// The compiler flags of each ELF but the stacks' allocation, which the
/// allocation rule reports.
pub fn compiler_flags(
    flags: &BTreeMap<String, BTreeMap<String, String>>,
) -> BTreeMap<&str, BTreeMap<&str, &str>> {
    flags
        .iter()
        .map(|(elf, values)| {
            (
                elf.as_str(),
                values
                    .iter()
                    .filter(|(key, _)| !oer_build_chip_facts::stacks::is_layout_environment(key))
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect(),
            )
        })
        .collect()
}

fn delta(before: u64, after: u64) -> i128 {
    i128::from(after).saturating_sub(i128::from(before))
}

/// The memory of `a` against `b`: the verdict, the net code growth in
/// bytes and the changes' text.
///
/// # Errors
///
/// The two are not of one image, type threshold or ELF set.
pub fn compare(a: &Report, b: &Report) -> Result<(Verdict, i128, String)> {
    if a.memory.type_min_bytes != b.memory.type_min_bytes
        || !compatible(&a.provenance, &b.provenance)
        || a.memory.elfs.keys().ne(b.memory.elfs.keys())
    {
        return Err("incompatible size provenance: image, compiler, target, profile, flags, features, layout seed, configuration or ELF set differs".into());
    }
    let mut diff = Diff::default();
    let code_growth = code_bytes(b).saturating_sub(code_bytes(a));
    for ((elf, a), b) in a.memory.elfs.iter().zip(b.memory.elfs.values()) {
        diff.measurements(elf, a, b);
    }
    diff.analysis(a, b);
    if !a.memory.image_files.is_empty() || !b.memory.image_files.is_empty() {
        diff.output.push_str(
            "\n| Image file | Base B | Head B | Delta B |\n| --- | ---: | ---: | ---: |\n",
        );
        for name in keys(&a.memory.image_files, &b.memory.image_files) {
            let before = a.memory.image_files.get(name).copied().unwrap_or(0);
            let after = b.memory.image_files.get(name).copied().unwrap_or(0);
            push_line!(
                diff.output,
                "| {name} | {before} | {after} | {:+} |",
                delta(before, after)
            );
            if before != after {
                diff.verdict = diff.verdict.max(Verdict::Report);
            }
        }
    }
    if a.memory.embedded_payloads != b.memory.embedded_payloads {
        push_line!(
            diff.output,
            "embedded payload copies (excluded from code): {:?} → {:?}",
            a.memory.embedded_payloads,
            b.memory.embedded_payloads
        );
    }
    Ok((diff.verdict, code_growth, diff.output))
}

/// The passes of each copy on a longest path of `report`, by its root, size,
/// caller and source file: a line moves with any change above it.
fn path_copies(report: &Report) -> BTreeMap<String, u64> {
    let mut found: BTreeMap<String, u64> = BTreeMap::new();
    for part in &report.analysis.parts {
        if let crate::Part::Copies { copies } = part {
            for (copy, passes) in copies.on_paths() {
                let name = format!(
                    "{}: {} bytes in {} at {}",
                    copy.root,
                    copy.size(),
                    copy.caller,
                    crate::compare::file_of(copy.line)
                );
                let count = found.entry(name).or_default();
                *count = count.saturating_add(passes);
            }
        }
    }
    found
}

fn generics(report: &Report) -> Option<&crate::generics::Generics> {
    report.analysis.parts.iter().find_map(|part| match part {
        crate::Part::Generics { generics } => Some(generics),
        _ => None,
    })
}

/// The record's code: every section's image content less the payloads its
/// files embed, counted once through their own ELF.
fn code_bytes(summary: &Report) -> i128 {
    let contents = summary
        .memory
        .elfs
        .values()
        .flat_map(|m| m.sections.values())
        .fold(0_i128, |sum, s| {
            sum.saturating_add(i128::from(s.image_content_bytes()))
        });
    let embedded = summary
        .memory
        .embedded_payloads
        .iter()
        .fold(0_i128, |sum, p| sum.saturating_add(i128::from(p.bytes)));
    contents.saturating_sub(embedded)
}

/// The changes found so far, and whether any is to report.
#[derive(Default)]
pub struct Diff {
    pub verdict: Verdict,
    pub output: String,
}

impl Diff {
    /// Every changed entry is a row of the table; growth of a `highlight`
    /// entry (an SRAM section or an allocated stack) also gets a `GROWTH:`
    /// line. Nothing stops.
    fn change(
        &mut self,
        elf: &str,
        kind: &str,
        name: &str,
        before: u64,
        after: u64,
        highlight: bool,
    ) {
        if before == after {
            return;
        }
        self.verdict = self.verdict.max(Verdict::Report);
        let delta = delta(before, after);
        push_line!(
            self.output,
            "| {elf} | {kind} | `{name}` | {before} | {after} | {delta:+} |"
        );
        if highlight && after > before {
            push_line!(self.output, "GROWTH: {elf} {kind} `{name}` {delta:+} B");
        }
    }

    fn inventory<T: std::fmt::Debug>(
        &mut self,
        elf: &str,
        kind: &str,
        a: &BTreeMap<String, T>,
        b: &BTreeMap<String, T>,
    ) {
        for (label, from, to) in [("new", b, a), ("removed", a, b)] {
            let names: Vec<_> = from
                .iter()
                .filter(|(name, _)| !to.contains_key(*name))
                .collect();
            if names.is_empty() {
                continue;
            }
            self.verdict = self.verdict.max(Verdict::Report);
            push_line!(self.output, "\n{label} {kind}s ({elf}):");
            for (name, bytes) in names {
                push_line!(
                    self.output,
                    "- {label} {kind} ({elf}): `{name}` ({bytes:?} B)"
                );
            }
        }
    }

    /// What the analysis of the runtime of `a` and `b` found that costs time
    /// or code: the copies on each root's longest path, by how often it passes
    /// them, and the generic functions.
    fn analysis(&mut self, a: &Report, b: &Report) {
        push_line!(
            self.output,
            "\n| ELF | Kind | Name | Base | Head | Delta |\n| --- | --- | --- | ---: | ---: | ---: |"
        );
        let (before, after) = (path_copies(a), path_copies(b));
        for name in keys(&before, &after) {
            self.change(
                "runtime",
                "passes of a copy on the longest path",
                name,
                before.get(name).copied().unwrap_or(0),
                after.get(name).copied().unwrap_or(0),
                false,
            );
        }
        let none = crate::generics::Generics::default();
        let (before, after) = (
            &generics(a).unwrap_or(&none).functions,
            &generics(b).unwrap_or(&none).functions,
        );
        for name in keys(before, after) {
            let (was, is) = (
                before.get(name).copied().unwrap_or_default(),
                after.get(name).copied().unwrap_or_default(),
            );
            self.change(
                "runtime",
                "generic function, bytes",
                name,
                was.bytes,
                is.bytes,
                false,
            );
            self.change(
                "runtime",
                "generic function, instances",
                name,
                was.instances,
                is.instances,
                false,
            );
        }
    }

    /// The changes of one ELF's measurements `a` to `b`.
    pub fn measurements(&mut self, elf: &str, a: &Measurements, b: &Measurements) {
        push_line!(
            self.output,
            "\n| ELF | Kind | Name | Base B | Head B | Delta B |\n| --- | --- | --- | ---: | ---: | ---: |"
        );
        let filler = |section: Option<&Section>| {
            section.map_or(0, |s| {
                s.filler
                    .iter()
                    .fold(0_u64, |sum, r| sum.saturating_add(r.bytes))
            })
        };
        for name in keys(&a.sections, &b.sections) {
            let before = a.sections.get(name);
            let after = b.sections.get(name);
            self.change(
                elf,
                "section",
                name,
                before.map_or(0, |s| s.bytes),
                after.map_or(0, |s| s.bytes),
                after.is_some_and(Section::is_sram),
            );
            self.change(
                elf,
                "linker filler",
                name,
                filler(before),
                filler(after),
                false,
            );
            if before != after {
                self.verdict = self.verdict.max(Verdict::Report);
                if before.map(|s| (&s.memory, s.class, s.nobits, s.executable, s.writable))
                    != after.map(|s| (&s.memory, s.class, s.nobits, s.executable, s.writable))
                {
                    push_line!(self.output, "section `{name}`: {:?} → {:?}", before, after);
                    if before.is_some()
                        && after.is_some_and(Section::is_sram)
                        && !before.is_some_and(Section::is_sram)
                    {
                        push_line!(self.output, "GROWTH: {elf} `{name}` moved into SRAM");
                    }
                }
            }
        }
        for name in keys(&a.allocated_stacks, &b.allocated_stacks) {
            let before = a.allocated_stacks.get(name);
            let after = b.allocated_stacks.get(name);
            self.change(
                elf,
                "allocated stack",
                name,
                before.copied().unwrap_or(0),
                after.copied().unwrap_or(0),
                true,
            );
        }
        self.values(elf, "type", &a.types, &b.types);
        // Retain multiplicity; compare every implementation in sorted order.
        for name in keys(&a.frames, &b.frames) {
            let (Some(before), Some(after)) = (a.frames.get(name), b.frames.get(name)) else {
                continue;
            };
            if before != after {
                self.verdict = self.verdict.max(Verdict::Report);
            }
            if before.len() != after.len() {
                push_line!(
                    self.output,
                    "frame `{name}` implementations: {} → {}",
                    before.len(),
                    after.len()
                );
            }
            for index in 0..before.len().max(after.len()) {
                self.change(
                    elf,
                    "frame",
                    name,
                    before.get(index).copied().unwrap_or(0),
                    after.get(index).copied().unwrap_or(0),
                    false,
                );
            }
        }
        for name in keys(&a.bounds, &b.bounds) {
            let before = a.bounds.get(name);
            let after = b.bounds.get(name);
            self.change(
                elf,
                "bound",
                name,
                before.map_or(0, |s| s.bytes),
                after.map_or(0, |s| s.bytes),
                false,
            );
            self.change(
                elf,
                "root maximum frame",
                name,
                before.map_or(0, |s| s.maximum_frame),
                after.map_or(0, |s| s.maximum_frame),
                false,
            );
            if before != after {
                self.verdict = self.verdict.max(Verdict::Report);
            }
            if let Some(after) = after {
                let mut counts: BTreeMap<_, usize> = BTreeMap::new();
                if let Some(before) = before {
                    for hole in &before.holes {
                        let count = counts
                            .entry((&hole.function, &hole.inline_chain, &hole.reason))
                            .or_insert(0);
                        *count = count.saturating_add(1);
                    }
                }
                for hole in &after.holes {
                    let remaining = counts
                        .entry((&hole.function, &hole.inline_chain, &hole.reason))
                        .or_default();
                    if *remaining != 0 {
                        *remaining = remaining.saturating_sub(1);
                    } else {
                        self.verdict = self.verdict.max(Verdict::Report);
                        push_line!(
                            self.output,
                            "new hole: {}{}: {}; inline chain {:?} ({elf} bound `{name}`)",
                            hole.function,
                            hole.offset
                                .map_or_else(String::new, |offset| format!("+{offset:#x}")),
                            hole.reason,
                            hole.inline_chain
                        );
                    }
                }
                if before.is_some_and(|b| b.complete != after.complete || b.root != after.root) {
                    push_line!(
                        self.output,
                        "bound `{name}`: root `{}`, complete {}",
                        after.root,
                        after.complete
                    );
                }
            }
        }
        self.inventory(elf, "function", &a.frames, &b.frames);
        self.inventory(elf, "type", &a.types, &b.types);
        push_line!(
            self.output,
            "analysis {elf}: work {} → {} / {}; partial functions {} → {}; partial bounds {} → {}",
            a.resources.work_units,
            b.resources.work_units,
            b.resources.work_limit,
            a.resources.partial_functions,
            b.resources.partial_functions,
            a.resources.partial_bounds,
            b.resources.partial_bounds
        );
    }

    fn values(
        &mut self,
        elf: &str,
        kind: &str,
        a: &BTreeMap<String, u64>,
        b: &BTreeMap<String, u64>,
    ) {
        for name in keys(a, b) {
            let (Some(&before), Some(&after)) = (a.get(name), b.get(name)) else {
                continue;
            };
            self.change(elf, kind, name, before, after, false);
        }
    }
}

fn keys<'a, T>(a: &'a BTreeMap<String, T>, b: &'a BTreeMap<String, T>) -> BTreeSet<&'a str> {
    a.keys().chain(b.keys()).map(String::as_str).collect()
}
