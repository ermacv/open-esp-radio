//! The longest stretch: the most instructions on a path through a root's
//! code from a start to where it gives its level up, read over the
//! functions' own graphs ([`FunctionFacts::edges`]) and the calls the
//! bound's walk follows.
//!
//! How often a loop runs is not known: each loop on a path is passed once
//! (all its instructions counted once), and named with its head, its
//! instructions in one pass and whether its body calls. A path with a loop,
//! a call no fact resolves or a recursion counts "at least" its
//! instructions. Instructions are not time: a read of a device's word, a
//! wait of the hardware and a memory's speed are not in them.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Analysis, FunctionFacts, Resolutions, TransferKind};

/// A loop on a stretch's path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Loop {
    pub function: u32,
    pub head: u32,
    /// The loop's own instructions, its calls' not counted.
    pub instructions: u64,
    /// Its body calls a function.
    pub calls: bool,
}

/// Why a stretch's count is a lower bound.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Open {
    /// A call at the site whose targets nothing resolves.
    Call(u32),
    /// A recursion into the function.
    Recursion(u32),
}

/// The longest stretch from a start.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stretch {
    pub instructions: u64,
    /// The functions of the path, each with the instructions it adds of its
    /// own and how many times the path enters it.
    pub functions: BTreeMap<u32, (u64, u64)>,
    pub loops: Vec<Loop>,
    pub open: BTreeSet<Open>,
}

impl Stretch {
    /// The count is a lower bound: a loop, an unresolved call or a
    /// recursion lies on the path.
    pub fn at_least(&self) -> bool {
        !self.loops.is_empty() || !self.open.is_empty()
    }

    fn add(&mut self, other: &Self, times: u64) {
        self.instructions = self.instructions.saturating_add(other.instructions);
        for (&function, &(own, entered)) in &other.functions {
            let entry = self.functions.entry(function).or_default();
            entry.0 = entry.0.saturating_add(own);
            entry.1 = entry.1.saturating_add(entered.saturating_mul(times.max(1)));
        }
        self.loops.extend(other.loops.iter().cloned());
        self.open.extend(other.open.iter().copied());
    }
}

/// One function's graph: its instructions, internal edges, the calls at
/// each instruction and where its paths end.
struct Graph {
    entry: u32,
    nodes: Vec<u32>,
    successors: BTreeMap<u32, Vec<u32>>,
    predecessors: BTreeMap<u32, Vec<u32>>,
}

impl Graph {
    fn of(facts: &FunctionFacts) -> Self {
        let entry = facts.function.address;
        let mut nodes: BTreeSet<u32> = BTreeSet::from([entry]);
        let mut successors: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut predecessors: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &(from, to) in &facts.edges {
            nodes.insert(from);
            nodes.insert(to);
            successors.entry(from).or_default().push(to);
            predecessors.entry(to).or_default().push(from);
        }
        Self {
            entry,
            nodes: nodes.into_iter().collect(),
            successors,
            predecessors,
        }
    }

    fn next(&self, node: u32) -> &[u32] {
        self.successors.get(&node).map_or(&[], Vec::as_slice)
    }

    /// The strongly connected parts of the graph (Kosaraju, iterative):
    /// each node's part, and the parts' nodes.
    fn parts(&self) -> (BTreeMap<u32, usize>, Vec<Vec<u32>>) {
        let mut seen = BTreeSet::new();
        let mut order = Vec::new();
        for &start in &self.nodes {
            if !seen.insert(start) {
                continue;
            }
            let mut stack = vec![(start, 0_usize)];
            while let Some(&mut (node, ref mut index)) = stack.last_mut() {
                let next = self.next(node);
                if let Some(&child) = next.get(*index) {
                    *index = index.saturating_add(1);
                    if seen.insert(child) {
                        stack.push((child, 0));
                    }
                } else {
                    order.push(node);
                    stack.pop();
                }
            }
        }
        let mut part_of = BTreeMap::new();
        let mut parts = Vec::new();
        for &start in order.iter().rev() {
            if part_of.contains_key(&start) {
                continue;
            }
            let index = parts.len();
            let mut members = Vec::new();
            let mut work = vec![start];
            part_of.insert(start, index);
            while let Some(node) = work.pop() {
                members.push(node);
                for &before in self.predecessors.get(&node).into_iter().flatten() {
                    if let std::collections::btree_map::Entry::Vacant(slot) = part_of.entry(before)
                    {
                        slot.insert(index);
                        work.push(before);
                    }
                }
            }
            members.sort_unstable();
            parts.push(members);
        }
        (part_of, parts)
    }
}

/// Where a stretch from a start ends.
#[derive(Clone, Copy)]
pub enum End<'e> {
    /// At the function's returns and tail transfers.
    Return,
    /// Also at any of these instructions, and before them.
    At(&'e BTreeSet<u32>),
}

impl Analysis {
    /// The longest stretch from `root`'s entry to its return.
    pub fn stretch(&self, root: u32, resolutions: &Resolutions) -> Stretch {
        let mut memo = BTreeMap::new();
        self.longest(
            root,
            None,
            End::Return,
            resolutions,
            &mut memo,
            &mut Vec::new(),
        )
    }

    /// The longest stretch in `function` from `start` (counted) to `end`.
    pub fn stretch_from(
        &self,
        function: u32,
        start: u32,
        end: End<'_>,
        resolutions: &Resolutions,
    ) -> Stretch {
        let mut memo = BTreeMap::new();
        self.longest(
            function,
            Some(start),
            end,
            resolutions,
            &mut memo,
            &mut Vec::new(),
        )
    }

    /// The calls at each instruction of `facts`, their targets resolved as
    /// the bound's walk resolves them; an unresolved one is named.
    fn calls_of(
        &self,
        facts: &FunctionFacts,
        resolutions: &Resolutions,
    ) -> (BTreeMap<u32, Vec<u32>>, BTreeSet<u32>) {
        let mut calls: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut unresolved = BTreeSet::new();
        for transfer in &facts.transfers {
            let targets: Vec<u32> = match transfer.target {
                Some(target) => vec![target],
                None => match resolutions.get(transfer.site) {
                    Some(resolved) if resolved.resolves() => {
                        resolved.targets.iter().copied().collect()
                    }
                    _ => {
                        unresolved.insert(transfer.site);
                        continue;
                    }
                },
            };
            let targets = targets
                .into_iter()
                .filter(|target| {
                    !resolutions.is_exit(*target) && self.functions.contains_key(target)
                })
                .filter(|&target| {
                    transfer.kind == TransferKind::Call || target != facts.function.address
                });
            calls.entry(transfer.site).or_default().extend(targets);
        }
        (calls, unresolved)
    }

    fn longest(
        &self,
        function: u32,
        start: Option<u32>,
        end: End<'_>,
        resolutions: &Resolutions,
        memo: &mut BTreeMap<u32, Stretch>,
        stack: &mut Vec<u32>,
    ) -> Stretch {
        let whole = start.is_none() && matches!(end, End::Return);
        if whole && let Some(known) = memo.get(&function) {
            return known.clone();
        }
        let mut stretch = Stretch::default();
        if stack.contains(&function) {
            stretch.open.insert(Open::Recursion(function));
            return stretch;
        }
        let Some(facts) = self.functions.get(&function) else {
            return stretch;
        };
        stack.push(function);
        let graph = Graph::of(facts);
        let (calls, unresolved) = self.calls_of(facts, resolutions);
        // Each instruction's weight: itself and the longest of its calls.
        let mut below: BTreeMap<u32, Stretch> = BTreeMap::new();
        for (&site, targets) in &calls {
            let mut best = Stretch::default();
            for &target in targets {
                let callee = self.longest(target, None, End::Return, resolutions, memo, stack);
                if callee.instructions >= best.instructions {
                    best = callee;
                }
            }
            below.insert(site, best);
        }
        let ends_at = |node: u32| matches!(end, End::At(set) if set.contains(&node));
        let (part_of, parts) = graph.parts();
        // Each part's weight, and the longest from it to an end.
        let mut longest: BTreeMap<usize, (u64, Option<usize>)> = BTreeMap::new();
        // Parts in reverse topological order: Kosaraju numbers them in
        // topological order of the condensation.
        for index in (0..parts.len()).rev() {
            let members = parts.get(index).map_or(&[][..], Vec::as_slice);
            let weight: u64 = members
                .iter()
                .map(|node| {
                    1_u64.saturating_add(below.get(node).map_or(0, |callee| callee.instructions))
                })
                .fold(0, u64::saturating_add);
            let mut best = (0_u64, None);
            for &node in members {
                if ends_at(node) && Some(node) != start {
                    continue;
                }
                for &next in graph.next(node) {
                    let Some(&to) = part_of.get(&next) else {
                        continue;
                    };
                    if to == index || ends_at(next) {
                        continue;
                    }
                    let further = longest.get(&to).map_or(0, |&(length, _)| length);
                    if further > best.0 || best.1.is_none() {
                        best = (further, Some(to));
                    }
                }
            }
            longest.insert(index, (weight.saturating_add(best.0), best.1));
        }
        let first = start.unwrap_or(graph.entry);
        let mut at = part_of.get(&first).copied();
        let mut own = 0_u64;
        while let Some(index) = at {
            let members = parts.get(index).map_or(&[][..], Vec::as_slice);
            own = own.saturating_add(u64::try_from(members.len()).unwrap_or(u64::MAX));
            for node in members {
                if let Some(callee) = below.get(node) {
                    stretch.add(callee, 1);
                }
                if unresolved.contains(node) {
                    stretch.open.insert(Open::Call(*node));
                }
            }
            let cyclic = members.len() > 1
                || members
                    .first()
                    .is_some_and(|&node| graph.next(node).contains(&node));
            if cyclic {
                let head = members
                    .iter()
                    .copied()
                    .find(|&node| {
                        node == graph.entry
                            || graph
                                .predecessors
                                .get(&node)
                                .into_iter()
                                .flatten()
                                .any(|before| part_of.get(before) != Some(&index))
                    })
                    .or_else(|| members.first().copied())
                    .unwrap_or(graph.entry);
                stretch.loops.push(Loop {
                    function,
                    head,
                    instructions: u64::try_from(members.len()).unwrap_or(u64::MAX),
                    calls: members.iter().any(|node| calls.contains_key(node)),
                });
            }
            at = longest.get(&index).and_then(|&(_, next)| next);
        }
        stretch.instructions = stretch.instructions.saturating_add(own);
        let entry = stretch.functions.entry(function).or_default();
        entry.0 = entry.0.saturating_add(own);
        entry.1 = entry.1.saturating_add(1);
        stack.pop();
        if whole {
            memo.insert(function, stretch.clone());
        }
        stretch
    }
}

#[cfg(test)]
mod tests;
