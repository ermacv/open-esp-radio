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

use oer_portable_values_address_space::{Address, Image};

/// A node of a graph the stretch walks: an instruction's or a function's
/// address.
type Node = Address<Image>;
use std::collections::{BTreeMap, BTreeSet};

use crate::{Analysis, FunctionFacts, Resolutions, TransferKind};

/// A loop on a stretch's path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Loop {
    pub function: Node,
    pub head: Node,
    /// The loop's own instructions, its calls' not counted.
    pub instructions: u64,
    /// Its body calls a function.
    pub calls: bool,
}

/// Why a stretch's count is a lower bound.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Open {
    /// A call at the site whose targets nothing resolves.
    Call(Node),
    /// A recursion into the function.
    Recursion(Node),
}

/// The longest stretch from a start.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stretch {
    /// The path's instructions, its start counted: zero when no path from
    /// the start ends.
    pub instructions: u64,
    /// The functions of the path, each with the instructions it adds of its
    /// own and how many times the path enters it.
    pub functions: BTreeMap<Node, (u64, u64)>,
    /// The calls and tail transfers of the path by their sites, each with how
    /// many times the path passes it.
    pub calls: BTreeMap<Node, u64>,
    /// Each loop once, in the order the path meets it.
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
        for (&site, &passes) in &other.calls {
            let entry = self.calls.entry(site).or_default();
            *entry = entry.saturating_add(passes.saturating_mul(times.max(1)));
        }
        for found in &other.loops {
            if !self.loops.contains(found) {
                self.loops.push(found.clone());
            }
        }
        self.open.extend(other.open.iter().copied());
    }
}

/// One function's graph: its instructions, internal edges, the calls at
/// each instruction and where its paths end.
struct Graph {
    entry: Node,
    nodes: Vec<Node>,
    successors: BTreeMap<Node, Vec<Node>>,
    predecessors: BTreeMap<Node, Vec<Node>>,
}

impl Graph {
    fn of(facts: &FunctionFacts) -> Self {
        let entry = facts.function.address;
        let mut nodes: BTreeSet<Node> = BTreeSet::from([entry]);
        let mut successors: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
        let mut predecessors: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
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

    fn next(&self, node: Node) -> &[Node] {
        self.successors.get(&node).map_or(&[], Vec::as_slice)
    }

    /// A depth-first search from `start`: the edges back to a node on its
    /// stack, and the nodes in the order they finish.
    fn search(&self, start: Node) -> (BTreeSet<(Node, Node)>, Vec<Node>) {
        let mut back = BTreeSet::new();
        let mut order = Vec::new();
        let mut seen = BTreeSet::from([start]);
        let mut on_stack = BTreeSet::from([start]);
        let mut stack = vec![(start, 0_usize)];
        while let Some(&mut (node, ref mut index)) = stack.last_mut() {
            if let Some(&child) = self.next(node).get(*index) {
                *index = index.saturating_add(1);
                if on_stack.contains(&child) {
                    back.insert((node, child));
                } else if seen.insert(child) {
                    on_stack.insert(child);
                    stack.push((child, 0));
                }
            } else {
                order.push(node);
                on_stack.remove(&node);
                stack.pop();
            }
        }
        (back, order)
    }

    /// The instructions of the longest pass through a loop: from its head,
    /// within its `members`, no back edge taken.
    ///
    /// The nodes are taken in the order a depth-first search from the head
    /// finishes them: a node's back edges lead to an ancestor still on the
    /// search's stack (the head among them), which finishes after it, so no
    /// length is known there yet and none is read. A back edge is not
    /// taken without being named.
    fn pass(&self, head: Node, members: &[Node]) -> u64 {
        let inside: BTreeSet<Node> = members.iter().copied().collect();
        let (_, order) = self.search(head);
        let mut longest: BTreeMap<Node, u64> = BTreeMap::new();
        for node in order.into_iter().filter(|node| inside.contains(node)) {
            let further = self
                .next(node)
                .iter()
                .filter(|next| inside.contains(next))
                .filter_map(|next| longest.get(next).copied())
                .max()
                .unwrap_or(0);
            longest.insert(node, further.saturating_add(1));
        }
        longest.get(&head).copied().unwrap_or(1)
    }

    /// The strongly connected parts of the graph (Kosaraju, iterative):
    /// each node's part, and the parts' nodes.
    fn parts(&self) -> (BTreeMap<Node, usize>, Vec<Vec<Node>>) {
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
    At(&'e BTreeSet<Node>),
}

impl Analysis {
    /// The longest stretch from `root`'s entry to its return.
    pub fn stretch(&self, root: Node, resolutions: &Resolutions) -> Stretch {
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
        function: Node,
        start: Node,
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
    ) -> (BTreeMap<Node, Vec<Node>>, BTreeSet<Node>) {
        let mut calls: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
        let mut unresolved = BTreeSet::new();
        for transfer in &facts.transfers {
            let targets: Vec<Node> = match transfer.target {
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
        function: Node,
        start: Option<Node>,
        end: End<'_>,
        resolutions: &Resolutions,
        memo: &mut BTreeMap<Node, Stretch>,
        stack: &mut Vec<Node>,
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
        let mut below: BTreeMap<Node, Stretch> = BTreeMap::new();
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
        let ends_at = |node: Node| matches!(end, End::At(set) if set.contains(&node));
        let first = start.unwrap_or(graph.entry);
        let (part_of, parts) = graph.parts();
        // A depth-first search from the start: its back edges close the
        // loops; without them the graph is acyclic, and each loop is passed
        // at most once on a path. Its finishing order puts each node after
        // what it reaches.
        let (back, order) = graph.search(first);
        // Nodes in finishing order: a back edge leads to an ancestor that
        // finishes later, whose length is not yet known when the node's is
        // taken, so no path closes a loop (as in `Graph::pass`).
        // Where a path may end: an instruction with no successor (a return,
        // a tail transfer, a trap), or one before an end.
        let exit = |node: Node| {
            graph.next(node).is_empty() || graph.next(node).iter().any(|&next| ends_at(next))
        };
        let weight = |node: Node| {
            1_u64.saturating_add(below.get(&node).map_or(0, |callee| callee.instructions))
        };
        // The longest from each node to where a path may end; none where no
        // path from it ends without closing a loop.
        let mut longest: BTreeMap<Node, (u64, Option<Node>)> = BTreeMap::new();
        for &node in &order {
            if ends_at(node) && node != first {
                continue;
            }
            let mut best: Option<(u64, Option<Node>)> = exit(node).then_some((0, None));
            for &next in graph.next(node) {
                if ends_at(next) {
                    continue;
                }
                if let Some(&(length, _)) = longest.get(&next)
                    && best.is_none_or(|(known, _)| length > known)
                {
                    best = Some((length, Some(next)));
                }
            }
            if let Some((length, next)) = best {
                longest.insert(node, (length.saturating_add(weight(node)), next));
            }
        }
        let mut path = Vec::new();
        let mut at = longest.contains_key(&first).then_some(first);
        while let Some(node) = at {
            path.push(node);
            at = longest.get(&node).and_then(|&(_, next)| next);
        }
        let own = u64::try_from(path.len()).unwrap_or(u64::MAX);
        let mut met = BTreeSet::new();
        for &node in &path {
            if let Some(callee) = below.get(&node) {
                stretch.add(callee, 1);
                let passes = stretch.calls.entry(node).or_default();
                *passes = passes.saturating_add(1);
            }
            if unresolved.contains(&node) {
                stretch.open.insert(Open::Call(node));
            }
            let Some(&index) = part_of.get(&node) else {
                continue;
            };
            let members = parts.get(index).map_or(&[][..], Vec::as_slice);
            let cyclic = members.len() > 1 || graph.next(node).contains(&node);
            if !cyclic || !met.insert(index) {
                continue;
            }
            let head = members
                .iter()
                .copied()
                .find(|&member| back.iter().any(|&(_, to)| to == member))
                .or_else(|| members.first().copied())
                .unwrap_or(node);
            let found = Loop {
                function,
                head,
                instructions: graph.pass(head, members),
                calls: members.iter().any(|member| calls.contains_key(member)),
            };
            if !stretch.loops.contains(&found) {
                stretch.loops.push(found);
            }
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
