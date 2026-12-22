//! The profile of a bound: what makes it up, read over the same call graph
//! the bound's walk follows, by a walk of its own that proves nothing.
//!
//! [`Analysis::profile`] first finds the worst chain again and compares its
//! depth with the bound's; where they differ it says so and gives nothing
//! else. Otherwise it gives:
//!
//! - the worst chain, step by step: each function's frame, the depth at its
//!   entry and at its deepest point;
//! - each function's cost: the bound recomputed with that function's frame
//!   (and so its calls' depths in it) zero, for the functions of the chains
//!   within [`NEAR_PERCENT`] of the bound, at most [`COSTS`], largest first;
//! - the next two chains: the worst that avoids the previous chains' largest
//!   avoidable frame;
//! - how many root-to-leaf chains reach 50, 75, 90 and 100 % of the bound,
//!   counted over the graph, the count saturating ("at least").
//!
//! A chain's depth is the deepest point it reaches. A direct self-call the
//! bound unfolds once ([`FunctionFacts::terminal_recursive_callees`]) is
//! followed as the bound follows it, and its step is marked.

use std::collections::{BTreeMap, BTreeSet};

use oer_analysis_riscv_model::{Error, ErrorCode, Result};
use oer_portable_values_address_space::{Address, Image, Offset};

use crate::{Analysis, Bound, Resolutions, TransferKind};

/// The functions whose cost is given: those of the chains this close to the
/// bound, in percent of it.
pub const NEAR_PERCENT: u64 = 10;
/// The costs given at most.
pub const COSTS: usize = 30;
/// The shares of the bound whose chains are counted, in percent.
pub const SHARES: [u64; 4] = [50, 75, 90, 100];
/// The count a share's chains saturate at.
pub const SATURATION: u64 = 1 << 40;

/// A function as the walk visits it: its address, and whether it is the
/// once-unfolded call of a terminal recursive function.
type Node = (Address<Image>, bool);

/// One step of a chain.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub function: Address<Image>,
    pub frame: Offset,
    /// Bytes below the root's entry `sp` at the function's entry.
    pub entry: Offset,
    /// The unfolded call of a terminal recursive function.
    pub recursion: bool,
}

/// A chain: its steps from the root, and the deepest point it reaches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chain {
    pub steps: Vec<Step>,
    pub depth: Offset,
}

/// What a chain avoids, and the chain.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Next {
    /// The function the chain avoids, besides the earlier ones.
    pub avoided: Address<Image>,
    /// The largest frames of the previous chain no chain avoids.
    pub unavoidable: Vec<Address<Image>>,
    pub chain: Option<Chain>,
}

/// The chains reaching a share of the bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Share {
    pub percent: u64,
    pub chains: u64,
    /// The count saturated at [`SATURATION`]: at least that many.
    pub saturated: bool,
}

/// A bound's profile, or why its walk does not find the bound again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Profile {
    Read {
        /// The bound read (proven, or `partial + ?`).
        bound: Offset,
        worst: Chain,
        /// The installed trap entries' depth on top of the chain.
        installed: Offset,
        /// Each function's cost: the bound less the bound with its frame
        /// zero.
        costs: Vec<(Address<Image>, Offset)>,
        next: Vec<Next>,
        shares: Vec<Share>,
    },
    /// The profile's worst chain is not the bound's: nothing more is given.
    Differs { bound: Offset, found: Offset },
}

/// A call of a function: the depth in it at the call, and where it goes.
#[derive(Clone, Copy, Debug)]
enum Call {
    Function(Node),
    /// A transfer the bound ends its path at.
    Exit,
}

/// The call graph of one root as its bound's walk follows it.
struct Graph<'a> {
    analysis: &'a Analysis,
    resolutions: &'a Resolutions,
    calls: BTreeMap<Node, Vec<(Offset, Call)>>,
}

/// What a depth is computed under: a function whose frame counts zero, and
/// the functions no chain may enter.
#[derive(Clone, Copy)]
struct Scenario<'s> {
    zero: Option<Address<Image>>,
    avoid: &'s BTreeSet<Address<Image>>,
}

impl Analysis {
    /// The profile of `bound`, read under `resolutions` as it was made.
    ///
    /// # Errors
    ///
    /// The bound's root is no function.
    pub fn profile(&self, bound: &Bound, resolutions: &Resolutions) -> Result<Profile> {
        if !self.functions.contains_key(&bound.root) {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("{:#010x} is not a function start", bound.root),
            ));
        }
        let mut graph = Graph {
            analysis: self,
            resolutions,
            calls: BTreeMap::new(),
        };
        let root = (bound.root, false);
        graph.build(root);
        let installed_entries: Vec<Address<Image>> = resolutions
            .installed_entries()
            .iter()
            .copied()
            .filter(|entry| self.functions.contains_key(entry))
            .collect();
        for &entry in &installed_entries {
            graph.build((entry, false));
        }
        let none = BTreeSet::new();
        let plain = Scenario {
            zero: None,
            avoid: &none,
        };
        let mut installed = Offset::new(0);
        for &entry in &installed_entries {
            installed = sum(installed, graph.deepest((entry, false), plain)?.0)?;
        }
        let total = |graph: &Graph<'_>, scenario| -> Result<Offset> {
            sum(graph.deepest(root, scenario)?.0, installed)
        };
        let found = total(&graph, plain)?;
        let partial = bound.partial;
        if found != partial {
            return Ok(Profile::Differs {
                bound: partial,
                found,
            });
        }
        let worst = graph.chain(root, plain)?;
        let near = graph.near(root, share(found, 100 - NEAR_PERCENT, Rounding::Down)?)?;
        let mut costs: Vec<(Address<Image>, Offset)> = Vec::new();
        for function in near {
            let without = total(
                &graph,
                Scenario {
                    zero: Some(function),
                    avoid: &none,
                },
            )?;
            costs.push((function, found.saturating_sub(without)));
        }
        costs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        costs.truncate(COSTS);
        let mut next = Vec::new();
        let mut avoid = BTreeSet::new();
        let mut previous = worst.clone();
        for _ in 0..2 {
            let mut unavoidable = Vec::new();
            let mut frames: Vec<&Step> = previous
                .steps
                .iter()
                .skip(1)
                .filter(|step| !avoid.contains(&step.function))
                .collect();
            frames.sort_by(|a, b| b.frame.cmp(&a.frame).then(a.function.cmp(&b.function)));
            let mut chosen = None;
            for step in frames {
                let mut trial = avoid.clone();
                trial.insert(step.function);
                let chain = graph.chain(
                    root,
                    Scenario {
                        zero: None,
                        avoid: &trial,
                    },
                )?;
                if chain.steps.len() > 1 {
                    chosen = Some((step.function, trial, chain));
                    break;
                }
                unavoidable.push(step.function);
            }
            let Some((avoided, trial, chain)) = chosen else {
                next.push(Next {
                    avoided: previous
                        .steps
                        .first()
                        .map_or(bound.root, |step| step.function),
                    unavoidable,
                    chain: None,
                });
                break;
            };
            avoid = trial;
            previous = chain.clone();
            next.push(Next {
                avoided,
                unavoidable,
                chain: Some(chain),
            });
        }
        let mut shares = Vec::new();
        for percent in SHARES {
            let threshold = share(found, percent, Rounding::Up)?.saturating_sub(installed);
            let (chains, saturated) = graph.count(root, threshold)?;
            shares.push(Share {
                percent,
                chains,
                saturated,
            });
        }
        Ok(Profile::Read {
            bound: found,
            worst,
            installed,
            costs,
            next,
            shares,
        })
    }
}

impl Graph<'_> {
    /// Every node `node` reaches, with its calls, as the bound's walk
    /// follows them.
    fn build(&mut self, node: Node) {
        let mut work = vec![node];
        while let Some(node) = work.pop() {
            if self.calls.contains_key(&node) {
                continue;
            }
            let calls = self.calls_of(node);
            for &(_, call) in &calls {
                if let Call::Function(next) = call
                    && !self.calls.contains_key(&next)
                {
                    work.push(next);
                }
            }
            self.calls.insert(node, calls);
        }
    }

    /// The calls of `node` the bound's walk follows: its transfers' targets,
    /// a site the analysis left unresolved by the resolutions, an exit
    /// ending its path. What the walk reports unresolved adds nothing.
    fn calls_of(&self, (address, terminal): Node) -> Vec<(Offset, Call)> {
        let Some(facts) = self.analysis.functions.get(&address) else {
            return Vec::new();
        };
        let frame = facts.frame.unwrap_or(Offset::new(0));
        let mut calls = Vec::new();
        for transfer in &facts.transfers {
            let direct_self = transfer.kind == TransferKind::Call
                && transfer.target == Some(address)
                && facts.terminal_recursive_callees;
            if terminal && direct_self {
                continue;
            }
            if !self.analysis.preserves(facts, transfer) {
                continue;
            }
            let targets: Vec<Address<Image>> = match transfer.target {
                Some(target) => vec![target],
                None => {
                    if self.resolutions.refused_site(transfer.site).is_some()
                        || !self.resolutions.refused_facts().is_empty()
                    {
                        continue;
                    }
                    match self.resolutions.get(transfer.site) {
                        Some(resolved) if resolved.resolves() => {
                            resolved.targets.iter().copied().collect()
                        }
                        _ => continue,
                    }
                }
            };
            let at = facts
                .site_depths
                .get(&transfer.site)
                .copied()
                .unwrap_or(frame);
            for target in targets {
                if self.resolutions.is_exit(target) {
                    calls.push((at, Call::Exit));
                } else if self.analysis.functions.contains_key(&target) {
                    calls.push((at, Call::Function((target, direct_self))));
                }
            }
        }
        calls
    }

    /// `node`'s frame under `scenario`.
    fn frame(&self, (address, _): Node, scenario: Scenario<'_>) -> Offset {
        if scenario.zero == Some(address) {
            return Offset::new(0);
        }
        self.analysis
            .functions
            .get(&address)
            .and_then(|facts| facts.frame)
            .unwrap_or(Offset::new(0))
    }

    /// The depth in `node` at a call `at` bytes below its entry.
    fn at(node: Node, at: Offset, scenario: Scenario<'_>) -> Offset {
        if scenario.zero == Some(node.0) {
            Offset::new(0)
        } else {
            at
        }
    }

    /// The deepest bytes below `node`'s entry and the next node of the
    /// path there, as the bound's walk computes them.
    fn deepest(&self, node: Node, scenario: Scenario<'_>) -> Result<(Offset, Option<Node>)> {
        let mut memo = BTreeMap::new();
        let mut stack = Vec::new();
        self.visit(node, scenario, &mut memo, &mut stack)
    }

    fn visit(
        &self,
        node: Node,
        scenario: Scenario<'_>,
        memo: &mut BTreeMap<Node, (Offset, Option<Node>)>,
        stack: &mut Vec<Node>,
    ) -> Result<(Offset, Option<Node>)> {
        let (address, terminal) = node;
        if stack.iter().any(|&(at, _)| at == address)
            && !(terminal && stack.last() == Some(&(address, false)))
        {
            return Ok((Offset::new(0), None));
        }
        if let Some(&known) = memo.get(&node) {
            return Ok(known);
        }
        stack.push(node);
        let mut deepest = (self.frame(node, scenario), None);
        for &(at, call) in self.calls.get(&node).into_iter().flatten() {
            let at = Self::at(node, at, scenario);
            match call {
                Call::Exit => {
                    if at > deepest.0 {
                        deepest = (at, None);
                    }
                }
                Call::Function(next) => {
                    if scenario.avoid.contains(&next.0) {
                        continue;
                    }
                    let below = sum(at, self.visit(next, scenario, memo, stack)?.0)?;
                    if below > deepest.0 {
                        deepest = (below, Some(next));
                    }
                }
            }
        }
        stack.pop();
        memo.insert(node, deepest);
        Ok(deepest)
    }

    /// The worst chain from `node` under `scenario`.
    fn chain(&self, node: Node, scenario: Scenario<'_>) -> Result<Chain> {
        let mut memo = BTreeMap::new();
        let mut stack = Vec::new();
        let depth = self.visit(node, scenario, &mut memo, &mut stack)?.0;
        let mut steps = Vec::new();
        let mut at = Some(node);
        let mut entry = Offset::new(0);
        while let Some(current) = at {
            if steps
                .iter()
                .any(|step: &Step| (step.function, step.recursion) == current)
            {
                break;
            }
            steps.push(Step {
                function: current.0,
                frame: self.frame(current, scenario),
                entry,
                recursion: current.1,
            });
            let next = memo.get(&current).and_then(|&(_, next)| next);
            if let Some(next) = next {
                let site = self
                    .calls
                    .get(&current)
                    .into_iter()
                    .flatten()
                    .filter(|(_, call)| matches!(call, Call::Function(n) if *n == next))
                    .map(|&(at, _)| Self::at(current, at, scenario))
                    .max()
                    .unwrap_or(Offset::new(0));
                entry = sum(entry, site)?;
            }
            at = next;
        }
        Ok(Chain { steps, depth })
    }

    /// The functions of the chains from `root` whose depth reaches
    /// `threshold`.
    fn near(&self, root: Node, threshold: Offset) -> Result<BTreeSet<Address<Image>>> {
        let none = BTreeSet::new();
        let plain = Scenario {
            zero: None,
            avoid: &none,
        };
        let mut memo = BTreeMap::new();
        let mut stack = Vec::new();
        self.visit(root, plain, &mut memo, &mut stack)?;
        // The greatest entry depth of each node over the paths from the
        // root: a node is near when that and its own deepest reach the
        // threshold.
        let mut entries: BTreeMap<Node, Offset> = BTreeMap::new();
        let mut work = vec![(root, Offset::new(0), Vec::<Node>::new())];
        let mut near = BTreeSet::new();
        while let Some((node, entry, path)) = work.pop() {
            if path.contains(&node) {
                continue;
            }
            if entries.get(&node).is_some_and(|&known| known >= entry) {
                continue;
            }
            entries.insert(node, entry);
            let below = memo.get(&node).map_or(Offset::new(0), |&(depth, _)| depth);
            if sum(entry, below)? < threshold {
                continue;
            }
            near.insert(node.0);
            let mut path = path;
            path.push(node);
            for &(at, call) in self.calls.get(&node).into_iter().flatten() {
                if let Call::Function(next) = call {
                    work.push((next, sum(entry, at)?, path.clone()));
                }
            }
        }
        Ok(near)
    }

    /// The root-to-leaf chains from `root` whose deepest point reaches
    /// `threshold`, saturating at [`SATURATION`].
    fn count(&self, root: Node, threshold: Offset) -> Result<(u64, bool)> {
        let none = BTreeSet::new();
        let plain = Scenario {
            zero: None,
            avoid: &none,
        };
        let mut deepest = BTreeMap::new();
        let mut stack = Vec::new();
        self.visit(root, plain, &mut deepest, &mut stack)?;
        let mut all = BTreeMap::new();
        let mut memo = BTreeMap::new();
        let count = self.count_from(
            root,
            threshold,
            &deepest,
            &mut all,
            &mut memo,
            &mut Vec::new(),
        );
        Ok((count, count >= SATURATION))
    }

    /// The chains from `node` whose deepest point lies `need` or more below
    /// its entry.
    fn count_from(
        &self,
        node: Node,
        need: Offset,
        deepest: &BTreeMap<Node, (Offset, Option<Node>)>,
        all: &mut BTreeMap<Node, u64>,
        memo: &mut BTreeMap<(Node, Offset), u64>,
        stack: &mut Vec<Node>,
    ) -> u64 {
        if stack.contains(&node) || deepest.get(&node).is_none_or(|&(depth, _)| depth < need) {
            return 0;
        }
        if self.frame(
            node,
            Scenario {
                zero: None,
                avoid: &BTreeSet::new(),
            },
        ) >= need
        {
            return self.all_from(node, all, stack);
        }
        if let Some(&known) = memo.get(&(node, need)) {
            return known;
        }
        stack.push(node);
        let mut count = 0_u64;
        for &(at, call) in self.calls.get(&node).into_iter().flatten() {
            let found = match call {
                Call::Exit => u64::from(at >= need),
                Call::Function(next) => {
                    self.count_from(next, need.saturating_sub(at), deepest, all, memo, stack)
                }
            };
            count = count.saturating_add(found).min(SATURATION);
        }
        stack.pop();
        memo.insert((node, need), count);
        count
    }

    /// Every chain from `node`: one where it calls nothing, else its calls'
    /// chains.
    fn all_from(&self, node: Node, all: &mut BTreeMap<Node, u64>, stack: &mut Vec<Node>) -> u64 {
        if stack.contains(&node) {
            return 0;
        }
        if let Some(&known) = all.get(&node) {
            return known;
        }
        stack.push(node);
        let calls = self.calls.get(&node).map_or(&[][..], Vec::as_slice);
        let mut count = u64::from(calls.is_empty());
        for &(_, call) in calls {
            let found = match call {
                Call::Exit => 1,
                Call::Function(next) => self.all_from(next, all, stack),
            };
            count = count.saturating_add(found).min(SATURATION);
        }
        stack.pop();
        all.insert(node, count);
        count
    }
}

/// `a` and `b` bytes deep together.
///
/// # Errors
///
/// The sum passes 32 bits: no chain of an RV32 stack is that deep.
fn sum(a: Offset, b: Offset) -> Result<Offset> {
    a.checked_add(b).ok_or_else(|| {
        Error::new(
            ErrorCode::Integrity,
            "a chain deeper than the 32-bit address space",
        )
    })
}

/// Which way a share of a depth rounds.
#[derive(Clone, Copy)]
enum Rounding {
    Down,
    Up,
}

/// `percent` of `depth`, rounded.
///
/// # Errors
///
/// None for a percent of at most 100: the share is no larger than `depth`.
fn share(depth: Offset, percent: u64, rounding: Rounding) -> Result<Offset> {
    let bytes = u64::from(depth.get()).saturating_mul(percent);
    let share = match rounding {
        Rounding::Down => bytes / 100,
        Rounding::Up => bytes.div_ceil(100),
    };
    Offset::of_field("a share of the bound", share)
        .map_err(|wider| Error::new(ErrorCode::Integrity, wider.to_string()))
}

#[cfg(test)]
mod tests;
