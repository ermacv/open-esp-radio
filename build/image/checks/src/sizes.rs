//! Image size measurements. These observe the checks' existing analysis;
//! they neither run an analysis nor decide a check's verdict. What they
//! measure is the record's ([`oer_build_image_report::memory`]).
use crate::{Result, stack::Image};
use oer_build_chip_profile::{Profile, policy::StackBounds};
use oer_build_image_report::memory::{
    Filler, Hole, Measurements, Memory, Resources, Section, SectionClass, StackBound,
};
use oer_build_image_stack::Bound;
use oer_portable_values_address_space::Offset;
use std::collections::{BTreeMap, BTreeSet};

mod padding;
mod types;

/// Reobserve an existing ELF with the normal, unchanged analysis budget.
/// No compilation, linking or check reports are produced.
pub fn remeasure(
    parent: oer_os_process::Parent,
    environment: crate::stack::Environment<'_>,
    root: &std::path::Path,
    profile: &Profile,
    policy: &oer_build_chip_profile::policy::StackPolicy,
    elf: &std::path::Path,
    (link, own_reviews): (crate::stack::Link<'_>, &[crate::stack::CoverageReview]),
) -> Result<Measurements> {
    let bootstrap = link.stage == oer_build_chip_facts::roots::Stage::Bootstrap;
    let runtime;
    let profile = if bootstrap {
        profile
    } else {
        runtime = policy.runtime_profile(profile)?;
        &runtime
    };
    let image = Image::read(parent, environment.fs, root, profile, elf, link)?;
    let mut measured = measure(&image, profile)?;
    let tasks = if bootstrap {
        policy
            .stacks()?
            .bootstrap_stack
            .map(|s| oer_build_chip_profile::policy::StackRoot::bootstrap(s).map(|root| vec![root]))
            .transpose()?
            .unwrap_or_default()
    } else {
        policy.runtime_stacks()
    };
    let reviews = crate::stack::CoveragePolicy::of_image(&profile.facts.id, own_reviews)?;
    let audit = crate::stack::StackAudit::of(&reviews, &image, policy, &tasks)?;
    for stack in &audit.stacks {
        task(&mut measured, &image, stack)?;
    }
    if !bootstrap && profile.facts.interrupts.is_some() {
        interrupts(
            &mut measured,
            &image,
            &crate::interrupts::interrupt_stacks_of(&image)?,
        )?;
    }
    Ok(measured)
}

pub(crate) fn measure(image: &Image, profile: &Profile) -> Result<Measurements> {
    let file = oer_analysis_elf::Executable::read(&image.elf)?;
    let memory = profile
        .facts
        .memory
        .as_ref()
        .ok_or("sizes: chip has no memory map")?;
    // A chip without `[staged]` links no staged image, so none of its
    // sections fills a staged contract.
    let pages = profile.facts.staged.as_ref().map(padding::Pages::of);
    let mut out = Measurements::default();
    for section in file.sections().filter(|section| section.allocated) {
        let end = section
            .address
            .checked_add(section.size)
            .ok_or("section address overflow")?;
        let attributes = memory
            .region_of(section.address, end)
            .ok_or_else(|| {
                format!(
                    "sizes: section {} at {:#x}..{end:#x} is outside the chip memory map",
                    section.name, section.address
                )
            })?
            .attributes;
        let kind = match (attributes.cached(), attributes.writable()) {
            (false, _) => Memory::Sram,
            (true, true) => Memory::Psram,
            (true, false) => Memory::Flash,
        };
        let filler = pages.map_or_else(Vec::new, |pages| padding::ranges(&file, &section, pages));
        let measured = Section {
            memory: kind,
            class: if filler
                .iter()
                .any(|r| r.address == section.address && r.bytes == section.size)
            {
                SectionClass::Filler
            } else if section.executable {
                SectionClass::Code
            } else if section.writable {
                SectionClass::Writable
            } else {
                SectionClass::ReadOnly
            },
            filler,
            nobits: section.nobits,
            executable: section.executable,
            writable: section.writable,
            address: section.address,
            bytes: section.size,
        };
        let total = out.totals.entry(kind).or_default();
        match measured.class {
            SectionClass::Code if !measured.nobits => total.code += measured.image_content_bytes(),
            SectionClass::ReadOnly if !measured.nobits => {
                total.read_only += measured.image_content_bytes()
            }
            SectionClass::Filler => {}
            _ => {}
        }
        total.filler += measured.filler.iter().map(|r| r.bytes).sum::<u64>();
        if measured.is_ram() {
            total.ram += measured.bytes;
        }
        if out.sections.insert(section.name.into(), measured).is_some() {
            return Err(format!("sizes: duplicate section {}", section.name).into());
        }
    }
    let functions: BTreeMap<_, _> = image.functions.iter().map(|f| (f.address, f)).collect();
    for (&address, &bytes) in &image.stack_sizes {
        let function = functions
            .get(&address)
            .ok_or_else(|| format!("sizes: unnamed frame at {address:#x}"))?;
        for name in &function.names {
            out.frames
                .entry(oer_analysis_elf::demangle(name))
                .or_default()
                .push(u64::from(bytes.get()));
        }
    }
    for frames in out.frames.values_mut() {
        frames.sort_unstable();
    }
    out.types = types::read(&file)?;
    out.resources = Resources {
        work_units: image.resources.usage.work_units,
        work_limit: crate::stack::budget::LIMITS.work_units,
        partial_functions: image
            .analysis
            .functions
            .values()
            .filter(|f| !f.complete)
            .count(),
        partial_bounds: 0,
    };
    Ok(out)
}

pub(crate) fn task(
    measurements: &mut Measurements,
    image: &Image,
    stack: &crate::stack::StackBound,
) -> Result<()> {
    measurements
        .allocated_stacks
        .insert(stack.name.clone(), u64::from(stack.linked.0.get()));
    bound(
        measurements,
        image,
        &stack.name,
        &stack.linked.1,
        Offset::new(0),
    )
}

pub(crate) fn interrupts(
    measurements: &mut Measurements,
    image: &Image,
    stacks: &crate::interrupts::InterruptStacks,
) -> Result<()> {
    for hart in &stacks.harts {
        let name = format!("irq hart {}", hart.core);
        let storage = image
            .storage(&StackBounds::runtime(
                hart.core,
                oer_build_chip_facts::stacks::Stack::Isr,
            ))?
            .ok_or_else(|| format!("sizes: missing {name} storage"))?;
        measurements
            .allocated_stacks
            .insert(name.clone(), storage.capacity);
        let mut holes = BTreeSet::new();
        let mut maximum_frame = 0;
        for level in hart.levels.iter().chain([&hart.exception]) {
            let key = format!("{name} level {}", level.level);
            bound(measurements, image, &key, &level.bound, level.frame)?;
            let bound = &measurements.bounds[&key];
            holes.extend(bound.holes.iter().cloned());
            maximum_frame = maximum_frame.max(bound.maximum_frame);
        }
        insert_bound(
            measurements,
            name,
            StackBound {
                root: "nested IRQ levels + exception".into(),
                bytes: u64::from(hart.bytes.unwrap_or(hart.partial).get()),
                complete: hart.bytes.is_some(),
                holes,
                assumptions: hart.assumptions().iter().map(ToString::to_string).collect(),
                maximum_frame,
            },
        );
    }
    Ok(())
}

fn bound(
    measurements: &mut Measurements,
    image: &Image,
    name: &str,
    bound: &Bound,
    entry_frame: Offset,
) -> Result<()> {
    let mut holes = BTreeSet::new();
    // A reader of lines of its own, where a hole asks for one.
    let lines = if bound.unresolved.is_empty() {
        None
    } else {
        Some(oer_build_image_stack::Lines::of(&image.elf)?)
    };
    for &(place, reason) in &bound.unresolved {
        let Some(site) = place.address() else {
            holes.insert(Hole {
                function: "the image".to_owned(),
                offset: None,
                inline_chain: Vec::new(),
                reason: reason.to_string(),
            });
            continue;
        };
        let (function, offset) = match image.analysis.functions.range(..=site).next_back() {
            Some((&start, facts))
                if site
                    .checked_sub(start)
                    .is_some_and(|offset| offset < facts.function.size) =>
            {
                (
                    oer_analysis_elf::demangle(&facts.function.label()),
                    site.checked_sub(start).map_or(0, |offset| offset.get()),
                )
            }
            _ => (format!("unmapped:{site:#x}"), 0),
        };
        holes.insert(Hole {
            function,
            offset: Some(offset),
            inline_chain: match &lines {
                Some(lines) => lines.inline_chain(site)?,
                None => Vec::new(),
            },
            reason: reason.to_string(),
        });
    }
    let root = image
        .analysis
        .functions
        .get(&bound.root)
        .map(|f| oer_analysis_elf::demangle(&f.function.label()))
        .unwrap_or_else(|| format!("{:#x}", bound.root));
    insert_bound(
        measurements,
        name.into(),
        StackBound {
            root,
            bytes: u64::from(
                bound
                    .bytes
                    .unwrap_or(bound.partial)
                    .checked_add(entry_frame)
                    .ok_or_else(|| {
                        format!("sizes: {name}'s bound and its entry frame pass 32 bits")
                    })?
                    .get(),
            ),
            complete: bound.bytes.is_some(),
            holes,
            assumptions: bound.assumptions.iter().map(ToString::to_string).collect(),
            maximum_frame: u64::from(
                bound
                    .reached
                    .iter()
                    .filter_map(|address| image.analysis.functions.get(address)?.frame)
                    .max()
                    .unwrap_or(Offset::new(0))
                    .max(entry_frame)
                    .get(),
            ),
        },
    );
    Ok(())
}

fn insert_bound(measurements: &mut Measurements, name: String, bound: StackBound) {
    if !bound.complete {
        measurements.resources.partial_bounds += 1;
    }
    measurements.bounds.insert(name, bound);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack::tests::{Code, RET, SP_DOWN_16, SP_UP_16, image};

    #[test]
    fn a_level_s_bound_counts_its_trap_entry_s_frame() {
        let image = image(
            &[Code {
                name: "handler",
                words: vec![SP_DOWN_16, SP_UP_16, RET],
                frame: Some(16),
            }],
            &[],
        );
        let handler = image.symbol("handler").unwrap();
        let walked = image
            .analysis
            .bound_with(handler, &image.resolutions)
            .unwrap();
        let mut measurements = Measurements::default();
        bound(&mut measurements, &image, "level", &walked, Offset::new(96)).unwrap();
        let level = &measurements.bounds["level"];
        assert_eq!(level.bytes, 16 + 96);
        assert_eq!(level.maximum_frame, 96);
    }
}
