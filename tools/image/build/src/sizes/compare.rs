//! Size comparison: `CLAUDE.md`, "Sizes"; growth is reported, never a stop.
use crate::Result;
use oer_tools_image_report::Report;
use oer_tools_image_report::growth::{Diff, Verdict, compare, compiler_flags};
use oer_tools_image_report::memory::{Measurements, Memory};
use oer_tools_os_durable::{FileSystem, Kind};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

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

#[cfg(test)]
mod tests;
