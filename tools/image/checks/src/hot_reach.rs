//! Hot code calling cold, and code in SRAM that nothing hot reaches.
//!
//! - The interrupt code outside SRAM and its data in cached memory, as the
//!   interrupt check found them: taken from it, not found again.
//! - Each function outside SRAM that the hot code (`.hot.text`,
//!   `.hot.<N>.text`) reaches, with its chain from a hot root, and the hot
//!   code's data in cached memory.
//! - Each function in SRAM that no interrupt root (a level's handler, a
//!   declared trap, vector or handler entry) and no hot function reaches,
//!   `.isr.text` marked.
//!
//! Calls are the stack analysis' call graph; data are relocations: a read
//! through a pointer the code is passed is not seen, so each list is "at
//! least". A report: it decides nothing and fails no build.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::Result;
use crate::interrupts::code::Location;
use crate::interrupts::{InterruptPlacement, InterruptStacks, cached_hook_references};
use crate::sections::{hot_code, isr_code, within};
use crate::stack::Image;

pub const REPORT: &str = "runtime-hot-reach.txt";

/// A function outside SRAM reached from a root: where it lies, the root and
/// the chain between them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Cold {
    pub(crate) function: u32,
    pub(crate) location: Location,
    pub(crate) root: u32,
    pub(crate) chain: Vec<u32>,
}

/// The functions `reached` holds that lie outside SRAM, by where `located`
/// says they lie; each with the first root (of `roots`, in order) whose
/// `chains` reach it.
pub(crate) fn outside_sram(
    roots: &[(u32, BTreeSet<u32>)],
    located: impl Fn(u32) -> Location,
    chain: impl Fn(u32, u32) -> Vec<u32>,
) -> Vec<Cold> {
    let mut found: BTreeMap<u32, Cold> = BTreeMap::new();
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
    functions: impl Iterator<Item = (u32, Location)>,
    reached: &BTreeSet<u32>,
) -> Vec<u32> {
    functions
        .filter(|&(function, location)| location == Location::Sram && !reached.contains(&function))
        .map(|(function, _)| function)
        .collect()
}

/// The report of `image`, its interrupt stacks and their placement.
///
/// # Errors
///
/// The image's ELF does not read, or a bound of a hot root cannot be made.
pub(crate) fn render(
    image: &Image,
    stacks: &InterruptStacks,
    placement: &InterruptPlacement,
) -> Result<String> {
    let elf = oer_tools_analysis_elf::Executable::read(&image.elf)?;
    let hot = hot_code(&elf);
    let isr = isr_code(&elf);
    let memory = &stacks.contract.memory;
    let own: BTreeSet<u32> = image
        .functions
        .iter()
        .map(|function| function.address)
        .collect();
    let located = |function: u32| {
        let size = image
            .analysis
            .functions
            .get(&function)
            .map_or(0, |facts| facts.function.size);
        Location::of(memory, &own, function, size)
    };
    let mut out = String::from(
        "hot code calling cold, and SRAM code nothing hot reaches: calls by the stack \
         analysis' call graph, data by relocations (a read through a pointer the code is \
         passed is not seen, so each list is at least what it shows); decides nothing\n",
    );
    let _ = writeln!(
        out,
        "\ninterrupt code outside SRAM, as the interrupt check found it:"
    );
    let mut any = false;
    for (context, function, path) in stacks.code_placement.cached_paths() {
        any = true;
        let _ = writeln!(
            out,
            "  {context}: {} {}: {}",
            located(function),
            image.function_at(function),
            names(image, path)
        );
    }
    if !any {
        let _ = writeln!(out, "  none");
    }
    data(&mut out, image, placement.cached_references(), "interrupt");
    let mut hot_roots: Vec<(u32, BTreeSet<u32>)> = Vec::new();
    let mut bounds = BTreeMap::new();
    for function in image.functions.iter().filter(|f| within(&hot, f.address)) {
        let bound = image
            .analysis
            .bound_with(function.address, &image.resolutions)?;
        hot_roots.push((function.address, bound.reached.clone()));
        bounds.insert(function.address, bound);
    }
    let _ = writeln!(
        out,
        "\nhot code: {} functions in the hot sections; functions they reach outside SRAM \
         (where it lies, function: chain from a hot root):",
        hot_roots.len()
    );
    let cold = outside_sram(&hot_roots, located, |root, function| {
        let mut chain = vec![root];
        if let Some(witness) = bounds.get(&root).and_then(|bound| bound.witness(function)) {
            chain.extend(witness.into_iter().map(|(at, _)| at));
        }
        chain
    });
    for found in &cold {
        let _ = writeln!(
            out,
            "  {} {}: {}",
            found.location,
            image.function_at(found.function),
            names(image, &found.chain)
        );
    }
    if cold.is_empty() {
        let _ = writeln!(out, "  none");
    }
    let hot_reached: BTreeSet<u32> = hot_roots
        .iter()
        .flat_map(|(_, reached)| reached.iter().copied())
        .collect();
    let facts = oer_tools_analysis_riscv_program::facts::ImageFacts::new(
        &image.elf,
        &[],
        &mut crate::stack::budget::of_image(),
    )?;
    let references = cached_hook_references(
        &elf,
        &image.functions,
        &hot_reached,
        memory,
        &mut |function| crate::interrupts::value_accesses(&facts, function),
    )?;
    data(
        &mut out,
        image,
        references
            .iter()
            .map(|&(function, _, target)| (function, target)),
        "hot",
    );
    // The interrupt roots: every level's and the exception's handler, and
    // the entries the image declares for traps and vectors, which call them.
    let mut interrupt_reached: BTreeSet<u32> = stacks
        .harts
        .iter()
        .flat_map(|hart| hart.levels.iter().chain([&hart.exception]))
        .flat_map(|level| level.bound.reached.iter().copied())
        .collect();
    for root in image.roots.roots.iter().filter(|root| {
        matches!(
            root.kind,
            oer_chips_family_facts::generate::RootKind::ExceptionEntry
                | oer_chips_family_facts::generate::RootKind::VectorEntry { .. }
                | oer_chips_family_facts::generate::RootKind::Handler { .. }
        )
    }) {
        if image.analysis.functions.contains_key(&root.address) {
            let bound = image
                .analysis
                .bound_with(root.address, &image.resolutions)?;
            interrupt_reached.extend(bound.reached);
        }
    }
    let reached: BTreeSet<u32> = interrupt_reached.union(&hot_reached).copied().collect();
    let unreached = unreached_sram(
        image
            .functions
            .iter()
            .map(|function| (function.address, located(function.address))),
        &reached,
    );
    let _ = writeln!(
        out,
        "\nfunctions in SRAM that no interrupt root and no hot function reaches: {}",
        unreached.len()
    );
    for function in unreached {
        let size = image
            .analysis
            .functions
            .get(&function)
            .map_or(0, |facts| facts.function.size);
        let isr_mark = if within(&isr, function) {
            " (.isr.text)"
        } else {
            ""
        };
        let _ = writeln!(out, "  {size:>6} {}{isr_mark}", image.function_at(function));
    }
    Ok(out)
}

fn names(image: &Image, chain: &[u32]) -> String {
    chain
        .iter()
        .map(|&function| image.function_at(function))
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// The data in cached memory `references` read, counted by reading
/// function.
fn data(
    out: &mut String,
    image: &Image,
    references: impl Iterator<Item = (u32, u64)>,
    whose: &str,
) {
    let mut by_function: BTreeMap<u32, BTreeSet<u64>> = BTreeMap::new();
    for (function, target) in references {
        by_function.entry(function).or_default().insert(target);
    }
    let total: usize = by_function.values().map(BTreeSet::len).sum();
    let _ = writeln!(
        out,
        "{whose} code's data in cached memory, by relocation: {total} addresses from {} \
         functions",
        by_function.len()
    );
    let mut rows: Vec<(u32, usize)> = by_function
        .iter()
        .map(|(&function, targets)| (function, targets.len()))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (function, count) in rows {
        let _ = writeln!(out, "  {count:>5} {}", image.function_at(function));
    }
}

#[cfg(test)]
mod tests;
