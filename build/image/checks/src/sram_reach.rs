//! The interrupt's code outside SRAM, and code in SRAM that nothing needs there.
//!
//! - The interrupt code outside SRAM and its data in cached memory, as the
//!   interrupt check found them: taken from it, not found again.
//! - Each function marked to run without the cache, and what it takes into the
//!   SRAM ([`crate::uncached`]).
//! - The strict code that lies in SRAM only because the image put its `.text` there, and
//!   that code's data in a section that the image moved.
//! - Each function in SRAM that no interrupt root (a level's handler, a
//!   declared trap, vector or handler entry), and no marked function reaches,
//!   `.isr.text` marked.
//!
//! Calls are the stack analysis' call graph; data are relocations: a read
//! through a pointer the code is passed is not seen, so each list is "at
//! least". A report: it decides nothing and fails no build.

use oer_portable_values_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet};

use oer_build_chip_facts::StandardSection;
use oer_build_image_report::sram_reach::{
    ByImage, CachedData, Held, Reached, SramReach, Unreached,
};

use crate::Result;
use crate::interrupts::code::Location;
use crate::interrupts::{InterruptPlacement, InterruptStacks};
use crate::sections::{isr_code, within};
use crate::stack::Image;

/// The functions of `functions` that lie in SRAM and `reached` does not
/// hold.
pub(crate) fn unreached_sram(
    functions: impl Iterator<Item = (Address<Space>, Location)>,
    reached: &BTreeSet<Address<Space>>,
) -> Vec<Address<Space>> {
    functions
        .filter(|&(function, location)| location == Location::Sram && !reached.contains(&function))
        .map(|(function, _)| function)
        .collect()
}

/// The record's part of `image`, its interrupt stacks and their placement.
///
/// # Errors
///
/// The image's ELF does not read, or a bound of an interrupt root cannot be made.
pub(crate) fn part(
    image: &Image,
    stacks: &InterruptStacks,
    placement: &InterruptPlacement,
    linked: &oer_build_image_report::interrupts::Linked,
) -> Result<SramReach> {
    let elf = oer_analysis_elf::Executable::read(&image.elf)?;
    let isr = isr_code(&elf);
    let memory = &stacks.contract.memory;
    let own: BTreeSet<Address<Space>> = image
        .functions
        .iter()
        .map(|function| function.address)
        .collect();
    let located = |function: Address<Space>| {
        let size = image
            .analysis
            .functions
            .get(&function)
            .map_or(Offset::new(0), |facts| facts.function.size);
        Location::of(memory, &own, function, size)
    };
    let interrupt_code = stacks
        .code_placement
        .cached_paths()
        .map(|(context, function, path)| {
            (
                context,
                Reached {
                    place: located(function).place(),
                    function: image.function_at(function),
                    chain: names(image, path),
                },
            )
        })
        .collect();
    let interrupt_data = data(image, placement.cached_references());
    let facts = oer_analysis_riscv_program::facts::ImageFacts::new(
        &image.elf,
        &[],
        &mut crate::stack::budget::of_image(),
    )?;
    // The interrupt roots: every level's and the exception's handler, and
    // the entries the image declares for traps and vectors, which call them.
    let mut interrupt_reached: BTreeSet<Address<Space>> = stacks
        .harts
        .iter()
        .flat_map(|hart| hart.levels.iter().chain([&hart.exception]))
        .flat_map(|level| level.bound.reached.iter().copied())
        .collect();
    for root in image.roots.roots.iter().filter(|root| {
        matches!(
            root.kind,
            oer_build_chip_facts::roots::RootKind::ExceptionEntry
                | oer_build_chip_facts::roots::RootKind::UnservedEntry
                | oer_build_chip_facts::roots::RootKind::VectorEntry { .. }
                | oer_build_chip_facts::roots::RootKind::Handler { .. }
        )
    }) {
        if image.analysis.functions.contains_key(&root.address) {
            let bound = image
                .analysis
                .bound_with(root.address, &image.resolutions)?;
            interrupt_reached.extend(bound.reached);
        }
    }
    let marked = crate::uncached::Uncached::of(image)?;
    let reached: BTreeSet<Address<Space>> = interrupt_reached
        .into_iter()
        .chain(
            marked
                .roots()
                .iter()
                .flat_map(|root| root.reached.iter().copied()),
        )
        .collect();
    let moved = by_the_image(&elf, memory)?;
    let own_word = |at: Address<Space>| moved.iter().any(|(_, section)| section.contains(&at));
    // Ordinary code that the image put into the SRAM whole says nothing of its functions.
    let unreached = unreached_sram(
        image
            .functions
            .iter()
            .filter(|function| !own_word(function.address))
            .map(|function| (function.address, located(function.address))),
        &reached,
    );
    let strict = &stacks.code_placement;
    let mut strict_code: BTreeMap<Address<Space>, u32> = strict
        .strict()
        .map(|(function, size)| (function, size.get()))
        .collect();
    strict_code.extend(
        marked
            .roots()
            .iter()
            .flat_map(|root| root.reached.iter())
            .filter_map(|function| {
                let facts = image.analysis.functions.get(function)?;
                Some((*function, facts.function.size.get()))
            }),
    );
    let mut cacheless = strict.terminal();
    cacheless.extend(
        marked
            .roots()
            .iter()
            .flat_map(|root| root.reached.iter().copied()),
    );
    let named = if moved.is_empty() {
        Vec::new()
    } else {
        crate::interrupts::references(
            &elf,
            &image.functions,
            &cacheless,
            &own_word,
            &mut |function| crate::interrupts::value_accesses(&facts, function),
        )?
    };
    let by_image = moved
        .iter()
        .map(|(section, range)| {
            let holds = if *section == StandardSection::Text {
                let mut code: Vec<_> = strict_code
                    .iter()
                    .filter(|(at, _)| range.contains(at))
                    .map(|(&at, &size)| (image.function_at(at), size))
                    .collect();
                code.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                Held::Code(code)
            } else {
                Held::Data(data(
                    image,
                    named
                        .iter()
                        .filter(|(_, _, target)| range.contains(target))
                        .map(|&(function, _, target)| (function, target)),
                ))
            };
            ByImage {
                section: section.name().to_owned(),
                holds,
            }
        })
        .collect();
    let unreached_sram = unreached
        .into_iter()
        .map(|function| Unreached {
            function: image.function_at(function),
            size: image
                .analysis
                .functions
                .get(&function)
                .map_or(0, |facts| facts.function.size.get()),
            isr: within(&isr, function),
        })
        .collect();
    Ok(SramReach {
        interrupt_code,
        interrupt_data,
        uncached: crate::uncached::part(image, linked)?,
        by_image,
        unreached_sram,
    })
}

/// The standard sections of `elf` that lie in no cached memory where the chip's own word has
/// them in one: the image put them there. An empty one says nothing.
pub(crate) fn by_the_image(
    elf: &oer_analysis_elf::Executable<'_>,
    memory: &oer_build_chip_facts::Memory,
) -> Result<Vec<(StandardSection, core::ops::Range<Address<Space>>)>> {
    let cached = |at: u64| {
        memory
            .cached()
            .iter()
            .any(|region| region.contains_range(at, at.saturating_add(1)))
    };
    let mut moved = Vec::new();
    for section in StandardSection::ALL {
        let chip = memory
            .region(memory.sections.of(section).region())
            .ok_or("a standard section's region is mapped")?;
        let Some(found) = elf
            .section_by_name(&format!(".{}", section.name()))
            .filter(|found| found.allocated && found.size != 0)
        else {
            continue;
        };
        if cached(u64::from(chip.origin())) && !cached(found.address) {
            let start = Address::of_field("section address", found.address)?;
            let end = Address::of_field(
                "section end",
                found
                    .address
                    .checked_add(found.size)
                    .ok_or("a section's end")?,
            )?;
            moved.push((section, start..end));
        }
    }
    Ok(moved)
}

fn names(image: &Image, chain: &[Address<Space>]) -> Vec<String> {
    chain
        .iter()
        .map(|&function| image.function_at(function))
        .collect()
}

/// The data in cached memory `references` read, counted by reading
/// function, the most first.
fn data(
    image: &Image,
    references: impl Iterator<Item = (Address<Space>, Address<Space>)>,
) -> CachedData {
    let mut by_function: BTreeMap<Address<Space>, BTreeSet<Address<Space>>> = BTreeMap::new();
    for (function, target) in references {
        by_function.entry(function).or_default().insert(target);
    }
    let mut rows: Vec<(Address<Space>, usize)> = by_function
        .iter()
        .map(|(&function, targets)| (function, targets.len()))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    CachedData {
        functions: rows
            .into_iter()
            .map(|(function, count)| (image.function_at(function), count))
            .collect(),
    }
}

#[cfg(test)]
mod tests;
