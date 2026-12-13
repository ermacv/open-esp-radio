//! Size comparison: `CLAUDE.md`, "Sizes"; growth is reported, never a stop.
use crate::Result;
use oer_tools_image_report::memory::{Measurements, Memory, Section};
use oer_tools_image_report::{Provenance, Report};
use oer_tools_os_durable::{FileSystem, Kind};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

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

#[derive(Debug, Default)]
pub struct Comparison {
    pub verdict: Verdict,
    pub output: String,
}

/// The size comparison of every image summary below `head` in `fs` with
/// the one of the same image below `base`.
pub fn compare_directories(fs: &dyn FileSystem, base: &Path, head: &Path) -> Result<Comparison> {
    let base = summaries(fs, base)?;
    let head = summaries(fs, head)?;
    if base.keys().ne(head.keys()) {
        return Err("incompatible image sets in size output directories".into());
    }
    let mut result = Comparison::default();
    result
        .output
        .push_str("| Image | Net code growth B | Verdict |\n| --- | ---: | --- |\n");
    let mut details = String::new();
    for (image, base) in base {
        let (verdict, code, shown) = compare(&base, &head[&image])?;
        result.verdict = result.verdict.max(verdict);
        let _ = writeln!(result.output, "| {image} | {code:+} | {verdict} |");
        let _ = writeln!(details, "\n{image}\n{shown}");
    }
    result.output.push_str(&details);
    let _ = writeln!(result.output, "\noverall: {}", result.verdict);
    Ok(result)
}

fn summaries(fs: &dyn FileSystem, directory: &Path) -> Result<BTreeMap<String, Report>> {
    fn visit(
        fs: &dyn FileSystem,
        directory: &Path,
        out: &mut BTreeMap<String, Report>,
    ) -> Result<()> {
        if fs.kind(&directory.join(super::FILE))? == Some(Kind::File) {
            let summary = Report::read(fs, directory)?;
            let p = &summary.provenance;
            let key = format!(
                "{}/{} [{}; {}]",
                p.chip,
                p.binary,
                p.features.join(","),
                match p.purpose {
                    oer_tools_image_bundle::Purpose::Analysis => "analysis",
                    oer_tools_image_bundle::Purpose::Flash => "flash",
                }
            );
            if out.insert(key.clone(), summary).is_some() {
                return Err(format!("duplicate image summary: {key}").into());
            }
            return Ok(());
        }
        if fs.kind(&directory.join(oer_tools_image_bundle::MANIFEST))? == Some(Kind::File) {
            return Err(format!(
                "missing {} beside {}",
                super::FILE,
                directory.join(oer_tools_image_bundle::MANIFEST).display()
            )
            .into());
        }
        let mut children = fs.read_dir(directory)?;
        children.sort();
        for child in children {
            let path = directory.join(&child);
            if crate::entry_kind(fs, &path)? == Some(Kind::Directory)
                && !child.to_string_lossy().starts_with('.')
            {
                visit(fs, &path, out)?;
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    visit(fs, directory, &mut out)?;
    if out.is_empty() {
        return Err(format!("no {} in {}", super::FILE, directory.display()).into());
    }
    Ok(out)
}

/// An explicit composition budget. Recipes may differ; each SRAM section and
/// allocated stack is held to the sum of the baselines. Input summaries retain
/// their real provenance. This does not reinterpret a sum as a linked image.
pub fn compare_composition(
    base: &Path,
    additional: &[std::path::PathBuf],
    head: &Path,
) -> Result<Comparison> {
    let read = |path: &Path| -> Result<Report> {
        Report::from_bytes(&std::fs::read(path.join(super::FILE))?)
    };
    let mut paths = BTreeSet::new();
    let mut baselines = Vec::new();
    for path in std::iter::once(base).chain(additional.iter().map(|p| p.as_path())) {
        if !paths.insert(path.canonicalize()?) {
            return Err("a composition baseline is listed twice".into());
        }
        baselines.push(read(path)?);
    }
    composition(&baselines, &read(head)?)
}

fn composition(baselines: &[Report], head: &Report) -> Result<Comparison> {
    if baselines.len() < 2 {
        return Err("a composition needs at least two baseline images".into());
    }
    let mut sum = BTreeMap::<String, Measurements>::new();
    let mut output = String::from(
        "Composition budget: SRAM sections and allocated stacks must fit the baseline sum.\n\n| Image / ELF | Code B | Read-only B | SRAM B | Writable PSRAM B | Allocated stacks B | Max frame B | Max type/future B |\n| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n",
    );
    for baseline in baselines {
        let (a, b) = (&baseline.provenance, &head.provenance);
        if baseline.schema != oer_tools_image_report::SCHEMA
            || head.schema != oer_tools_image_report::SCHEMA
            || baseline.memory.type_min_bytes != head.memory.type_min_bytes
            || baseline.memory.elfs.keys().ne(head.memory.elfs.keys())
            || a.chip != b.chip
            || a.target != b.target
            || a.rustc != b.rustc
            || a.profile != b.profile
            || a.profile_settings != b.profile_settings
            || compiler_flags(&a.flags) != compiler_flags(&b.flags)
        {
            return Err(
                "incompatible composition compiler, target, profile, flags or ELF inventory".into(),
            );
        }
        for (elf, measurements) in &baseline.memory.elfs {
            composition_row(
                &mut output,
                &format!("{} [{}] / {elf}", a.package, a.features.join(",")),
                measurements,
            );
            let total = sum.entry(elf.clone()).or_default();
            for (name, section) in &measurements.sections {
                // Empty linker placeholders have no budget or placement;
                // their ELF flags can differ from a populated section.
                if section.bytes == 0 {
                    continue;
                }
                if let Some(previous) = total.sections.get_mut(name) {
                    if (
                        previous.memory,
                        previous.class,
                        previous.nobits,
                        previous.executable,
                        previous.writable,
                    ) != (
                        section.memory,
                        section.class,
                        section.nobits,
                        section.executable,
                        section.writable,
                    ) {
                        return Err(format!(
                            "composition section `{name}` has different storage classes"
                        )
                        .into());
                    }
                    previous.bytes = previous
                        .bytes
                        .checked_add(section.bytes)
                        .ok_or("composition section overflow")?;
                    previous.filler.extend(section.filler.iter().cloned());
                } else {
                    total.sections.insert(name.clone(), section.clone());
                }
            }
            for (name, bytes) in &measurements.allocated_stacks {
                let entry = total.allocated_stacks.entry(name.clone()).or_default();
                *entry = entry
                    .checked_add(*bytes)
                    .ok_or("composition stack overflow")?;
            }
            // Types/frames are inventories, not allocation budgets. Retain
            // distinct names and the largest same-named layout for reporting.
            for (name, bytes) in &measurements.types {
                let entry = total.types.entry(name.clone()).or_default();
                *entry = (*entry).max(*bytes);
            }
            for (name, frames) in &measurements.frames {
                total.frames.entry(name.clone()).or_default().extend(frames);
            }
            for (memory, values) in &measurements.totals {
                let entry = total.totals.entry(*memory).or_default();
                entry.code = entry
                    .code
                    .checked_add(values.code)
                    .ok_or("composition code overflow")?;
                entry.read_only = entry
                    .read_only
                    .checked_add(values.read_only)
                    .ok_or("composition read-only overflow")?;
                entry.ram = entry
                    .ram
                    .checked_add(values.ram)
                    .ok_or("composition RAM overflow")?;
                entry.filler = entry
                    .filler
                    .checked_add(values.filler)
                    .ok_or("composition filler overflow")?;
            }
        }
    }
    let mut diff = Diff::default();
    for (elf, measurements) in &sum {
        composition_row(&mut output, &format!("baseline sum / {elf}"), measurements);
        composition_row(
            &mut output,
            &format!("head / {elf}"),
            &head.memory.elfs[elf],
        );
        diff.measurements(elf, measurements, &head.memory.elfs[elf]);
    }
    output.push_str(&diff.output);
    let _ = writeln!(output, "\nComposition verdict: {}", diff.verdict);
    Ok(Comparison {
        verdict: diff.verdict,
        output,
    })
}

fn composition_row(output: &mut String, name: &str, measurements: &Measurements) {
    let totals = |select: fn(&oer_tools_image_report::memory::Totals) -> u64| -> u128 {
        measurements
            .totals
            .values()
            .map(|value| u128::from(select(value)))
            .sum()
    };
    let ram = |memory: Memory| measurements.totals.get(&memory).map_or(0, |v| v.ram);
    let _ = writeln!(
        output,
        "| {name} | {} | {} | {} | {} | {} | {} | {} |",
        totals(|v| v.code),
        totals(|v| v.read_only),
        ram(Memory::Sram),
        ram(Memory::Psram),
        measurements
            .allocated_stacks
            .values()
            .map(|bytes| u128::from(*bytes))
            .sum::<u128>(),
        measurements
            .frames
            .values()
            .flatten()
            .max()
            .copied()
            .unwrap_or(0),
        measurements.types.values().max().copied().unwrap_or(0)
    );
}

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

fn compiler_flags(
    flags: &BTreeMap<String, BTreeMap<String, String>>,
) -> BTreeMap<&str, BTreeMap<&str, &str>> {
    flags
        .iter()
        .map(|(elf, values)| {
            (
                elf.as_str(),
                values
                    .iter()
                    .filter(|(key, _)| {
                        !key.starts_with("OPEN_RADIO_TASK_STACK_HART")
                            && !key.starts_with("OPEN_RADIO_IRQ_STACK_HART")
                    })
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect(),
            )
        })
        .collect()
}

fn compare(a: &Report, b: &Report) -> Result<(Verdict, i128, String)> {
    if a.schema != oer_tools_image_report::SCHEMA
        || b.schema != oer_tools_image_report::SCHEMA
        || a.memory.type_min_bytes != b.memory.type_min_bytes
        || !compatible(&a.provenance, &b.provenance)
        || a.memory.elfs.keys().ne(b.memory.elfs.keys())
    {
        return Err("incompatible size provenance: image, compiler, target, profile, flags, features, configuration or ELF set differs".into());
    }
    let mut diff = Diff::default();
    let code_growth = code_bytes(b) - code_bytes(a);
    for (elf, a) in &a.memory.elfs {
        let b = &b.memory.elfs[elf];
        diff.measurements(elf, a, b);
    }
    if !a.memory.image_files.is_empty() || !b.memory.image_files.is_empty() {
        diff.output.push_str(
            "\n| Image file | Base B | Head B | Delta B |\n| --- | ---: | ---: | ---: |\n",
        );
        for name in keys(&a.memory.image_files, &b.memory.image_files) {
            let before = a.memory.image_files.get(name).copied().unwrap_or(0);
            let after = b.memory.image_files.get(name).copied().unwrap_or(0);
            let _ = writeln!(
                diff.output,
                "| {name} | {before} | {after} | {:+} |",
                i128::from(after) - i128::from(before)
            );
            if before != after {
                diff.verdict = diff.verdict.max(Verdict::Report);
            }
        }
    }
    if a.memory.embedded_payloads != b.memory.embedded_payloads {
        let _ = writeln!(
            diff.output,
            "embedded payload copies (excluded from code): {:?} → {:?}",
            a.memory.embedded_payloads, b.memory.embedded_payloads
        );
    }
    Ok((diff.verdict, code_growth, diff.output))
}

fn code_bytes(summary: &Report) -> i128 {
    let contents: i128 = summary
        .memory
        .elfs
        .values()
        .flat_map(|m| m.sections.values())
        .map(|s| i128::from(s.image_content_bytes()))
        .sum();
    contents
        - summary
            .memory
            .embedded_payloads
            .iter()
            .map(|p| i128::from(p.bytes))
            .sum::<i128>()
}

#[derive(Default)]
struct Diff {
    verdict: Verdict,
    output: String,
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
        let delta = i128::from(after) - i128::from(before);
        let _ = writeln!(
            self.output,
            "| {elf} | {kind} | `{name}` | {before} | {after} | {delta:+} |"
        );
        if highlight && after > before {
            let _ = writeln!(self.output, "GROWTH: {elf} {kind} `{name}` {delta:+} B");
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
            let _ = writeln!(self.output, "\n{label} {kind}s ({elf}):");
            for (name, bytes) in names {
                let _ = writeln!(
                    self.output,
                    "- {label} {kind} ({elf}): `{name}` ({bytes:?} B)"
                );
            }
        }
    }
    fn measurements(&mut self, elf: &str, a: &Measurements, b: &Measurements) {
        let _ = writeln!(
            self.output,
            "\n| ELF | Kind | Name | Base B | Head B | Delta B |\n| --- | --- | --- | ---: | ---: | ---: |"
        );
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
                before.map_or(0, |s| s.filler.iter().map(|r| r.bytes).sum()),
                after.map_or(0, |s| s.filler.iter().map(|r| r.bytes).sum()),
                false,
            );
            if before != after {
                self.verdict = self.verdict.max(Verdict::Report);
                if before.map(|s| (&s.memory, s.class, s.nobits, s.executable, s.writable))
                    != after.map(|s| (&s.memory, s.class, s.nobits, s.executable, s.writable))
                {
                    let _ = writeln!(self.output, "section `{name}`: {:?} → {:?}", before, after);
                    if before.is_some()
                        && after.is_some_and(Section::is_sram)
                        && !before.is_some_and(Section::is_sram)
                    {
                        let _ = writeln!(self.output, "GROWTH: {elf} `{name}` moved into SRAM");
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
                let _ = writeln!(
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
                let mut counts = BTreeMap::new();
                if let Some(before) = before {
                    for hole in &before.holes {
                        *counts
                            .entry((&hole.function, &hole.inline_chain, &hole.reason))
                            .or_insert(0usize) += 1;
                    }
                }
                for hole in &after.holes {
                    let remaining = counts
                        .entry((&hole.function, &hole.inline_chain, &hole.reason))
                        .or_default();
                    if *remaining != 0 {
                        *remaining -= 1;
                    } else {
                        self.verdict = self.verdict.max(Verdict::Report);
                        let _ = writeln!(
                            self.output,
                            "new hole: {}+{:#x}: {}; inline chain {:?} ({elf} bound `{name}`)",
                            hole.function, hole.offset, hole.reason, hole.inline_chain
                        );
                    }
                }
                if before.is_some_and(|b| {
                    b.complete != after.complete
                        || b.assumptions != after.assumptions
                        || b.root != after.root
                }) {
                    let _ = writeln!(
                        self.output,
                        "bound `{name}`: root `{}`, complete {}, assumptions {:?}",
                        after.root, after.complete, after.assumptions
                    );
                }
            }
        }
        self.inventory(elf, "function", &a.frames, &b.frames);
        self.inventory(elf, "type", &a.types, &b.types);
        let _ = writeln!(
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

#[cfg(test)]
mod tests;
