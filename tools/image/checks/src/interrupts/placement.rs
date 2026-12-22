//! Measurements only: the existing handler inventory and bounds keep their
//! meaning, and none of these totals participates in a gate's verdict.

use super::{InterruptStacks, Result, cached_hook_references, code::Role};
use crate::stack::Image;
use oer_portable_address_space::{Address, Image as Space, Offset};
use oer_tools_analysis_elf::{Executable, SymbolKind};
use oer_tools_chip_facts::Region;
use oer_tools_chip_profile::Profile;
use oer_tools_image_stack::{Analysis, HartStack};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use oer_tools_image_report::interrupts as recorded;

/// One hart and priority; zero denotes its exception path.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Level {
    hart: u32,
    priority: u32,
}

impl fmt::Display for Level {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "hart {} ", self.hart)?;
        match self.priority {
            0 => out.write_str("exception"),
            priority => write!(out, "P{priority}"),
        }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct Total {
    functions: usize,
    bytes: u64,
}

#[derive(Debug)]
struct CachedFunction {
    address: Address<Space>,
    size: Offset,
    name: String,
    krate: String,
    levels: Vec<Level>,
    role: Role,
}

#[derive(Clone, Debug)]
struct DataObject {
    address: Address<Space>,
    size: u64,
    names: BTreeSet<String>,
}

/// The data objects references reach, by their address and size.
type Objects = BTreeMap<(Address<Space>, u64), DataObject>;

#[derive(Debug)]
struct DataReference {
    function: Address<Space>,
    name: String,
    site: Address<Space>,
    target: Address<Space>,
    object: Option<(Address<Space>, u64)>,
}

#[derive(Debug)]
struct SramRange {
    name: String,
    start: Address<Space>,
    /// The address past its last byte.
    end: Address<Space>,
}

#[derive(Debug)]
struct Sram {
    region: Region,
    source: String,
    ranges: Vec<SramRange>,
    placed: u64,
}

impl Sram {
    /// The SRAM `region` of `elf` under `profile`'s placement ranges and
    /// its allocated sections.
    ///
    /// # Errors
    ///
    /// A range's symbol, or an SRAM section's start or end, lies past
    /// 32 bits.
    fn of(elf: &Executable<'_>, profile: &Profile, region: Region) -> Result<Self> {
        let symbols = elf.addresses();
        let mut ranges = Vec::new();
        if let Some(placement) = &profile.facts.placement {
            for rule in &placement.range {
                if rule.region != oer_tools_chip_facts::RegionName::Sram {
                    continue;
                }
                let [start, end] = &rule.range;
                if let (Some(&start_at), Some(&end_at)) =
                    (symbols.get(start.as_str()), symbols.get(end.as_str()))
                {
                    // The linked file's numbers, one step inside.
                    ranges.push(SramRange {
                        name: format!("{start}..{end}"),
                        start: Address::of_field("placement range start", start_at)?,
                        end: Address::of_field("placement range end", end_at)?,
                    });
                }
            }
        }
        // Include allocated SRAM sections too: a section such as .hot.text
        // need not have its own placement range. NOLOAD stacks and DMA count.
        for section in elf
            .sections()
            .filter(|section| section.allocated && section.size > 0)
        {
            let Some(end) = section.address.checked_add(section.size) else {
                continue;
            };
            if section.address < u64::from(region.end()) && end > u64::from(region.origin()) {
                // The linked file's numbers, one step inside: a section of
                // the SRAM ends below 2^32.
                ranges.push(SramRange {
                    name: section.name.to_owned(),
                    start: Address::of_field("SRAM section start", section.address)?,
                    end: Address::of_field("SRAM section end", end)?,
                });
            }
        }
        let placed = union_bytes(region, &ranges);
        Ok(Self {
            region,
            source: format!(
                "soc/espressif/{}/facts/chip.toml [memory] internal-sram, the ROM's reserves of [rom] sram included: stage two calls no ROM function",
                profile.facts.id
            ),
            ranges,
            placed,
        })
    }

    fn free(&self) -> u64 {
        u64::from(self.region.length()).saturating_sub(self.placed)
    }
}

/// Count the union, clipped to the usable contract region. In particular,
/// IRQ stacks nested inside critical BSS must not be subtracted twice.
fn union_bytes(region: Region, ranges: &[SramRange]) -> u64 {
    let (origin, limit) = (Address::new(region.origin()), Address::new(region.end()));
    let mut ranges: Vec<_> = ranges
        .iter()
        .filter_map(|range| {
            let start = range.start.max(origin);
            let end = range.end.min(limit);
            (start < end).then_some((start, end))
        })
        .collect();
    ranges.sort_unstable();
    let mut end = origin;
    let mut total = 0_u64;
    for (start, next_end) in ranges {
        // What the range adds past the union so far: none where the union
        // already covers it.
        if let Some(added) = next_end.checked_sub(start.max(end)) {
            total = total.saturating_add(u64::from(added.get()));
        }
        end = end.max(next_end);
    }
    total
}

/// The placement measurements, kept separate from [`super::HandlerCode`]
/// and [`InterruptStacks::check`]. Counts use the resolved strict/task
/// partition, including exceptions and the independent panic path.
#[derive(Debug)]
pub struct InterruptPlacement {
    functions: Vec<CachedFunction>,
    references: Vec<DataReference>,
    objects: Objects,
    sram: Sram,
    code: recorded::CodeSummary,
    by_region: Vec<(oer_tools_image_report::hot::Place, usize, u64)>,
    paths: Vec<recorded::CachedPath>,
}

impl InterruptPlacement {
    /// The handler code's references into cached memory, by relocation:
    /// the reading function and the address it names.
    pub(crate) fn cached_references(
        &self,
    ) -> impl Iterator<Item = (Address<Space>, Address<Space>)> + '_ {
        self.references
            .iter()
            .map(|reference| (reference.function, reference.target))
    }

    /// Unoccupied bytes in the SRAM contract, counting the union of placed ranges.
    pub fn free_sram(&self) -> u64 {
        self.sram.free()
    }

    /// Reuse the analysis's function sizes and the loaded ELF's relocations,
    /// symbols and section/range addresses; do not read an ELF from disk.
    pub fn of(image: &Image, stacks: &InterruptStacks, profile: &Profile) -> Result<Self> {
        let elf = Executable::read(&image.elf)?;
        let (functions, _) = cached_functions(&image.analysis, stacks);
        let reached = stacks
            .harts
            .iter()
            .flat_map(|hart| &hart.levels)
            .flat_map(|level| level.bound.reached.iter().copied())
            .collect();
        let facts = oer_tools_analysis_riscv_program::facts::ImageFacts::new(
            &image.elf,
            &[],
            &mut crate::stack::budget::of_image(),
        )?;
        let references = cached_hook_references(
            &elf,
            &image.functions,
            &reached,
            &stacks.contract.memory,
            &mut |function| super::value_accesses(&facts, function),
        )?;
        let (references, objects) = cached_data(&elf, &references, stacks);
        Ok(Self {
            functions,
            references,
            objects,
            sram: Sram::of(&elf, profile, stacks.contract.memory.sram)?,
            code: stacks
                .code_placement
                .summary(|address| stacks.name(address)),
            by_region: stacks.code_placement.totals(),
            paths: stacks.code_placement.paths(|address| stacks.name(address)),
        })
    }

    /// The cached handler data and the SRAM, as the interrupt stack's report
    /// sums them up.
    pub fn data(&self) -> recorded::DataSummary {
        recorded::DataSummary {
            references: self.references.len(),
            objects: self.objects.len(),
            object_bytes: self
                .objects
                .values()
                .fold(0_u64, |sum, object| sum.saturating_add(object.size)),
            sram_usable: u64::from(self.sram.region.length()),
            sram_placed: self.sram.placed,
        }
    }

    /// The strict code of the contexts, as the interrupt stack's report
    /// sums it up.
    pub fn code(&self) -> recorded::CodeSummary {
        self.code.clone()
    }

    /// The record's part, with what the image linker placed (`linked`).
    pub fn part(&self, linked: recorded::Linked) -> recorded::InterruptPlacement {
        recorded::InterruptPlacement {
            code: self.code.clone(),
            functions: self
                .functions
                .iter()
                .map(|function| recorded::CachedFunction {
                    name: function.name.clone(),
                    address: function.address.get(),
                    size: function.size.get(),
                    levels: function.levels.iter().map(ToString::to_string).collect(),
                    krate: function.krate.clone(),
                    role: match function.role {
                        Role::Strict => recorded::Role::Strict,
                        Role::Task => recorded::Role::Task,
                    },
                })
                .collect(),
            by_region: self.by_region.clone(),
            cached_paths: self.paths.clone(),
            references: self
                .references
                .iter()
                .map(|reference| recorded::DataReference {
                    name: reference.name.clone(),
                    function: reference.function.get(),
                    site: reference.site.get(),
                    target: u64::from(reference.target.get()),
                    object: reference
                        .object
                        .map(|(address, size)| (u64::from(address.get()), size)),
                })
                .collect(),
            objects: self
                .objects
                .values()
                .map(|object| recorded::DataObject {
                    address: u64::from(object.address.get()),
                    size: object.size,
                    names: object.names.iter().cloned().collect(),
                })
                .collect(),
            sram: recorded::Sram {
                origin: self.sram.region.origin(),
                end: self.sram.region.end(),
                usable: u64::from(self.sram.region.length()),
                source: self.sram.source.clone(),
                ranges: self
                    .sram
                    .ranges
                    .iter()
                    .map(|range| recorded::SramRange {
                        name: range.name.clone(),
                        start: u64::from(range.start.get()),
                        end: u64::from(range.end.get()),
                    })
                    .collect(),
                placed: self.sram.placed,
            },
            linked,
        }
    }
}

fn level_reachability(harts: &[HartStack]) -> BTreeMap<Level, &BTreeSet<Address<Space>>> {
    harts
        .iter()
        .flat_map(|hart| {
            hart.levels.iter().chain([&hart.exception]).map(|level| {
                (
                    Level {
                        hart: hart.core,
                        priority: level.level,
                    },
                    &level.bound.reached,
                )
            })
        })
        .collect()
}

fn cached_functions(
    analysis: &Analysis,
    stacks: &InterruptStacks,
) -> (Vec<CachedFunction>, BTreeMap<Level, Total>) {
    let reached = level_reachability(&stacks.harts);
    let mut levels: BTreeMap<_, _> = reached
        .keys()
        .map(|&level| (level, Total::default()))
        .collect();
    let mut functions = Vec::new();
    let cached: BTreeSet<_> = stacks
        .handler_code
        .cached
        .iter()
        .copied()
        .chain(
            stacks
                .code_placement
                .functions
                .iter()
                .filter(|(_, function)| function.location.cached())
                .map(|(&address, _)| address),
        )
        .collect();
    // Both inventories obtained these addresses from this same analysis.
    for facts in cached
        .iter()
        .filter_map(|address| analysis.functions.get(&Address::new((*address).get())))
    {
        let (address, size) = (facts.function.address, facts.function.size);
        let name = stacks.name(address);
        let krate = name
            .split("::")
            .next()
            .unwrap_or(&name)
            .trim_start_matches('<')
            .to_owned();
        let membership: Vec<_> = reached
            .iter()
            .filter_map(|(&level, functions)| functions.contains(&address).then_some(level))
            .collect();
        for level in &membership {
            let total = levels.entry(*level).or_default();
            total.functions += 1;
            total.bytes += u64::from(size.get());
        }
        functions.push(CachedFunction {
            address,
            size,
            name,
            krate,
            levels: membership,
            role: stacks
                .code_placement
                .functions
                .get(&address)
                .map_or(Role::Strict, |function| function.role),
        });
    }
    functions.sort_by(|a, b| b.size.cmp(&a.size).then(a.address.cmp(&b.address)));
    (functions, levels)
}

fn cached_data(
    elf: &Executable<'_>,
    references: &[super::Reference],
    stacks: &InterruptStacks,
) -> (Vec<DataReference>, Objects) {
    let mut symbols: Objects = BTreeMap::new();
    for symbol in elf
        .symbols()
        .filter(|symbol| symbol.defined && symbol.size > 0 && symbol.kind == SymbolKind::Data)
    {
        // A symbol past 32 bits holds no address a reference makes.
        let Ok(address) = Address::of_field("symbol address", symbol.address) else {
            continue;
        };
        symbols
            .entry((address, symbol.size))
            .or_insert_with(|| DataObject {
                address,
                size: symbol.size,
                names: BTreeSet::new(),
            })
            .names
            .insert(symbol.demangled());
    }
    let code: Vec<_> = elf
        .sections()
        .filter(|section| section.executable)
        .collect();
    let mut objects = BTreeMap::new();
    let mut data = Vec::new();
    for &(function, site, target) in references {
        let object = symbols
            .values()
            .filter(|object| {
                target
                    .checked_sub(object.address)
                    .is_some_and(|offset| u64::from(offset.get()) < object.size)
            })
            .min_by_key(|object| (object.size, object.address));
        // The hook's cache-safety test includes calls and function addresses.
        // Those are already measured as code, rather than as data objects.
        if object.is_none()
            && code
                .iter()
                .any(|section| section.contains(u64::from(target.get())))
        {
            continue;
        }
        let key = object.map(|object| (object.address, object.size));
        if let Some(object) = object {
            objects.insert((object.address, object.size), object.clone());
        }
        data.push(DataReference {
            function,
            name: stacks.name(function),
            site,
            target,
            object: key,
        });
    }
    (data, objects)
}

#[cfg(test)]
pub(super) mod tests;
