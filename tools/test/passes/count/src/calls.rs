//! Who called a function and how often: a node for each way of calls that a case goes, with a count by the address in it. What
//! the report tells is made of these as a go is over, and the tree of the calls as the case is.

use std::collections::BTreeMap;

use crate::names::Writer;
use crate::places::{Place, Places};
use crate::words::Whose;

/// Where a function was called from: the node that called it, and the address of the call.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Site {
    pub(crate) node: usize,
    pub(crate) pc: u32,
}

/// What an instruction has of those who called it, where its own place says nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Above {
    pub(crate) steps: u64,
    /// The written function, with the writer.
    pub(crate) written: Option<(usize, Writer)>,
    pub(crate) owner: Option<usize>,
}

impl Above {
    /// What a call at `place`, under `self`, hands down.
    fn under(self, place: Place) -> Self {
        let written = place.written.map(|(at, by)| (at.function, by));
        Self {
            steps: self.steps | place.steps,
            written: written.or(self.written),
            owner: place.owner.or(self.owner),
        }
    }
}

/// A function of the image as one way of calls comes to it, in one turn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    /// Who called it; none of what the run began with.
    pub(crate) from: Option<Site>,
    pub(crate) above: Above,
    pub(crate) turn: Whose,
    /// Its addresses, and the place of their counts.
    pub(crate) begins: u32,
    pub(crate) ends: u32,
    counts: usize,
    /// Whether it copies memory.
    pub(crate) copies: bool,
    /// How often it was entered while the case was counted.
    entered: u64,
}

/// The nodes of a case.
#[derive(Default)]
pub(crate) struct Nodes {
    nodes: Vec<Node>,
    known: BTreeMap<(Option<Site>, u32, bool), usize>,
    /// By the halfword of each node: how often it ran in this go, and in those before it.
    go: Vec<u32>,
    before: Vec<u64>,
    /// The nodes that ran in this go.
    touched: Vec<usize>,
    is_touched: Vec<bool>,
}

fn halves(octets: u32) -> usize {
    usize::try_from(octets.div_ceil(2)).unwrap_or(0)
}

impl Nodes {
    pub(crate) fn get(&self, at: usize) -> Option<&Node> {
        self.nodes.get(at)
    }

    /// The node of the function at `pc`, called from `from`, in `turn`.
    pub(crate) fn of(
        &mut self,
        places: &Places<'_>,
        from: Option<Site>,
        pc: u32,
        turn: Whose,
    ) -> usize {
        // An address in no function is a piece of its own.
        let (begins, ends) = places.around_of(pc).unwrap_or((pc, pc.saturating_add(2)));
        let key = (from, begins, turn == Whose::Others);
        if let Some(at) = self.known.get(&key) {
            return *at;
        }
        let above = from.and_then(|site| {
            let caller = self.nodes.get(site.node)?;
            Some(caller.above.under(places.place(site.pc)))
        });
        let at = self.nodes.len();
        let counts = self.go.len();
        let more = counts.saturating_add(halves(ends.saturating_sub(begins)));
        self.go.resize(more, 0);
        self.before.resize(more, 0);
        self.is_touched.push(false);
        self.nodes.push(Node {
            from,
            above: above.unwrap_or_default(),
            turn,
            begins,
            ends,
            counts,
            copies: places.place(pc).copies,
            entered: 0,
        });
        self.known.insert(key, at);
        at
    }

    /// The node at `at` is entered while the case is counted.
    pub(crate) fn enters(&mut self, at: usize) {
        if let Some(node) = self.nodes.get_mut(at) {
            node.entered = node.entered.saturating_add(1);
        }
    }

    /// The instruction at `pc` of the node at `at` runs.
    #[inline]
    pub(crate) fn ran(&mut self, at: usize, pc: u32) {
        let Some(node) = self.nodes.get(at) else {
            return;
        };
        let half = halves(pc.wrapping_sub(node.begins) & !1).saturating_add(node.counts);
        if let Some(count) = self.go.get_mut(half) {
            *count = count.saturating_add(1);
        }
        if let Some(touched) = self.is_touched.get_mut(at)
            && !*touched
        {
            *touched = true;
            self.touched.push(at);
        }
    }

    /// The go is over: `tells` is told of each instruction that ran in it, and how often, in its node.
    pub(crate) fn over(&mut self, mut tells: impl FnMut(&Node, u32, u64)) {
        for at in core::mem::take(&mut self.touched) {
            if let Some(touched) = self.is_touched.get_mut(at) {
                *touched = false;
            }
            let Some(node) = self.nodes.get(at) else {
                continue;
            };
            let to = node
                .counts
                .saturating_add(halves(node.ends.saturating_sub(node.begins)));
            let go = self.go.get_mut(node.counts..to).unwrap_or_default();
            let before = self.before.get_mut(node.counts..to).unwrap_or_default();
            let mut pc = node.begins;
            for (ran, before) in go.iter_mut().zip(before) {
                if *ran != 0 {
                    let times = u64::from(core::mem::take(ran));
                    *before = before.saturating_add(times);
                    tells(node, pc, times);
                }
                pc = pc.saturating_add(2);
            }
        }
    }

    /// The tree of all that ran: by the paths of the functions as they were written, whoever is inlined in whom.
    pub(crate) fn tree(&self, places: &Places<'_>) -> Tree {
        let says = |number: usize, turn: Whose| {
            let name = places.path(number);
            let owner = places.owner(&name, turn);
            (name, owner)
        };
        let mut tree = Tree::default();
        // Under which branch the function of each node stands; who calls is before whom it calls.
        let mut stands: Vec<usize> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let under = match node.from {
                Some(site) => {
                    let under = stands.get(site.node).copied().unwrap_or(0);
                    let caller = self.nodes.get(site.node);
                    let turn = caller.map_or(node.turn, |caller| caller.turn);
                    tree.down(under, &places.chain(site.pc), &|of| says(of, turn))
                }
                None => 0,
            };
            stands.push(under);
            let to = halves(node.ends.saturating_sub(node.begins)).saturating_add(node.counts);
            let ran = self.before.get(node.counts..to).unwrap_or_default();
            // Neighbors are mostly of one chain.
            let mut last: Option<(std::sync::Arc<[usize]>, usize)> = None;
            let mut pc = node.begins;
            for ran in ran {
                let at = pc;
                pc = pc.saturating_add(2);
                // The names of what never ran are not read.
                if *ran == 0 {
                    continue;
                }
                let written = places.place(at).written.map(|(_, by)| by);
                let written = written.or(node.above.written.map(|(_, by)| by));
                if written != Some(Writer::Ours) {
                    continue;
                }
                let chain = places.chain(at);
                let branch = match &last {
                    Some((known, branch)) if *known == chain => *branch,
                    _ => tree.down(under, &chain, &|of| says(of, node.turn)),
                };
                last = Some((chain, branch));
                if let Some(branch) = tree.branches.get_mut(branch) {
                    branch.own = branch.own.saturating_add(*ran);
                }
            }
            let outermost = places.chain(node.begins);
            if node.entered != 0
                && let Some(outermost) = outermost.get(..1)
            {
                let at = tree.down(under, outermost, &|of| says(of, node.turn));
                if at != under
                    && let Some(branch) = tree.branches.get_mut(at)
                {
                    branch.calls = branch.calls.saturating_add(node.entered);
                }
            }
        }
        tree.sums();
        tree
    }
}

/// A function under those who called it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Branch {
    /// Its path; empty of the case itself.
    pub(crate) name: String,
    /// Its number among the written functions' paths.
    number: Option<usize>,
    /// Its place among the owners of the words.
    pub(crate) owner: usize,
    /// The instructions of its own, and with those of all under it.
    pub(crate) own: u64,
    pub(crate) whole: u64,
    /// How often it was called; nought of one that is inlined here.
    pub(crate) calls: u64,
    /// The places of those that it called.
    pub(crate) under: Vec<usize>,
}

/// The calls of a case: the first branch is the case itself.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Tree {
    pub(crate) branches: Vec<Branch>,
}

impl Tree {
    /// The branch `chain` leads to from the one at `at`: a function in itself, as a closure in its own, is no further one. Of a
    /// new one `says` has the path and the owner, which is that of who called it where it has none.
    fn down(
        &mut self,
        at: usize,
        chain: &[usize],
        says: &impl Fn(usize) -> (String, Option<usize>),
    ) -> usize {
        if self.branches.is_empty() {
            self.branches.push(Branch::default());
        }
        let mut at = at;
        for number in chain {
            let Some(branch) = self.branches.get(at) else {
                return at;
            };
            if branch.number == Some(*number) {
                continue;
            }
            let has = |under: &&usize| {
                let under = self.branches.get(**under);
                under.is_some_and(|under| under.number == Some(*number))
            };
            if let Some(under) = branch.under.iter().find(has) {
                at = *under;
                continue;
            }
            let next = self.branches.len();
            let (name, owner) = says(*number);
            let owner = owner.unwrap_or(branch.owner);
            if let Some(branch) = self.branches.get_mut(at) {
                branch.under.push(next);
            }
            self.branches.push(Branch {
                name,
                number: Some(*number),
                owner,
                ..Branch::default()
            });
            at = next;
        }
        at
    }

    /// The sums of all under each, and the dearest first.
    fn sums(&mut self) {
        // One that is under another was made behind it.
        for at in (0..self.branches.len()).rev() {
            let Some(branch) = self.branches.get(at) else {
                continue;
            };
            let mut under: Vec<(u64, usize)> = branch
                .under
                .iter()
                .filter_map(|under| Some((self.branches.get(*under)?.whole, *under)))
                .collect();
            under.sort_by_key(|(whole, at)| (core::cmp::Reverse(*whole), *at));
            let sum: u64 = under.iter().map(|(whole, _)| whole).sum();
            if let Some(branch) = self.branches.get_mut(at) {
                branch.whole = branch.own.saturating_add(sum);
                branch.under = under.into_iter().map(|(_, at)| at).collect();
            }
        }
    }

    pub(crate) fn get(&self, at: usize) -> Option<&Branch> {
        self.branches.get(at)
    }
}

#[cfg(test)]
impl Tree {
    /// The tree of `chains` of functions, each with the instructions of its last one, and how often that was called.
    pub(crate) fn of(chains: &[(&[&str], u64, u64)]) -> Self {
        let mut names: Vec<&str> = Vec::new();
        let mut tree = Self::default();
        for (chain, own, calls) in chains {
            let numbers: Vec<usize> = chain
                .iter()
                .map(|name| {
                    names.iter().position(|of| of == name).unwrap_or_else(|| {
                        names.push(name);
                        names.len() - 1
                    })
                })
                .collect();
            let at = tree.down(0, &numbers, &|of| {
                let name = names[of].to_owned();
                let owner = name.starts_with("oer_b").then_some(1);
                (name, owner)
            });
            tree.branches[at].own += own;
            tree.branches[at].calls += calls;
        }
        tree.sums();
        tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function has a branch under each that called it, and a sum of all under it; the dearest stand first. One in itself is
    /// no further branch, and one without an owner has its caller's.
    #[test]
    fn a_function_stands_under_each_who_called_it() {
        let tree = Tree::of(&[
            (&["oer_a::f"], 10, 1),
            (&["oer_a::f", "core::cmp::min"], 5, 0),
            (&["oer_a::f", "oer_b::g"], 100, 2),
            (&["oer_a::f", "oer_b::g", "oer_b::g"], 7, 0),
            (&["oer_a::f", "oer_b::g", "memcpy"], 30, 3),
            (&["oer_b::g"], 1, 1),
        ]);
        let mut seen = Vec::new();
        let mut left = vec![(0, 0)];
        while let Some((at, deep)) = left.pop() {
            let of = tree.get(at).unwrap();
            seen.push((deep, of.name.as_str(), of.owner, of.own, of.whole, of.calls));
            left.extend(of.under.iter().rev().map(|under| (*under, deep + 1)));
        }
        assert_eq!(
            seen,
            [
                (0, "", 0, 0, 153, 0),
                (1, "oer_a::f", 0, 10, 152, 1),
                (2, "oer_b::g", 1, 107, 137, 2),
                (3, "memcpy", 1, 30, 30, 3),
                (2, "core::cmp::min", 0, 5, 5, 0),
                (1, "oer_b::g", 1, 1, 1, 1),
            ]
        );
    }
}
