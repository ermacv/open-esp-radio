//! The longest stretches: for each interrupt handler and level task root,
//! the most instructions on a path from its entry to its return (where it
//! gives its level up); for each instruction that masks interrupts or
//! writes the threshold, the most to the next such instruction or to an
//! unmask in its function, or to its return. Each loop on a path is passed
//! once and named. A report: it decides nothing and fails no build.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use oer_tools_image_stack::stretch::{End, Open, Stretch};

use crate::interrupt_masks::{Found, Mask, Site};
use crate::stack::Image;

pub const REPORT: &str = "runtime-stretches.txt";

/// The functions of a path listed at most, the largest share first.
const FUNCTIONS: usize = 12;
/// The loops of a path listed at most, the most instructions a pass first.
const LOOPS: usize = 8;

/// The report over `roots` (each a label and its function) and the masking
/// `sites` of `image`.
pub(crate) fn render(image: &Image, roots: &[(String, u32)], sites: &[(Site, String)]) -> String {
    let mut out = String::from(
        "longest stretches, in instructions (not time: a read of a device's word, a wait of \
         the hardware and a memory's speed are not in them); each loop passed once; \
         decides nothing\n",
    );
    let _ = writeln!(out, "\nroots: from entry to return");
    for (label, root) in roots {
        let stretch = image.analysis.stretch(*root, &image.resolutions);
        let _ = writeln!(
            out,
            "{label} {}: {}",
            image.function_at(*root),
            count(&stretch)
        );
        details(&mut out, image, &stretch);
    }
    let _ = writeln!(
        out,
        "\nmasked: from a masking instruction to the next in its function, an unmask, or the \
         return; where a function the path calls may unmask, that is said instead of a length"
    );
    // The functions that set `mstatus` or write it or the threshold whole:
    // where an unmask may lie.
    let unmasking: BTreeSet<u32> = sites
        .iter()
        .filter(|(site, _)| {
            matches!(
                site.found,
                Found::Unmask
                    | Found::Mask {
                        mask: Mask::WritesMstatus | Mask::WritesThreshold,
                        ..
                    }
            )
        })
        .map(|(site, _)| site.function)
        .collect();
    for (site, function_name) in sites {
        let Found::Mask { instruction, .. } = &site.found else {
            continue;
        };
        let ends: BTreeSet<u32> = sites
            .iter()
            .filter(|(other, _)| other.function == site.function && other.address != site.address)
            .map(|(other, _)| other.address)
            .collect();
        let stretch = image.analysis.stretch_from(
            site.function,
            site.address,
            End::At(&ends),
            &image.resolutions,
        );
        let callees = unmasking_callees(&stretch, site.function, &unmasking);
        if !callees.is_empty() {
            let names: Vec<String> = callees
                .iter()
                .map(|&callee| image.function_at(callee))
                .collect();
            let _ = writeln!(
                out,
                "{:#010x} {instruction} in {function_name}: unmasked in a callee, not followed: {}",
                site.address,
                names.join(", ")
            );
            continue;
        }
        let _ = writeln!(
            out,
            "{:#010x} {instruction} in {function_name}: {}",
            site.address,
            count(&stretch)
        );
        details(&mut out, image, &stretch);
    }
    out
}

/// The functions `stretch`'s path calls, `start` aside, that are among
/// `unmasking`.
fn unmasking_callees(stretch: &Stretch, start: u32, unmasking: &BTreeSet<u32>) -> Vec<u32> {
    stretch
        .functions
        .keys()
        .copied()
        .filter(|&function| function != start && unmasking.contains(&function))
        .collect()
}

fn count(stretch: &Stretch) -> String {
    // A path counts its start: none counted means none ends.
    if stretch.instructions == 0 {
        "no path from here ends: it does not return".to_owned()
    } else if stretch.at_least() {
        format!("at least {} instructions", stretch.instructions)
    } else {
        format!("{} instructions", stretch.instructions)
    }
}

fn details(out: &mut String, image: &Image, stretch: &Stretch) {
    let mut functions: Vec<(&u32, &(u64, u64))> = stretch.functions.iter().collect();
    functions.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    for (function, (own, entered)) in functions.iter().take(FUNCTIONS) {
        let _ = writeln!(
            out,
            "    {own:>6} own, entered {entered}: {}",
            image.function_at(**function)
        );
    }
    if functions.len() > FUNCTIONS {
        let _ = writeln!(
            out,
            "    and {} functions more",
            functions.len() - FUNCTIONS
        );
    }
    let mut loops: Vec<_> = stretch.loops.iter().collect();
    loops.sort_by(|a, b| {
        b.instructions
            .cmp(&a.instructions)
            .then(a.head.cmp(&b.head))
    });
    if loops.len() > LOOPS {
        let _ = writeln!(
            out,
            "    loops: {}, the {LOOPS} with the most instructions a pass:",
            loops.len()
        );
    }
    for found in loops.into_iter().take(LOOPS) {
        let calls = if found.calls { ", calls" } else { "" };
        let _ = writeln!(
            out,
            "    loop at {}: {} instructions a pass{calls}; bound unknown",
            image.function_at(found.head),
            found.instructions
        );
    }
    for open in &stretch.open {
        let _ = match open {
            Open::Call(site) => {
                writeln!(out, "    call not resolved at {}", image.function_at(*site))
            }
            Open::Recursion(function) => {
                writeln!(out, "    recursion into {}", image.function_at(*function))
            }
        };
    }
}

#[cfg(test)]
mod tests;
