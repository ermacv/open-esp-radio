//! The code that must run without the cache though no handler reaches it, and
//! what it reaches.
//!
//! A root is a function whose input section is `.uncached.text.*`; the
//! runtime's link gathers them in the output section `.uncached.text`, by which
//! they are found in an ELF. Its reach is every function it comes to by direct
//! calls. An indirect call, the executor's waker among them, is not followed: what
//! it enters is another's, and the report names who makes one.
//!
//! The image linker moves the reached code and the read-only data that this code
//! names into the SRAM with the handlers' strict code
//! ([`crate::linker::strict`]). What it cannot move, it refuses with the path from
//! the root: code or data that no input section holds, and data that the program
//! writes, whose place is its owner's to say.
//!
//! Data are found by relocations: a read through a pointer that the code is passed
//! is not seen.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_chip_facts::Memory;
use oer_build_image_stack::{Bound, Resolutions};
use oer_portable_values_address_space::{Address, Image as Space, Offset};

use crate::Result;
use crate::interrupts::cached_references;
use crate::interrupts::code::Location;
use crate::sections::{uncached_code, within};
use crate::stack::Image;

/// What the marked functions of an image reach.
#[derive(Debug, Default)]
pub(crate) struct Uncached {
    /// Each root's walk over its direct calls, by the root's address.
    roots: Vec<Bound>,
}

impl Uncached {
    /// The roots of `image`, by their section, and what each reaches.
    pub(crate) fn of(image: &Image) -> Result<Self> {
        let elf = oer_analysis_elf::Executable::read(&image.elf)?;
        let marked = uncached_code(&elf);
        let roots = image
            .functions
            .iter()
            .filter(|function| within(&marked, function.address))
            .map(|function| {
                Ok(image
                    .analysis
                    .bound_with(function.address, &Resolutions::new())?)
            })
            .collect::<Result<_>>()?;
        Ok(Self { roots })
    }

    pub(crate) const fn roots(&self) -> &[Bound] {
        self.roots.as_slice()
    }

    /// Every function that a root reaches, the roots included.
    fn reached(&self) -> BTreeSet<Address<Space>> {
        self.roots
            .iter()
            .flat_map(|root| root.reached.iter().copied())
            .collect()
    }

    /// The path to `function` from the first root that reaches it, that root first.
    pub(crate) fn path(&self, function: Address<Space>) -> Vec<Address<Space>> {
        self.roots
            .iter()
            .find_map(|root| {
                let steps = root.witness(function)?;
                Some(
                    core::iter::once(root.root)
                        .chain(steps.into_iter().map(|(at, _)| at))
                        .collect(),
                )
            })
            .unwrap_or_default()
    }

    /// The reached functions of `image` that lie in cached memory, with their size.
    pub(crate) fn cached_code(
        &self,
        image: &Image,
        memory: &Memory,
    ) -> Vec<(Address<Space>, Offset)> {
        let own: BTreeSet<_> = image
            .functions
            .iter()
            .map(|function| function.address)
            .collect();
        self.reached()
            .into_iter()
            .filter_map(|function| {
                let size = image.analysis.functions.get(&function)?.function.size;
                Location::of(memory, &own, function, size)
                    .cached()
                    .then_some((function, size))
            })
            .collect()
    }

    /// The addresses in cached memory that the reached code names, each with the
    /// functions that name it.
    pub(crate) fn cached_data(
        &self,
        image: &Image,
        memory: &Memory,
    ) -> Result<BTreeMap<Address<Space>, BTreeSet<Address<Space>>>> {
        let mut named: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        if self.roots.is_empty() {
            return Ok(named);
        }
        let elf = oer_analysis_elf::Executable::read(&image.elf)?;
        let facts = oer_analysis_riscv_program::facts::ImageFacts::new(
            &image.elf,
            &[],
            &mut crate::stack::budget::of_image(),
        )?;
        let code: Vec<_> = elf
            .sections()
            .filter(|section| section.executable)
            .collect();
        for (function, _, address) in cached_references(
            &elf,
            &image.functions,
            &self.reached(),
            memory,
            &mut |function| crate::interrupts::value_accesses(&facts, function),
        )? {
            // The address of code is a call's or a pointer's, and the call graph's to follow.
            if !code
                .iter()
                .any(|section| section.contains(u64::from(address.get())))
            {
                named.entry(address).or_default().insert(function);
            }
        }
        Ok(named)
    }

    /// The path to `function` by names, as a refusal says it.
    pub(crate) fn named_path(&self, image: &Image, function: Address<Space>) -> String {
        named(&self.path(function), |step| image.function_at(step))
    }
}

/// `path` by names.
fn named(path: &[Address<Space>], name: impl Fn(Address<Space>) -> String) -> String {
    path.iter()
        .map(|&step| name(step))
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// The record's part: each root with the octets of its reach apart, the tables that the image
/// linker moved for it by `linked`, and the functions of the reach that make an indirect call.
pub(crate) fn part(
    image: &Image,
    linked: &oer_build_image_report::interrupts::Linked,
) -> Result<Vec<oer_build_image_report::sram_reach::UncachedRoot>> {
    use oer_build_image_report::sram_reach::{UncachedRoot, UncachedTable};
    let uncached = Uncached::of(image)?;
    Ok(uncached
        .roots()
        .iter()
        .map(|root| {
            let names: BTreeSet<_> = root
                .reached
                .iter()
                .map(|&function| image.function_at(function))
                .collect();
            let mut code: Vec<_> = root
                .reached
                .iter()
                .filter_map(|&function| {
                    let size = image.analysis.functions.get(&function)?.function.size.get();
                    Some((image.function_at(function), size))
                })
                .collect();
            code.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let indirect: BTreeSet<_> = root
                .reached
                .iter()
                .filter(|function| {
                    image.analysis.functions.get(function).is_some_and(|facts| {
                        facts
                            .transfers
                            .iter()
                            .any(|transfer| transfer.target.is_none())
                    })
                })
                .map(|&function| image.function_at(function))
                .collect();
            UncachedRoot {
                function: image.function_at(root.root),
                code,
                tables: linked
                    .objects
                    .iter()
                    .filter(|object| {
                        object
                            .reached_by
                            .iter()
                            .any(|function| names.contains(function))
                    })
                    .map(|object| UncachedTable {
                        section: object.section.clone(),
                        bytes: object.section_bytes,
                    })
                    .collect(),
                indirect: indirect.into_iter().collect(),
            }
        })
        .collect())
}
