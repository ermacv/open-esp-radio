//! The longest stretches: for each interrupt handler and level task root,
//! the most instructions on a path from its entry to its return (where it
//! gives its level up); for each instruction that masks interrupts or
//! writes the threshold, the most to the next such instruction or to an
//! unmask in its function, or to its return. Each loop on a path is passed
//! once and named. A report: it decides nothing and fails no build.

use oer_portable_values_address_space::{Address, Image as Space};
use std::collections::BTreeSet;

use oer_build_image_report::masks::{
    MaskedPath, MaskedStretch, Opening, RootStretch, Stretch as Recorded, StretchFunction,
    StretchLoop, Stretches,
};
use oer_build_image_stack::stretch::{End, Open, Stretch};

use crate::interrupt_masks::{Found, Mask, Site};
use crate::stack::Image;

/// The record's part over `roots` (each a label and its function) and the
/// masking `sites` of `image`.
pub(crate) fn part(
    image: &Image,
    roots: &[(String, Address<Space>)],
    sites: &[(Site, String)],
) -> Stretches {
    let roots = roots
        .iter()
        .map(|(label, root)| RootStretch {
            label: label.clone(),
            function: image.function_at(*root),
            stretch: recorded(image, &image.analysis.stretch(*root, &image.resolutions)),
        })
        .collect();
    // The functions that set `mstatus` or write it or the threshold whole:
    // where an unmask may lie.
    let unmasking: BTreeSet<Address<Space>> = sites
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
    let mut masked = Vec::new();
    for (site, function_name) in sites {
        let Found::Mask { instruction, .. } = &site.found else {
            continue;
        };
        let ends: BTreeSet<Address<Space>> = sites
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
        let path = if callees.is_empty() {
            MaskedPath::Stretch {
                stretch: recorded(image, &stretch),
            }
        } else {
            MaskedPath::UnmaskedInCallee {
                callees: callees
                    .iter()
                    .map(|&callee| image.function_at(callee))
                    .collect(),
            }
        };
        masked.push(MaskedStretch {
            address: site.address.get(),
            instruction: instruction.clone(),
            function: function_name.clone(),
            path,
        });
    }
    Stretches { roots, masked }
}

/// The functions `stretch`'s path calls, `start` aside, that are among
/// `unmasking`.
fn unmasking_callees(
    stretch: &Stretch,
    start: Address<Space>,
    unmasking: &BTreeSet<Address<Space>>,
) -> Vec<Address<Space>> {
    stretch
        .functions
        .keys()
        .copied()
        .filter(|&function| function != start && unmasking.contains(&function))
        .collect()
}

/// `stretch` as the record holds it: its functions the largest share first,
/// its loops the most instructions a pass first, each by its name.
fn recorded(image: &Image, stretch: &Stretch) -> Recorded {
    let mut functions: Vec<(&Address<Space>, &(u64, u64))> = stretch.functions.iter().collect();
    functions.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    let mut loops: Vec<_> = stretch.loops.iter().collect();
    loops.sort_by(|a, b| {
        b.instructions
            .cmp(&a.instructions)
            .then(a.head.cmp(&b.head))
    });
    Recorded {
        instructions: stretch.instructions,
        at_least: stretch.at_least(),
        functions: functions
            .into_iter()
            .map(|(function, &(own, entered))| StretchFunction {
                function: image.function_at(*function),
                own,
                entered,
            })
            .collect(),
        loops: loops
            .into_iter()
            .map(|found| StretchLoop {
                head: image.function_at(found.head),
                instructions: found.instructions,
                calls: found.calls,
            })
            .collect(),
        open: stretch
            .open
            .iter()
            .map(|open| match open {
                Open::Call(site) => Opening::Call {
                    at: image.function_at(*site),
                },
                Open::Recursion(function) => Opening::Recursion {
                    into: image.function_at(*function),
                },
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests;
