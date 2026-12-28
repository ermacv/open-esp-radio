//! Hot code calling cold, and code in SRAM that nothing hot reaches.
//!
//! - The interrupt code outside SRAM and its data in cached memory, as the
//!   interrupt check found them: taken from it, not found again.
//! - Each function outside SRAM that the hot code (`.hot.text`,
//!   `.hot.<N>.text`) reaches, with its chain from a hot root, and the hot
//!   code's data in cached memory.
//! - Each function marked to run without the cache, and what it takes into the
//!   SRAM ([`crate::uncached`]).
//! - Each function in SRAM that no interrupt root (a level's handler, a
//!   declared trap, vector or handler entry), no marked and no hot function reaches,
//!   `.isr.text` marked.
//!
//! Calls are the stack analysis' call graph; data are relocations: a read
//! through a pointer the code is passed is not seen, so each list is "at
//! least". A report: it decides nothing and fails no build.

use oer_portable_values_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet};

use oer_build_image_report::hot::{CachedData, HotReach, Reached, Unreached};

use crate::Result;
use crate::interrupts::code::Location;
use crate::interrupts::{InterruptPlacement, InterruptStacks, cached_references};
use crate::sections::{hot_code, isr_code, within};
use crate::stack::Image;

/// A function outside SRAM reached from a root: where it lies, the root and
/// the chain between them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Cold {
    pub(crate) function: Address<Space>,
    pub(crate) location: Location,
    pub(crate) root: Address<Space>,
    pub(crate) chain: Vec<Address<Space>>,
}

/// The functions `reached` holds that lie outside SRAM, by where `located`
/// says they lie; each with the first root (of `roots`, in order) whose
/// `chains` reach it.
pub(crate) fn outside_sram(
    roots: &[(Address<Space>, BTreeSet<Address<Space>>)],
    located: impl Fn(Address<Space>) -> Location,
    chain: impl Fn(Address<Space>, Address<Space>) -> Vec<Address<Space>>,
) -> Vec<Cold> {
    let mut found: BTreeMap<Address<Space>, Cold> = BTreeMap::new();
    for (root, reached) in roots {
        for &function in reached {
            let location = located(function);
            if location == Location::Sram || found.contains_key(&function) {
                continue;
            }
            found.insert(
                function,
                Cold {
                    function,
                    location,
                    root: *root,
                    chain: chain(*root, function),
                },
            );
        }
    }
    found.into_values().collect()
}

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
/// The image's ELF does not read, or a bound of a hot root cannot be made.
pub(crate) fn part(
    image: &Image,
    stacks: &InterruptStacks,
    placement: &InterruptPlacement,
    linked: &oer_build_image_report::interrupts::Linked,
) -> Result<HotReach> {
    let elf = oer_analysis_elf::Executable::read(&image.elf)?;
    let hot = hot_code(&elf);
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
    let mut hot_roots: Vec<(Address<Space>, BTreeSet<Address<Space>>)> = Vec::new();
    let mut bounds = BTreeMap::new();
    for function in image.functions.iter().filter(|f| within(&hot, f.address)) {
        let bound = image
            .analysis
            .bound_with(function.address, &image.resolutions)?;
        hot_roots.push((function.address, bound.reached.clone()));
        bounds.insert(function.address, bound);
    }
    let cold = outside_sram(&hot_roots, located, |root, function| {
        let mut chain = vec![root];
        if let Some(witness) = bounds.get(&root).and_then(|bound| bound.witness(function)) {
            chain.extend(witness.into_iter().map(|(at, _)| at));
        }
        chain
    });
    let hot_code = cold
        .iter()
        .map(|found| Reached {
            place: found.location.place(),
            function: image.function_at(found.function),
            chain: names(image, &found.chain),
        })
        .collect();
    let hot_reached: BTreeSet<Address<Space>> = hot_roots
        .iter()
        .flat_map(|(_, reached)| reached.iter().copied())
        .collect();
    let facts = oer_analysis_riscv_program::facts::ImageFacts::new(
        &image.elf,
        &[],
        &mut crate::stack::budget::of_image(),
    )?;
    let references = cached_references(
        &elf,
        &image.functions,
        &hot_reached,
        memory,
        &mut |function| crate::interrupts::value_accesses(&facts, function),
    )?;
    let hot_data = data(
        image,
        references
            .iter()
            .map(|&(function, _, target)| (function, target)),
    );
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
        .union(&hot_reached)
        .copied()
        .chain(
            marked
                .roots()
                .iter()
                .flat_map(|root| root.reached.iter().copied()),
        )
        .collect();
    let unreached = unreached_sram(
        image
            .functions
            .iter()
            .map(|function| (function.address, located(function.address))),
        &reached,
    );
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
    Ok(HotReach {
        interrupt_code,
        interrupt_data,
        hot_functions: hot_roots.len(),
        hot_code,
        hot_data,
        uncached: crate::uncached::part(image, linked)?,
        unreached_sram,
    })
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
