//! The executor/task boundary comes from resolution facts, never names.

use super::Result;
use oer_build_chip_facts::{Memory, RegionKind};
use oer_build_image_stack::{
    Analysis, Class, Function, HartStack, Resolutions, Stacks, task_poll_sites,
};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Role {
    Strict,
    Task,
}

impl fmt::Display for Role {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Strict => "strict",
            Self::Task => "task",
        })
    }
}

/// Where a function's code lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Location {
    Sram,
    Rom,
    Psram,
    Flash,
    Other,
}

impl Location {
    /// Where the code of `size` bytes at `address` lies, by the region of
    /// `memory` that holds it: RAM in the DMA window is the SRAM, cached
    /// read-only memory flash, cached RAM PSRAM; outside every region, ROM,
    /// unless it is one of `own` functions.
    pub(crate) fn of(
        memory: &Memory,
        own: &BTreeSet<Address<Space>>,
        address: Address<Space>,
        size: Offset,
    ) -> Self {
        let start = u64::from(address.get());
        let end = start + u64::from(size.get().max(1));
        match memory.region_of(start, end).map(|at| at.attributes) {
            Some(at) if at.kind == RegionKind::Dma => Self::Sram,
            Some(at) if at.cached() && !at.writable() => Self::Flash,
            Some(at) if at.cached() => Self::Psram,
            Some(_) => Self::Other,
            None if !own.contains(&address) => Self::Rom,
            None => Self::Other,
        }
    }

    pub(crate) fn cached(self) -> bool {
        matches!(self, Self::Psram | Self::Flash)
    }

    /// Where it is, as the record names it.
    pub(crate) fn place(self) -> oer_build_image_report::sram_reach::Place {
        use oer_build_image_report::sram_reach::Place;
        match self {
            Self::Sram => Place::Sram,
            Self::Rom => Place::Rom,
            Self::Psram => Place::Psram,
            Self::Flash => Place::Flash,
            Self::Other => Place::Other,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Sram => "SRAM",
            Self::Rom => "ROM",
            Self::Psram => "PSRAM",
            Self::Flash => "flash XIP",
            Self::Other => "other",
        })
    }
}

#[derive(Debug)]
pub(super) struct PlacedFunction {
    pub size: Offset,
    pub role: Role,
    pub location: Location,
}

#[derive(Debug)]
pub(super) struct ContextCode {
    pub hart: u32,
    pub level: u32,
    /// The level's class ([`super::classes::context_class`]); `None` for the
    /// exception.
    pub class: Option<Class>,
    pub strict: BTreeSet<Address<Space>>,
    pub tasks: BTreeSet<Address<Space>>,
    pub task_roots: BTreeSet<Address<Space>>,
    pub cached_paths: BTreeMap<Address<Space>, Vec<Address<Space>>>,
    /// Calls into the panic machinery from the strict code, by caller and
    /// callee: reported, not gated.
    pub panics: Vec<(Address<Space>, Address<Space>)>,
}

impl fmt::Display for ContextCode {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "hart {} ", self.hart)?;
        match self.class {
            None => out.write_str("exception"),
            Some(class) => write!(out, "P{} ({class})", self.level),
        }
    }
}

/// Resolved interrupt code partitioned at the task-poll sites of each level
/// task's level.
/// A function with any strict path keeps the strict classification.
#[derive(Debug, Default)]
pub struct CodePlacement {
    pub(super) contexts: Vec<ContextCode>,
    pub(super) functions: BTreeMap<Address<Space>, PlacedFunction>,
    pub(super) panic: BTreeSet<Address<Space>>,
}

impl CodePlacement {
    /// The full code inventory of every declared interrupt handler, on every
    /// hart. Include executor tasks as the handler audit did before; the
    /// exception and panic entry paths have their own audits.
    pub(super) fn handler_code(
        &self,
        analysis: &Analysis,
        names: &crate::stack::Names,
        memory: &Memory,
    ) -> super::HandlerCode {
        let reached = self
            .contexts
            .iter()
            .filter(|context| context.level != 0)
            .flat_map(|context| context.strict.union(&context.tasks).copied())
            .collect();
        super::handler_code(analysis, &reached, names, memory)
    }

    /// The handler code in cached memory with its path from its level's
    /// root, by context: as the interrupt check found it.
    pub(crate) fn cached_paths(
        &self,
    ) -> impl Iterator<Item = (String, Address<Space>, &[Address<Space>])> + '_ {
        self.contexts.iter().flat_map(|context| {
            context
                .cached_paths
                .iter()
                .map(move |(&function, path)| (context.to_string(), function, path.as_slice()))
        })
    }

    /// The code that must not depend on the cache for its data either: each hardware
    /// level's strict code, the exception entry's and the panic entry's reach.
    pub(crate) fn terminal(&self) -> BTreeSet<Address<Space>> {
        self.contexts
            .iter()
            .filter(|context| matches!(context.class, None | Some(Class::Hardware)))
            .flat_map(|context| context.strict.iter())
            .chain(&self.panic)
            .copied()
            .collect()
    }

    /// Every strict function with its size, wherever it lies.
    pub(crate) fn strict(&self) -> impl Iterator<Item = (Address<Space>, Offset)> + '_ {
        self.functions.iter().filter_map(|(&address, function)| {
            (function.role == Role::Strict).then_some((address, function.size))
        })
    }

    /// The resolved strict functions still in cached memory, by address and size.
    /// The image linker consumes this same partition as the final check.
    pub fn strict_cached(&self) -> impl Iterator<Item = (Address<Space>, Offset)> + '_ {
        self.functions.iter().filter_map(|(&address, function)| {
            (function.role == Role::Strict && function.location.cached())
                .then_some((address, function.size))
        })
    }

    pub(super) fn of(
        analysis: &Analysis,
        own: &[Function],
        harts: &[HartStack],
        inputs: &Stacks<'_>,
        panic: BTreeSet<Address<Space>>,
        memory: &Memory,
    ) -> Result<Self> {
        let mut contexts = Vec::new();
        let mut strict = panic.clone();
        let mut tasks = BTreeSet::new();
        for hart in harts {
            for level in hart.levels.iter().chain([&hart.exception]) {
                let class = (level.level != 0)
                    .then(|| super::classes::context_class(inputs.table, hart.core, level.level));
                // Only a level task's level grants the task-side PSRAM
                // permission. A poll on any other level cannot relax its
                // interrupt placement.
                let executor = super::classes::polls_tasks(class);
                let resolutions = inputs.resolutions_for(analysis, hart.core, level.level);
                let cut = if executor {
                    task_poll_sites(&resolutions)
                } else {
                    BTreeSet::new()
                };
                // A level's bound retains only its worst stack path. Placement
                // must cover every declared handler, including shorter, disjoint
                // paths; the exception still has its single bound root.
                let roots: BTreeSet<_> = std::iter::once(level.bound.root)
                    .chain(
                        inputs
                            .table
                            .iter()
                            .filter(|entry| {
                                level.level != 0
                                    && entry.core == hart.core
                                    && entry.level == level.level
                            })
                            .filter_map(|entry| entry.handler),
                    )
                    .collect();
                let mut full = level.bound.reached.clone();
                let mut reached = BTreeSet::new();
                for &root in &roots {
                    let prefix = analysis.reached_cut(root, &resolutions, &cut)?;
                    if cut.is_empty() {
                        full.extend(&prefix);
                    } else if root != level.bound.root {
                        full.extend(analysis.reached_cut(root, &resolutions, &BTreeSet::new())?);
                    }
                    reached.extend(prefix);
                }
                if !executor {
                    reached.extend(&full);
                }
                let task_roots = if executor {
                    reached
                        .iter()
                        .filter_map(|address| analysis.functions.get(address))
                        .flat_map(|facts| &facts.transfers)
                        .filter(|transfer| cut.contains(&transfer.site))
                        .filter_map(|transfer| transfer.target)
                        .collect()
                } else {
                    BTreeSet::new()
                };
                let task_code: BTreeSet<_> = full.difference(&reached).copied().collect();
                let cached: BTreeSet<_> = reached
                    .iter()
                    .copied()
                    .filter(|address| {
                        memory.cached().iter().any(|region| {
                            region.contains_range(
                                u64::from(address.get()),
                                u64::from(address.get()) + 4,
                            )
                        })
                    })
                    .collect();
                let cached_paths = paths(analysis, &roots, &resolutions, &cut, &reached, &cached);
                strict.extend(&reached);
                tasks.extend(&task_code);
                contexts.push(ContextCode {
                    hart: hart.core,
                    level: level.level,
                    class,
                    strict: reached,
                    tasks: task_code,
                    task_roots,
                    cached_paths,
                    panics: Vec::new(),
                });
            }
        }
        let own: BTreeSet<_> = own.iter().map(|function| function.address).collect();
        let functions = strict
            .union(&tasks)
            .filter_map(|&address| {
                let facts = analysis.functions.get(&address)?;
                let location = Location::of(memory, &own, address, facts.function.size);
                Some((
                    address,
                    PlacedFunction {
                        size: facts.function.size,
                        role: if strict.contains(&address) {
                            Role::Strict
                        } else {
                            Role::Task
                        },
                        location,
                    },
                ))
            })
            .collect();
        Ok(Self {
            contexts,
            functions,
            panic,
        })
    }

    /// The strict code in cached memory by context and in all, and the
    /// executor task code in PSRAM, as the record holds them.
    pub(super) fn summary(
        &self,
        name: impl Fn(Address<Space>) -> String,
    ) -> oer_build_image_report::interrupts::CodeSummary {
        use oer_build_image_report::interrupts::{CodeSummary, LevelCode};
        let count = |addresses: &BTreeSet<Address<Space>>| {
            addresses
                .iter()
                .filter_map(|address| self.functions.get(address))
                .filter(|function| function.role == Role::Strict && function.location.cached())
                .fold((0_usize, 0_u64), |(functions, bytes), function| {
                    (
                        functions.saturating_add(1),
                        bytes.saturating_add(u64::from(function.size.get())),
                    )
                })
        };
        let total = |keep: &dyn Fn(&PlacedFunction) -> bool| {
            self.functions
                .values()
                .filter(|function| keep(function))
                .fold((0_usize, 0_u64), |(functions, bytes), function| {
                    (
                        functions.saturating_add(1),
                        bytes.saturating_add(u64::from(function.size.get())),
                    )
                })
        };
        let (strict_functions, strict_bytes) =
            total(&|function| function.role == Role::Strict && function.location.cached());
        let (task_functions, task_bytes) =
            total(&|function| function.role == Role::Task && function.location == Location::Psram);
        let mut by_level: Vec<LevelCode> = self
            .contexts
            .iter()
            .map(|context| {
                let (functions, bytes) = count(&context.strict);
                LevelCode {
                    context: context.to_string(),
                    functions,
                    bytes,
                }
            })
            .collect();
        if !self.panic.is_empty() {
            let (functions, bytes) = count(&self.panic);
            by_level.push(LevelCode {
                context: "panic path".to_owned(),
                functions,
                bytes,
            });
        }
        let roots: BTreeSet<_> = self
            .contexts
            .iter()
            .flat_map(|context| context.task_roots.iter().copied())
            .collect();
        CodeSummary {
            strict_functions,
            strict_bytes,
            by_level,
            task_functions,
            task_bytes,
            task_roots: roots.into_iter().map(name).collect(),
        }
    }

    /// The strict code by region, in the regions' order.
    pub(super) fn totals(&self) -> Vec<(oer_build_image_report::sram_reach::Place, usize, u64)> {
        [
            Location::Sram,
            Location::Rom,
            Location::Psram,
            Location::Flash,
            Location::Other,
        ]
        .into_iter()
        .map(|location| {
            let (functions, bytes) = self
                .functions
                .values()
                .filter(|function| function.role == Role::Strict && function.location == location)
                .fold((0_usize, 0_u64), |(functions, bytes), function| {
                    (
                        functions.saturating_add(1),
                        bytes.saturating_add(u64::from(function.size.get())),
                    )
                });
            (location.place(), functions, bytes)
        })
        .collect()
    }

    /// Each strict function in cached memory and the path to it, by context.
    pub(super) fn paths(
        &self,
        name: impl Fn(Address<Space>) -> String,
    ) -> Vec<oer_build_image_report::interrupts::CachedPath> {
        let mut paths = Vec::new();
        for context in &self.contexts {
            for (&address, path) in &context.cached_paths {
                let label = name(address);
                let krate = label
                    .split("::")
                    .next()
                    .unwrap_or(&label)
                    .trim_start_matches('<')
                    .to_owned();
                paths.push(oer_build_image_report::interrupts::CachedPath {
                    krate,
                    address: address.get(),
                    size: self
                        .functions
                        .get(&address)
                        .map_or(0, |function| function.size.get()),
                    context: context.to_string(),
                    path: path.iter().map(|&step| (name(step), step.get())).collect(),
                    function: label,
                });
            }
        }
        paths
    }
}

#[cfg(test)]
pub(super) mod tests;

/// Shortest resolved paths for diagnostics, restricted to the cut inventory.
/// Direct targets take precedence over supplemental resolutions, as in Walk.
fn paths(
    analysis: &Analysis,
    roots: &BTreeSet<Address<Space>>,
    resolutions: &Resolutions,
    cut: &BTreeSet<Address<Space>>,
    allowed: &BTreeSet<Address<Space>>,
    wanted: &BTreeSet<Address<Space>>,
) -> BTreeMap<Address<Space>, Vec<Address<Space>>> {
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let mut parents: BTreeMap<_, _> = roots.iter().map(|&root| (root, root)).collect();
    let mut queue: VecDeque<_> = roots.iter().copied().collect();
    while let Some(address) = queue.pop_front() {
        let Some(facts) = analysis.functions.get(&address) else {
            continue;
        };
        for transfer in &facts.transfers {
            if cut.contains(&transfer.site) {
                continue;
            }
            let targets = match transfer.target {
                Some(target) => BTreeSet::from([target]),
                None => resolutions
                    .get(transfer.site)
                    .filter(|resolution| resolution.resolves())
                    .map(|resolution| resolution.targets.clone())
                    .unwrap_or_default(),
            };
            for target in targets {
                if allowed.contains(&target) && !parents.contains_key(&target) {
                    parents.insert(target, address);
                    queue.push_back(target);
                }
            }
        }
    }
    wanted
        .iter()
        .filter_map(|&address| {
            let mut path = vec![address];
            let mut at = address;
            loop {
                let parent = *parents.get(&at)?;
                if parent == at {
                    break;
                }
                path.push(parent);
                at = parent;
            }
            path.reverse();
            Some((address, path))
        })
        .collect()
}
