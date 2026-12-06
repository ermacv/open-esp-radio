//! Function correspondence between two revisions or builds.
//!
//! Evidence is applied from strongest to weakest, and each step only pairs
//! functions that are still unpaired on both sides:
//!
//! 1. the same symbol name, unique in both revisions; then the same symbol
//!    name in the same archive member, the two unique together among all
//!    the functions of each side; with [`Names::SymbolsThenDemangled`], then
//!    the same demangled name (without crate disambiguators or legacy
//!    hashes), unique among all the functions of both. Both functions are
//!    still unpaired: a key some other function shares pairs nothing, even
//!    once that one is paired;
//! 2. the same normalized body, unique among the unpaired functions;
//! 3. the call graph: paired callers vote for the callees at corresponding
//!    call positions, until no vote changes. Call lists of equal length
//!    correspond position by position; lists of different length are aligned
//!    on their already corresponding callees, and only the positions inside
//!    equally long gaps between those anchors correspond. A voted pair must
//!    still share a minimum part of its body;
//! 4. body similarity, accepted only as a mutual best: either above the
//!    similarity minimum with a required margin over the second candidate, or
//!    above a lower dominance floor while at least a fixed multiple of the
//!    second candidate in both directions. A score its runner up equals in
//!    either direction is a tie and pairs nothing, whatever the margin and
//!    the ratio. Each left function is compared with its prefiltered
//!    candidates only: the comparable unpaired right functions (sizes
//!    within twice and sixteen bytes) whose shingles best overlap its own,
//!    six of them and every further one whose overlap equals the sixth's.
//!    A function under four instructions has no shingle and overlaps every
//!    other equally, at nothing;
//! 5. the neighbourhood: the functions a paired caller's counterpart calls,
//!    and the callers of a paired callee's counterpart, are where an unpaired
//!    function is expected. Each such relation supports a candidate; the
//!    candidate with the most support, then the most similar body, is
//!    accepted only as a unique and mutual best above a similarity floor:
//!    a rival of equal support and similarity is a tie whatever the margin.
//!
//! Steps 2 to 5 repeat until none pairs another function: every accepted
//! pair leaves the candidate pools, so a later pass can find a function's
//! counterpart once a closer rival has been paired elsewhere.
//!
//! Ambiguity is never resolved by choice or by place: an unpaired function
//! stays unpaired, and the correspondence names its candidates (functions
//! of the other side, never a free place), every unpaired function of the
//! other side that shares its name, its demangled name where `names` pairs
//! by it, or its body, or whose body reaches the lowest similarity a
//! similarity step accepts.
//! Candidates are not prefiltered: every unpaired pair of bodies is
//! compared, whatever their sizes, unless the tokens they have in common
//! already bound their similarity below that floor.
//!
//! A function of no bytes has no body: it pairs by its name or the call
//! graph alone, and no body makes it another's candidate. An unnamed
//! function has no name: it pairs by its body alone, and no name makes it
//! another's candidate.
//!
//! Every step asks the caller's `charge` for its work before it does it,
//! and for the bytes of each candidate set and of the answers before they
//! grow; the caller may stop the correspondence with its own error.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::fingerprint::{Function, similarity_ppm};

/// A function with its four-instruction shingles.
type Shingled<'a, T> = (Node<'a, T>, Vec<u64>);

/// Candidates kept after the shingle prefilter.
const PREFILTER_CANDIDATES: usize = 6;

/// What a step asks of the caller before it spends it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cost {
    /// Work: that many units.
    Units(u64),
    /// Memory: that many more bytes held from here to the correspondence's
    /// end, asked before the structure that holds them grows.
    Bytes(u64),
}

/// The caller's account of the correspondence: every cost is asked of it
/// before it is spent, and its error stops the correspondence.
pub type Charge<'c, E> = dyn FnMut(Cost) -> Result<(), E> + 'c;

/// The overhead of one entry of a table, beside what it holds: an estimate
/// of an ordered or hashed table's node or slot.
const TABLE_ENTRY: u64 = 48;

/// How a pair was established.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind", deny_unknown_fields)]
pub enum Evidence {
    SameName,
    /// The same symbol name in the same archive member, the pair unique
    /// among all the functions of each side.
    SameMemberName,
    /// The same demangled name, unique among all the functions of each side.
    SameDemangledName,
    ExactBody,
    CallGraph,
    Similar {
        ppm: u32,
    },
    /// A mutual best below the similarity minimum that dominates its runner
    /// up in both directions.
    Dominant {
        ppm: u32,
        runner_up_ppm: u32,
    },
    /// The unique mutual best among the functions paired callers and callees
    /// expect, with the number of supporting relations.
    Neighbourhood {
        support: usize,
        ppm: u32,
    },
}

/// Which names pair functions in the first step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Names {
    /// The symbol name alone.
    Symbols,
    /// The symbol name, then the demangled name: builds whose symbol hashes
    /// change between them.
    SymbolsThenDemangled,
}

/// What the correspondence needs of a function of a side: its fingerprint.
/// A reader passes its own records, and every answer refers to them.
pub trait Fingerprinted {
    fn fingerprint(&self) -> &Function;
}

impl Fingerprinted for Function {
    fn fingerprint(&self) -> &Function {
        self
    }
}

/// A function of one side, as only the correspondence issues it: the
/// reader's record and its place among its side's functions.
#[derive(Debug)]
pub struct Member<'a, T> {
    place: usize,
    function: &'a T,
}

impl<T> Clone for Member<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Member<'_, T> {}

impl<'a, T> Member<'a, T> {
    /// Its place among its side's functions.
    pub fn place(&self) -> usize {
        self.place
    }

    /// The reader's record of it.
    pub fn function(&self) -> &'a T {
        self.function
    }
}

/// The counterpart of a paired function, and how the pair was established.
#[derive(Debug)]
pub struct Paired<'a, T> {
    pub counterpart: Member<'a, T>,
    pub evidence: Evidence,
    /// Whether the normalized bodies are identical.
    pub identical: bool,
    /// Body similarity in parts per million; one million when identical.
    pub similarity_ppm: u32,
}

/// What the correspondence answers of one function.
#[derive(Debug)]
pub enum Outcome<'a, T> {
    Paired(Paired<'a, T>),
    /// No pair holds it. Its candidates: every unpaired function of the
    /// other side that shares its name, its demangled name where the
    /// correspondence pairs by it, or its body, or whose body reaches the
    /// lowest similarity a similarity step accepts, by place. None where
    /// no unpaired function of the other side is one.
    Unpaired {
        candidates: Vec<Member<'a, T>>,
    },
}

/// One function of a side with what the correspondence answers of it.
#[derive(Debug)]
pub struct Answer<'a, T> {
    pub function: Member<'a, T>,
    pub outcome: Outcome<'a, T>,
}

/// The answer for every function of each side, in the order of its side:
/// made by [`correlate`] alone, so no function lacks one.
#[derive(Debug)]
pub struct Correspondence<'a, T> {
    left: Vec<Answer<'a, T>>,
    right: Vec<Answer<'a, T>>,
}

impl<'a, T> Correspondence<'a, T> {
    /// The answer for every left function, by place.
    pub fn left(&self) -> &[Answer<'a, T>] {
        &self.left
    }

    /// The answer for every right function, by place.
    pub fn right(&self) -> &[Answer<'a, T>] {
        &self.right
    }
}

/// Similarity acceptance policy.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// Minimum similarity in parts per million.
    pub minimum_ppm: u32,
    /// Minimum lead over the next candidate in parts per million.
    pub margin_ppm: u32,
    /// Minimum body similarity of a call-graph pair in parts per million.
    pub call_graph_minimum_ppm: u32,
    /// Minimum similarity of a dominant pair in parts per million.
    pub dominant_minimum_ppm: u32,
    /// How many times a dominant pair must exceed its runner up.
    pub dominance_ratio: u32,
    /// Minimum similarity of a neighbourhood pair in parts per million.
    pub neighbourhood_minimum_ppm: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            minimum_ppm: 850_000,
            margin_ppm: 50_000,
            call_graph_minimum_ppm: 500_000,
            dominant_minimum_ppm: 500_000,
            dominance_ratio: 2,
            neighbourhood_minimum_ppm: 600_000,
        }
    }
}

/// Pair the functions of `left` and `right`, charging the work to `charge`.
pub fn correlate<'a, E, T: Fingerprinted>(
    left: &'a [T],
    right: &'a [T],
    names: Names,
    policy: Policy,
    charge: &mut Charge<'_, E>,
) -> Result<Correspondence<'a, T>, E> {
    spend(charge, units(left.len()).saturating_add(units(right.len())))?;
    let mut state = State::new(left, right);
    state.pair_same_names(charge)?;
    state.pair_same_member_names(charge)?;
    match names {
        Names::Symbols => {}
        Names::SymbolsThenDemangled => state.pair_same_demangled_names(charge)?,
    }
    loop {
        let paired = state.pairs.len();
        state.pair_exact_bodies(charge)?;
        state.pair_call_graph(policy, charge)?;
        state.pair_similar(policy, charge)?;
        state.pair_call_graph(policy, charge)?;
        state.pair_neighbourhood(policy, charge)?;
        if state.pairs.len() == paired {
            break;
        }
    }
    state.answers(names, policy, charge)
}

/// Charge `units` of work.
fn spend<E>(charge: &mut Charge<'_, E>, units: u64) -> Result<(), E> {
    charge(Cost::Units(units))
}

/// Admit `count` more items of `each` bytes.
fn admit<E>(charge: &mut Charge<'_, E>, count: usize, each: u64) -> Result<(), E> {
    charge(Cost::Bytes(units(count).saturating_mul(each)))
}

/// The bytes of an entry of a table that holds `T`.
fn entry<T>() -> u64 {
    units(size_of::<T>()).saturating_add(TABLE_ENTRY)
}

/// Add `node` to a candidate set, its bytes admitted first.
fn list<'a, E, T>(
    set: &mut BTreeSet<Node<'a, T>>,
    node: Node<'a, T>,
    charge: &mut Charge<'_, E>,
) -> Result<(), E> {
    if !set.contains(&node) {
        admit(charge, 1, entry::<Node<'a, T>>())?;
        set.insert(node);
    }
    Ok(())
}

/// A count as work units.
fn units(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// The work of one body comparison: every token of one against every
/// token of the other, as [`similarity_ppm`] scans them.
fn comparison(left: &Function, right: &Function) -> u64 {
    units(left.tokens.len()).saturating_mul(units(right.tokens.len()))
}

/// The work of reading both token sequences once.
fn reading(left: &Function, right: &Function) -> u64 {
    units(left.tokens.len()).saturating_add(units(right.tokens.len()))
}

/// A function of one revision with its place among the revision's
/// functions. The two come from the revision's own enumeration and stay
/// together; a node is told from the others of its revision, and ordered
/// among them, by its place.
struct Node<'a, T> {
    place: usize,
    item: &'a T,
}

impl<T> Clone for Node<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Node<'_, T> {}

impl<'a, T: Fingerprinted> Node<'a, T> {
    fn function(self) -> &'a Function {
        self.item.fingerprint()
    }

    fn member(self) -> Member<'a, T> {
        Member {
            place: self.place,
            function: self.item,
        }
    }
}

impl<T> PartialEq for Node<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        self.place == other.place
    }
}

impl<T> Eq for Node<'_, T> {}

impl<T> PartialOrd for Node<'_, T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Node<'_, T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.place.cmp(&other.place)
    }
}

/// Whether a node has a name to pair by: an unnamed function has none.
fn named<T: Fingerprinted>(node: &Node<'_, T>) -> bool {
    !node.function().name.is_empty()
}

/// Whether a node has a body to compare: bytes of code.
fn bodied<T: Fingerprinted>(node: &Node<'_, T>) -> bool {
    node.function().size != 0
}

/// Every function of `functions` as a node.
fn nodes<T>(functions: &[T]) -> impl Iterator<Item = Node<'_, T>> {
    functions
        .iter()
        .enumerate()
        .map(|(place, item)| Node { place, item })
}

/// What a left function is paired with, and how.
struct Found<'a, T> {
    right: Node<'a, T>,
    evidence: Evidence,
    identical: bool,
    similarity_ppm: u32,
}

struct State<'a, T> {
    left: &'a [T],
    right: &'a [T],
    left_names: BTreeMap<&'a str, Node<'a, T>>,
    right_names: BTreeMap<&'a str, Node<'a, T>>,
    /// The pair of every paired left function.
    pairs: BTreeMap<Node<'a, T>, Found<'a, T>>,
    right_paired: BTreeSet<Node<'a, T>>,
}

impl<'a, T: Fingerprinted> State<'a, T> {
    fn new(left: &'a [T], right: &'a [T]) -> Self {
        Self {
            left,
            right,
            left_names: unique_names(left),
            right_names: unique_names(right),
            pairs: BTreeMap::new(),
            right_paired: BTreeSet::new(),
        }
    }

    fn insert<E>(
        &mut self,
        left: Node<'a, T>,
        right: Node<'a, T>,
        evidence: Evidence,
        charge: &mut Charge<'_, E>,
    ) -> Result<(), E> {
        let identical = left.function().code == right.function().code;
        let similarity_ppm = match evidence {
            Evidence::Similar { ppm }
            | Evidence::Dominant { ppm, .. }
            | Evidence::Neighbourhood { ppm, .. } => ppm,
            _ if identical => 1_000_000,
            _ => {
                spend(charge, comparison(left.function(), right.function()))?;
                similarity_ppm(&left.function().tokens, &right.function().tokens)
            }
        };
        self.pairs.insert(
            left,
            Found {
                right,
                evidence,
                identical,
                similarity_ppm,
            },
        );
        self.right_paired.insert(right);
        Ok(())
    }

    fn unpaired_left(&self) -> impl Iterator<Item = Node<'a, T>> + '_ {
        nodes(self.left).filter(|node| !self.pairs.contains_key(node))
    }

    fn unpaired_right(&self) -> impl Iterator<Item = Node<'a, T>> + '_ {
        nodes(self.right).filter(|node| !self.right_paired.contains(node))
    }

    fn pair_same_names<E>(&mut self, charge: &mut Charge<'_, E>) -> Result<(), E> {
        let matches: Vec<(Node<'a, T>, Node<'a, T>)> = self
            .left_names
            .iter()
            .filter_map(|(name, left)| self.right_names.get(name).map(|right| (*left, *right)))
            .collect();
        for (left, right) in matches {
            self.insert(left, right, Evidence::SameName, charge)?;
        }
        Ok(())
    }

    /// Pair the unpaired functions whose symbol name and archive member
    /// together are unique among all the functions of each side: the
    /// statics of one name that several members define, each by its own
    /// member.
    fn pair_same_member_names<E>(&mut self, charge: &mut Charge<'_, E>) -> Result<(), E> {
        let unique = |side: &'a [T]| {
            let mut seen: BTreeMap<(&'a str, &'a str), Option<Node<'a, T>>> = BTreeMap::new();
            for node in nodes(side).filter(named) {
                let function = node.function();
                seen.entry((function.member.as_str(), function.name.as_str()))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(node));
            }
            seen.into_iter()
                .filter_map(|(key, node)| node.map(|node| (key, node)))
                .collect::<BTreeMap<(&'a str, &'a str), Node<'a, T>>>()
        };
        spend(
            charge,
            units(self.left.len()).saturating_add(units(self.right.len())),
        )?;
        let rights = unique(self.right);
        let matches: Vec<(Node<'a, T>, Node<'a, T>)> = unique(self.left)
            .iter()
            .filter_map(|(key, left)| rights.get(key).map(|right| (*left, *right)))
            .filter(|(left, right)| {
                !self.pairs.contains_key(left) && !self.right_paired.contains(right)
            })
            .collect();
        for (left, right) in matches {
            self.insert(left, right, Evidence::SameMemberName, charge)?;
        }
        Ok(())
    }

    /// Pair the unpaired functions whose demangled name is unique among all
    /// the functions of both sides: no function is paired because its
    /// namesakes were paired before it.
    fn pair_same_demangled_names<E>(&mut self, charge: &mut Charge<'_, E>) -> Result<(), E> {
        let unique = |nodes: Vec<Node<'a, T>>| {
            let mut seen: BTreeMap<String, Option<Node<'a, T>>> = BTreeMap::new();
            for node in nodes {
                seen.entry(oer_tools_analysis_elf::demangle(&node.function().name))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(node));
            }
            seen.into_iter()
                .filter_map(|(name, node)| node.map(|node| (name, node)))
                .collect::<BTreeMap<String, Node<'a, T>>>()
        };
        let lefts: Vec<Node<'a, T>> = nodes(self.left).filter(named).collect();
        let rights: Vec<Node<'a, T>> = nodes(self.right).filter(named).collect();
        spend(
            charge,
            units(lefts.len()).saturating_add(units(rights.len())),
        )?;
        let rights = unique(rights);
        let matches: Vec<(Node<'a, T>, Node<'a, T>)> = unique(lefts)
            .iter()
            .filter_map(|(name, left)| rights.get(name).map(|right| (*left, *right)))
            .filter(|(left, right)| {
                !self.pairs.contains_key(left) && !self.right_paired.contains(right)
            })
            .collect();
        for (left, right) in matches {
            self.insert(left, right, Evidence::SameDemangledName, charge)?;
        }
        Ok(())
    }

    fn pair_exact_bodies<E>(&mut self, charge: &mut Charge<'_, E>) -> Result<(), E> {
        let mut left_bodies: BTreeMap<&str, Vec<Node<'a, T>>> = BTreeMap::new();
        for node in self.unpaired_left().filter(bodied) {
            left_bodies
                .entry(node.function().code.as_str())
                .or_default()
                .push(node);
        }
        let mut right_bodies: BTreeMap<&str, Vec<Node<'a, T>>> = BTreeMap::new();
        for node in self.unpaired_right().filter(bodied) {
            right_bodies
                .entry(node.function().code.as_str())
                .or_default()
                .push(node);
        }
        spend(
            charge,
            units(left_bodies.len()).saturating_add(units(right_bodies.len())),
        )?;
        for (fingerprint, lefts) in left_bodies {
            if let (&[left], Some(&[right])) = (
                lefts.as_slice(),
                right_bodies.get(fingerprint).map(Vec::as_slice),
            ) {
                self.insert(left, right, Evidence::ExactBody, charge)?;
            }
        }
        Ok(())
    }

    fn pair_call_graph<E>(&mut self, policy: Policy, charge: &mut Charge<'_, E>) -> Result<(), E> {
        // Rejected pairs are not voted for again.
        let mut rejected: BTreeSet<(Node<'a, T>, Node<'a, T>)> = BTreeSet::new();
        loop {
            let mut votes: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
            let mut voters: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
            for (caller, found) in &self.pairs {
                let (left_calls, right_calls) =
                    (&caller.function().calls, &found.right.function().calls);
                // The alignment compares every left call with every right one.
                spend(
                    charge,
                    units(left_calls.len())
                        .saturating_mul(units(right_calls.len()))
                        .saturating_add(1),
                )?;
                for (left_callee, right_callee) in self.corresponding_calls(left_calls, right_calls)
                {
                    let (Some(&left), Some(&right)) = (
                        self.left_names.get(left_callee),
                        self.right_names.get(right_callee),
                    ) else {
                        continue;
                    };
                    if self.pairs.contains_key(&left)
                        || self.right_paired.contains(&right)
                        || rejected.contains(&(left, right))
                    {
                        continue;
                    }
                    votes.entry(left).or_default().insert(right);
                    voters.entry(right).or_default().insert(left);
                }
            }
            // A vote stands where its left function has no other candidate
            // and its right function no other voter.
            let sole_candidates: BTreeSet<(Node<'a, T>, Node<'a, T>)> = votes
                .iter()
                .filter_map(|(left, rights)| Some((*left, single(rights)?)))
                .collect();
            let accepted: Vec<(Node<'a, T>, Node<'a, T>)> = voters
                .iter()
                .filter_map(|(right, lefts)| Some((single(lefts)?, *right)))
                .filter(|vote| sole_candidates.contains(vote))
                .collect();
            let mut progressed = false;
            for (left, right) in accepted {
                spend(charge, comparison(left.function(), right.function()))?;
                let score = similarity_ppm(&left.function().tokens, &right.function().tokens);
                if score < policy.call_graph_minimum_ppm {
                    rejected.insert((left, right));
                } else {
                    self.insert(left, right, Evidence::CallGraph, charge)?;
                }
                progressed = true;
            }
            if !progressed {
                return Ok(());
            }
        }
    }

    /// Whether two callees already correspond: the same name, or a pair.
    fn anchored(&self, left: &str, right: &str) -> bool {
        left == right
            || self
                .left_names
                .get(left)
                .and_then(|node| self.pairs.get(node))
                .is_some_and(|found| self.right_names.get(right) == Some(&found.right))
    }

    /// The callees that correspond between two call lists: those at every
    /// position of equally long lists, otherwise those inside equally long
    /// gaps between the anchors of a longest common subsequence of
    /// corresponding callees.
    fn corresponding_calls<'c>(
        &self,
        left: &'c [String],
        right: &'c [String],
    ) -> Vec<(&'c str, &'c str)> {
        let callees = |(left, right): (&'c String, &'c String)| (left.as_str(), right.as_str());
        if left.len() == right.len() {
            return left.iter().zip(right).map(callees).collect();
        }
        let mut corresponding = Vec::new();
        let (mut lefts, mut rights) = (left.iter().enumerate(), right.iter().enumerate());
        // Each anchor ends a gap, and the lists' ends close the last one.
        let anchors = anchors(left, right, |left, right| self.anchored(left, right));
        let ends = anchors
            .iter()
            .map(|(left, right)| (Some(*left), Some(*right)))
            .chain([(None, None)]);
        for (left_end, right_end) in ends {
            // The callees up to the anchor, which is passed with them.
            let left_gap: Vec<&String> = lefts
                .by_ref()
                .take_while(|(place, _)| Some(*place) != left_end)
                .map(|(_, callee)| callee)
                .collect();
            let right_gap: Vec<&String> = rights
                .by_ref()
                .take_while(|(place, _)| Some(*place) != right_end)
                .map(|(_, callee)| callee)
                .collect();
            if left_gap.len() == right_gap.len() {
                corresponding.extend(left_gap.into_iter().zip(right_gap).map(callees));
            }
        }
        corresponding
    }

    fn pair_neighbourhood<E>(
        &mut self,
        policy: Policy,
        charge: &mut Charge<'_, E>,
    ) -> Result<(), E> {
        let calls = |functions: &[T]| {
            functions
                .iter()
                .map(|function| units(function.fingerprint().calls.len()))
                .fold(0, u64::saturating_add)
        };
        spend(charge, calls(self.left).saturating_add(calls(self.right)))?;
        let left_calls = Calls::new(self.left, &self.left_names);
        let right_calls = Calls::new(self.right, &self.right_names);
        let left_to_right: BTreeMap<Node<'a, T>, Node<'a, T>> = self
            .pairs
            .iter()
            .map(|(left, found)| (*left, found.right))
            .collect();
        let right_to_left: BTreeMap<Node<'a, T>, Node<'a, T>> = self
            .pairs
            .iter()
            .map(|(left, found)| (found.right, *left))
            .collect();
        let left_paired: BTreeSet<Node<'a, T>> = self.pairs.keys().copied().collect();
        let mut accepted: Vec<(Node<'a, T>, Node<'a, T>, Evidence)> = Vec::new();
        let lefts: Vec<Node<'a, T>> = self.unpaired_left().collect();
        for left in lefts {
            let candidates = expected(
                left,
                &left_calls,
                &right_calls,
                &left_to_right,
                &self.right_paired,
            );
            let Some((right, support, ppm)) = best_expected(left, candidates, policy, charge)?
            else {
                continue;
            };
            let candidates = expected(
                right,
                &right_calls,
                &left_calls,
                &right_to_left,
                &left_paired,
            );
            let Some((back, _, _)) = best_expected(right, candidates, policy, charge)? else {
                continue;
            };
            if back == left {
                accepted.push((left, right, Evidence::Neighbourhood { support, ppm }));
            }
        }
        for (left, right, evidence) in accepted {
            self.insert(left, right, evidence, charge)?;
        }
        Ok(())
    }

    /// The comparable unpaired right functions whose shingles best overlap
    /// `left`'s, the best first: [`PREFILTER_CANDIDATES`] of them, and
    /// every further one whose overlap equals the last one's, so that no
    /// place decides which of equal overlaps is compared.
    fn prefiltered<E>(
        left: Node<'a, T>,
        rights: &[Shingled<'a, T>],
        charge: &mut Charge<'_, E>,
    ) -> Result<Vec<Node<'a, T>>, E> {
        let shingles = left.function().shingles();
        spend(charge, units(left.function().tokens.len()))?;
        let mut candidates: Vec<(u64, Node<'a, T>)> = Vec::new();
        for (right, other) in rights {
            if !comparable(left.function().size, right.function().size) {
                continue;
            }
            spend(
                charge,
                units(shingles.len()).saturating_add(units(other.len())),
            )?;
            candidates.push((jaccard_ppm(&shingles, other), *right));
        }
        candidates.sort_by(|a, b| b.cmp(a));
        if let Some(&(boundary, _)) = candidates.get(PREFILTER_CANDIDATES - 1) {
            candidates.retain(|(overlap, _)| *overlap >= boundary);
        }
        Ok(candidates.into_iter().map(|(_, right)| right).collect())
    }

    /// Every unpaired right function with its shingles.
    fn right_shingles<E>(&self, charge: &mut Charge<'_, E>) -> Result<Vec<Shingled<'a, T>>, E> {
        let mut rights = Vec::new();
        for node in self.unpaired_right().filter(bodied) {
            spend(charge, units(node.function().tokens.len()))?;
            rights.push((node, node.function().shingles()));
        }
        Ok(rights)
    }

    fn pair_similar<E>(&mut self, policy: Policy, charge: &mut Charge<'_, E>) -> Result<(), E> {
        let rights = self.right_shingles(charge)?;
        // Best and second-best score per function, in both directions.
        let mut best_right: BTreeMap<Node<'a, T>, (Node<'a, T>, u32, u32)> = BTreeMap::new();
        let mut best_left: BTreeMap<Node<'a, T>, (Node<'a, T>, u32, u32)> = BTreeMap::new();
        let lefts: Vec<Node<'a, T>> = self.unpaired_left().filter(bodied).collect();
        for left in lefts {
            for right in Self::prefiltered(left, &rights, charge)? {
                spend(charge, comparison(left.function(), right.function()))?;
                let score = similarity_ppm(&left.function().tokens, &right.function().tokens);
                record(&mut best_right, left, right, score);
                record(&mut best_left, right, left, score);
            }
        }
        let accepted: Vec<(Node<'a, T>, Node<'a, T>, Evidence)> = best_right
            .iter()
            .filter_map(|(left, (right, score, second))| {
                let (back, _, back_second) = best_left.get(right)?;
                if *back != *left {
                    return None;
                }
                // A score its runner up equals is a tie, whatever the margin
                // and the ratio: it pairs nothing.
                if *score <= *second || *score <= *back_second {
                    return None;
                }
                let lead = |second: u32| score.saturating_sub(second) >= policy.margin_ppm;
                // The score is at least the ratio times the runner up's:
                // asked of the score's share, which a ratio of nothing does
                // not have, and which every score then meets.
                let dominates = |second: u32| {
                    score
                        .checked_div(policy.dominance_ratio)
                        .is_none_or(|share| share >= second)
                };
                if *score >= policy.minimum_ppm && lead(*second) && lead(*back_second) {
                    Some((*left, *right, Evidence::Similar { ppm: *score }))
                } else if *score >= policy.dominant_minimum_ppm
                    && dominates(*second)
                    && dominates(*back_second)
                {
                    let runner_up_ppm = (*second).max(*back_second);
                    Some((
                        *left,
                        *right,
                        Evidence::Dominant {
                            ppm: *score,
                            runner_up_ppm,
                        },
                    ))
                } else {
                    None
                }
            })
            .collect();
        for (left, right, evidence) in accepted {
            self.insert(left, right, evidence, charge)?;
        }
        Ok(())
    }

    /// The answer for every function of each side: its pair, or its
    /// candidates, every
    /// unpaired function of the other side that shares its symbol name, its
    /// demangled name where `names` pairs by it, or its body, or whose body
    /// reaches the lowest similarity a similarity step accepts (the smaller
    /// of the minimum and the dominance floor). Every unpaired pair of
    /// bodies is compared, unless the tokens they have in common bound
    /// their similarity below that floor.
    fn answers<E>(
        &self,
        names: Names,
        policy: Policy,
        charge: &mut Charge<'_, E>,
    ) -> Result<Correspondence<'a, T>, E> {
        let lefts: Vec<Node<'a, T>> = self.unpaired_left().collect();
        let rights: Vec<Node<'a, T>> = self.unpaired_right().collect();
        spend(
            charge,
            units(lefts.len()).saturating_add(units(rights.len())),
        )?;
        // The keys a candidate may share: the name, the demangled name, the
        // body.
        let keys = |node: Node<'a, T>| {
            let mut keys = Vec::new();
            if named(&node) {
                keys.push((0_u8, node.function().name.clone()));
            }
            if bodied(&node) {
                keys.push((2, node.function().code.clone()));
            }
            if named(&node) && names == Names::SymbolsThenDemangled {
                keys.push((1, oer_tools_analysis_elf::demangle(&node.function().name)));
            }
            keys
        };
        let mut by_key: BTreeMap<(u8, String), Vec<Node<'a, T>>> = BTreeMap::new();
        for right in &rights {
            for key in keys(*right) {
                by_key.entry(key).or_default().push(*right);
            }
        }
        let mut candidates: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
        let mut back: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
        let floor = policy.minimum_ppm.min(policy.dominant_minimum_ppm);
        spend(
            charge,
            rights
                .iter()
                .map(|node| units(node.function().tokens.len()))
                .fold(0, u64::saturating_add),
        )?;
        let bodies: Vec<(Node<'a, T>, Tokens)> = rights
            .iter()
            .filter(|node| bodied(node))
            .map(|node| (*node, Tokens::of(node.function())))
            .collect();
        for left in &lefts {
            admit(charge, 1, entry::<(Node<'a, T>, BTreeSet<Node<'a, T>>)>())?;
            let mut found: BTreeSet<Node<'a, T>> = BTreeSet::new();
            for key in keys(*left) {
                for right in by_key.get(&key).into_iter().flatten() {
                    list(&mut found, *right, charge)?;
                }
            }
            if bodied(left) {
                let tokens = Tokens::of(left.function());
                spend(charge, units(left.function().tokens.len()))?;
                for (right, other) in &bodies {
                    spend(charge, reading(left.function(), right.function()))?;
                    if !tokens.may_reach(other, floor) {
                        continue;
                    }
                    spend(charge, comparison(left.function(), right.function()))?;
                    if similarity_ppm(&left.function().tokens, &right.function().tokens) >= floor {
                        list(&mut found, *right, charge)?;
                    }
                }
            }
            for right in &found {
                if !back.contains_key(right) {
                    admit(charge, 1, entry::<(Node<'a, T>, BTreeSet<Node<'a, T>>)>())?;
                }
                list(back.entry(*right).or_default(), *left, charge)?;
            }
            candidates.insert(*left, found);
        }
        // The answers: both sides' lists, every pair in both directions,
        // and every candidate as a member.
        let listed = |sets: &BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>>| {
            sets.values()
                .map(BTreeSet::len)
                .fold(0, usize::saturating_add)
        };
        admit(
            charge,
            self.left.len().saturating_add(self.right.len()),
            units(size_of::<Answer<'a, T>>()),
        )?;
        admit(
            charge,
            self.pairs.len().saturating_mul(2),
            entry::<(Node<'a, T>, (Node<'a, T>, &Found<'a, T>))>(),
        )?;
        admit(
            charge,
            listed(&candidates).saturating_add(listed(&back)),
            units(size_of::<Member<'a, T>>()),
        )?;
        // The answer of every function of a side, from its pair or from
        // the candidates the listing above found for it.
        let answered =
            |side: &'a [T],
             paired: &BTreeMap<Node<'a, T>, (Node<'a, T>, &Found<'a, T>)>,
             listed: &mut BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>>| {
                nodes(side)
                    .map(|node| Answer {
                        function: node.member(),
                        outcome: match paired.get(&node) {
                            Some((counterpart, found)) => Outcome::Paired(Paired {
                                counterpart: counterpart.member(),
                                evidence: found.evidence,
                                identical: found.identical,
                                similarity_ppm: found.similarity_ppm,
                            }),
                            None => Outcome::Unpaired {
                                candidates: listed
                                    .remove(&node)
                                    .into_iter()
                                    .flatten()
                                    .map(Node::member)
                                    .collect(),
                            },
                        },
                    })
                    .collect()
            };
        let left_pairs: BTreeMap<Node<'a, T>, (Node<'a, T>, &Found<'a, T>)> = self
            .pairs
            .iter()
            .map(|(left, found)| (*left, (found.right, found)))
            .collect();
        let right_pairs: BTreeMap<Node<'a, T>, (Node<'a, T>, &Found<'a, T>)> = self
            .pairs
            .iter()
            .map(|(left, found)| (found.right, (*left, found)))
            .collect();
        Ok(Correspondence {
            left: answered(self.left, &left_pairs, &mut candidates),
            right: answered(self.right, &right_pairs, &mut back),
        })
    }
}

/// The tokens of one body, counted, and how many there are.
struct Tokens {
    counts: BTreeMap<u64, usize>,
    length: usize,
}

impl Tokens {
    fn of(function: &Function) -> Self {
        let mut counts: BTreeMap<u64, usize> = BTreeMap::new();
        for token in &function.tokens {
            let count = counts.entry(*token).or_default();
            *count = count.saturating_add(1);
        }
        Self {
            counts,
            length: function.tokens.len(),
        }
    }

    /// Whether a body of these tokens and one of `other`'s may be similar
    /// to at least `floor` parts per million: a common subsequence holds no
    /// more of a token than either body, so the tokens both hold bound the
    /// similarity from above.
    fn may_reach(&self, other: &Self, floor: u32) -> bool {
        let shared: usize = self
            .counts
            .iter()
            .map(|(token, count)| other.counts.get(token).map_or(0, |other| *count.min(other)))
            .fold(0, usize::saturating_add);
        // In a width that holds both products: the bound is 2 000 000 times
        // the shared count over both lengths, and reaches the floor where it
        // is at least the floor.
        let wide = |count: usize| u128::try_from(count).unwrap_or(u128::MAX);
        wide(shared).saturating_mul(2_000_000)
            >= u128::from(floor)
                .saturating_mul(wide(self.length).saturating_add(wide(other.length)))
    }
}

/// One row of the table of the lengths that the ends of two lists have in
/// common: for the left items from one on, against the right items from
/// each column on. Past the last right item nothing is common, and a row
/// never falls towards the first column and rises by one at a time, so the
/// row is the columns where it rises. The row past the last left item has
/// none.
#[derive(Default)]
struct Row {
    /// The columns where the row rises, the last column first.
    rises: Vec<usize>,
}

impl Row {
    /// The common length with the right items from `column` on: the rises
    /// there or later.
    fn common_from(&self, column: usize) -> usize {
        self.rises.partition_point(|rise| *rise >= column)
    }

    /// The common length with the right items after `column`.
    fn common_after(&self, column: usize) -> usize {
        self.rises.partition_point(|rise| *rise > column)
    }

    /// The row of one more left item, which stands before this row's and
    /// corresponds to the right items at `columns`, the last column first.
    fn above(&self, columns: impl Iterator<Item = usize>) -> Self {
        let mut columns = columns.peekable();
        let mut rises = Vec::new();
        for rise in &self.rises {
            // The item and what was common after a column are one more than
            // was common from the last rise at or before it: of the columns
            // from this rise up to the one before it, the last takes the
            // rise's place. The others give the item a second place in the
            // same subsequence, and add nothing.
            let reached = columns.next_if(|column| column >= rise);
            rises.push(reached.unwrap_or(*rise));
            while columns.next_if(|column| column >= rise).is_some() {}
        }
        // A column before every rise: the row's greatest length grows.
        rises.extend(columns.next());
        rises.shrink_to_fit();
        Self { rises }
    }
}

/// The rows of two lists, the first left item's first, and after the last
/// item's the row that has nothing in common.
fn rows<L, R>(left: &[L], right: &[R], corresponds: impl Fn(&L, &R) -> bool) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut below = Row::default();
    for item in left.iter().rev() {
        let columns = right
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, other)| corresponds(item, other))
            .map(|(column, _)| column);
        let above = below.above(columns);
        rows.push(std::mem::replace(&mut below, above));
    }
    rows.push(below);
    rows.reverse();
    rows
}

/// The places of the items that anchor the alignment of two lists, in
/// order: a longest common subsequence of corresponding items.
///
/// From the lists' starts: two items that correspond are an anchor, and
/// both are passed. Otherwise the left item is passed where the lists have
/// as much in common without it as without the right one, and the right
/// item where they have more without that one.
fn anchors<L, R>(
    left: &[L],
    right: &[R],
    corresponds: impl Fn(&L, &R) -> bool,
) -> Vec<(usize, usize)> {
    let rows = rows(left, right, &corresponds);
    // Every left item with its row and the row below it.
    let mut lefts = left.iter().enumerate().zip(rows.array_windows()).peekable();
    let mut rights = right.iter().enumerate().peekable();
    let mut anchors = Vec::new();
    while let (Some(&((place, item), [row, below])), Some(&(column, other))) =
        (lefts.peek(), rights.peek())
    {
        // A common length passes the one after both items by one at most,
        // so "it is that and one" is "it is greater".
        if corresponds(item, other) && row.common_from(column) > below.common_after(column) {
            anchors.push((place, column));
            lefts.next();
            rights.next();
        } else if below.common_from(column) >= row.common_after(column) {
            lefts.next();
        } else {
            rights.next();
        }
    }
    anchors
}

fn unique_names<T: Fingerprinted>(functions: &[T]) -> BTreeMap<&str, Node<'_, T>> {
    let mut seen: BTreeMap<&str, Option<Node<'_, T>>> = BTreeMap::new();
    for node in nodes(functions).filter(named) {
        seen.entry(node.function().name.as_str())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(node));
    }
    seen.into_iter()
        .filter_map(|(name, node)| node.map(|node| (name, node)))
        .collect()
}

fn single<'a, T>(set: &BTreeSet<Node<'a, T>>) -> Option<Node<'a, T>> {
    let mut iter = set.iter();
    match (iter.next(), iter.next()) {
        (Some(value), None) => Some(*value),
        _ => None,
    }
}

/// Whether two bodies of these sizes are compared at all: the larger is at
/// most twice the smaller and sixteen bytes. A size whose double no `usize`
/// holds is compared with nothing.
fn comparable(left: usize, right: usize) -> bool {
    let (small, large) = if left < right {
        (left, right)
    } else {
        (right, left)
    };
    small
        .checked_mul(2)
        .and_then(|twice| twice.checked_add(16))
        .is_some_and(|limit| large <= limit)
}

/// The share of two sets, each in ascending order and each value once (as
/// [`Function::shingles`] gives them), counted in one pass of a merge.
fn jaccard_ppm(left: &[u64], right: &[u64]) -> u64 {
    let (mut l, mut r) = (left.iter().peekable(), right.iter().peekable());
    let mut shared = 0usize;
    while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
        match a.cmp(b) {
            Ordering::Less => {
                l.next();
            }
            Ordering::Greater => {
                r.next();
            }
            Ordering::Equal => {
                shared = shared.saturating_add(1);
                l.next();
                r.next();
            }
        }
    }
    // The union is both less what they share.
    let union = left
        .len()
        .saturating_add(right.len())
        .saturating_sub(shared);
    // In a width that holds the product. Two empty sets have no quotient,
    // and share nothing.
    let wide = |count: usize| u128::try_from(count).ok();
    wide(shared)
        .and_then(|shared| shared.checked_mul(1_000_000))
        .zip(wide(union))
        .and_then(|(shared, union)| shared.checked_div(union))
        .and_then(|ppm| u64::try_from(ppm).ok())
        .unwrap_or(0)
}

/// Keep the best candidate and the best score among the others.
fn record<'a, T>(
    table: &mut BTreeMap<Node<'a, T>, (Node<'a, T>, u32, u32)>,
    key: Node<'a, T>,
    candidate: Node<'a, T>,
    score: u32,
) {
    let entry = table.entry(key).or_insert((candidate, score, 0));
    if entry.0 == candidate {
        entry.1 = entry.1.max(score);
    } else if score > entry.1 {
        *entry = (candidate, score, entry.1);
    } else {
        entry.2 = entry.2.max(score);
    }
}

/// Call relations between the uniquely named functions of one revision. A
/// function that calls none of them, or that none of them calls, has no
/// entry.
struct Calls<'a, T> {
    callees: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>>,
    callers: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>>,
}

impl<'a, T: Fingerprinted> Calls<'a, T> {
    fn new(functions: &'a [T], names: &BTreeMap<&str, Node<'a, T>>) -> Self {
        let mut callees: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
        let mut callers: BTreeMap<Node<'a, T>, BTreeSet<Node<'a, T>>> = BTreeMap::new();
        for caller in nodes(functions) {
            for callee in &caller.function().calls {
                if let Some(&callee) = names.get(callee.as_str()) {
                    callees.entry(caller).or_default().insert(callee);
                    callers.entry(callee).or_default().insert(caller);
                }
            }
        }
        Self { callees, callers }
    }
}

/// Unpaired functions of the other revision where `node` is expected, with
/// the number of relations that support each: the callees of each paired
/// caller's counterpart and the callers of each paired callee's counterpart.
fn expected<'a, T>(
    node: Node<'a, T>,
    this: &Calls<'a, T>,
    other: &Calls<'a, T>,
    counterpart: &BTreeMap<Node<'a, T>, Node<'a, T>>,
    other_paired: &BTreeSet<Node<'a, T>>,
) -> Vec<(Node<'a, T>, usize)> {
    // Every candidate with the counterparts that expect it, one for each
    // relation it is expected through.
    let mut expecting: BTreeMap<Node<'a, T>, Vec<Node<'a, T>>> = BTreeMap::new();
    let related = [
        (&this.callers, &other.callees),
        (&this.callees, &other.callers),
    ];
    for (neighbours, relation) in related {
        let paired = neighbours
            .get(&node)
            .into_iter()
            .flatten()
            .filter_map(|neighbour| counterpart.get(neighbour));
        for paired in paired {
            let candidates = relation
                .get(paired)
                .into_iter()
                .flatten()
                .filter(|candidate| !other_paired.contains(candidate));
            for candidate in candidates {
                expecting.entry(*candidate).or_default().push(*paired);
            }
        }
    }
    expecting
        .into_iter()
        .map(|(candidate, by)| (candidate, by.len()))
        .collect()
}

/// The unique best expected candidate above the similarity floor, as
/// (candidate, support, similarity): the most support, then the most similar
/// body. A rival of equal support within the similarity margin, or of
/// equal support and similarity whatever the margin, leaves `node`
/// unpaired.
fn best_expected<'a, T: Fingerprinted, E>(
    node: Node<'_, T>,
    candidates: Vec<(Node<'a, T>, usize)>,
    policy: Policy,
    charge: &mut Charge<'_, E>,
) -> Result<Option<(Node<'a, T>, usize, u32)>, E> {
    let body = node.function();
    let mut scored: Vec<(usize, u32, Node<'a, T>)> = Vec::new();
    if !bodied(&node) {
        return Ok(None);
    }
    for (candidate, support) in candidates {
        if !bodied(&candidate) || !comparable(body.size, candidate.function().size) {
            continue;
        }
        spend(charge, comparison(body, candidate.function()))?;
        let ppm = similarity_ppm(&body.tokens, &candidate.function().tokens);
        if ppm >= policy.neighbourhood_minimum_ppm {
            scored.push((support, ppm, candidate));
        }
    }
    scored.sort_by(|a, b| b.cmp(a));
    let mut ranked = scored.into_iter();
    let Some((support, ppm, candidate)) = ranked.next() else {
        return Ok(None);
    };
    if ranked.next().is_some_and(|(next_support, next_ppm, _)| {
        // An equal score is a tie whatever the margin.
        next_support == support && ppm.saturating_sub(next_ppm) < policy.margin_ppm.max(1)
    }) {
        return Ok(None);
    }
    Ok(Some((candidate, support, ppm)))
}

#[cfg(test)]
mod tests {
    use super::{
        Answer, Correspondence, Cost, Evidence, Member, Names, Node, Outcome, Policy, TABLE_ENTRY,
        anchors, comparable, correlate, jaccard_ppm, rows,
    };
    use crate::fingerprint::Function;
    use oer_tools_analysis_elf::Code;
    use std::collections::BTreeSet;
    use std::convert::Infallible;

    /// A function of `name` in member `member` at symbol `symbol`, one
    /// four-byte instruction per token.
    fn function(member: &str, symbol: usize, name: &str, tokens: &[u32]) -> Function {
        let bytes: Vec<u8> = tokens
            .iter()
            .flat_map(|token| ((token << 7) | 0x13).to_le_bytes())
            .collect();
        Function::of(&Code {
            member: member.into(),
            symbol,
            name,
            bytes: &bytes,
            sites: vec![],
        })
    }

    /// A pair by the places of its functions.
    #[derive(Debug)]
    struct Placed {
        left: usize,
        right: usize,
        evidence: Evidence,
    }

    /// A function no pair holds, by its place, with its candidates' places.
    #[derive(Debug, Eq, PartialEq)]
    struct Unpaired {
        place: usize,
        candidates: Vec<usize>,
    }

    /// What a correspondence answers, by places: its pairs from the left,
    /// by right place, and the unpaired functions of each side.
    struct Seen {
        pairs: Vec<Placed>,
        left: Vec<Unpaired>,
        right: Vec<Unpaired>,
    }

    fn seen(correspondence: &Correspondence<'_, Function>) -> Seen {
        let unpaired = |answers: &[super::Answer<'_, Function>]| {
            answers
                .iter()
                .filter_map(|answer| match &answer.outcome {
                    Outcome::Paired(_) => None,
                    Outcome::Unpaired { candidates } => Some(Unpaired {
                        place: answer.function.place(),
                        candidates: candidates.iter().map(|c| c.place()).collect(),
                    }),
                })
                .collect()
        };
        let mut pairs: Vec<Placed> = correspondence
            .left()
            .iter()
            .filter_map(|answer| match &answer.outcome {
                Outcome::Paired(paired) => Some(Placed {
                    left: answer.function.place(),
                    right: paired.counterpart.place(),
                    evidence: paired.evidence,
                }),
                Outcome::Unpaired { .. } => None,
            })
            .collect();
        pairs.sort_by_key(|pair| pair.right);
        Seen {
            pairs,
            left: unpaired(correspondence.left()),
            right: unpaired(correspondence.right()),
        }
    }

    fn correspond(left: &[Function], right: &[Function], names: Names) -> Seen {
        let Ok(correspondence) =
            correlate::<Infallible, _>(left, right, names, Policy::default(), &mut |_| Ok(()));
        seen(&correspondence)
    }

    fn unpaired(place: usize, candidates: &[usize]) -> Unpaired {
        Unpaired {
            place,
            candidates: candidates.to_vec(),
        }
    }

    #[test]
    fn every_function_of_each_side_has_one_answer_and_the_answers_agree() {
        let left = [
            function("a.o", 1, "kept", &[1, 2, 3, 4]),
            function("a.o", 2, "f", &[5, 6, 7, 8]),
            function("a.o", 3, "gone", &[20, 21, 22, 23]),
        ];
        let right = [
            function("b.o", 1, "f", &[5, 6, 7, 9]),
            function("b.o", 2, "f", &[5, 6, 7, 10]),
            function("b.o", 3, "kept", &[1, 2, 3, 4]),
        ];
        let Ok(correspondence) = correlate::<Infallible, _>(
            &left,
            &right,
            Names::Symbols,
            Policy::default(),
            &mut |_| Ok(()),
        );
        for (side, other, answers, others) in [
            (&left, &right, correspondence.left(), correspondence.right()),
            (&right, &left, correspondence.right(), correspondence.left()),
        ] {
            // One answer a function, in its side's order, for that function.
            assert_eq!(answers.len(), side.len());
            for (place, answer) in answers.iter().enumerate() {
                assert_eq!(answer.function.place(), place);
                assert!(std::ptr::eq(answer.function.function(), &side[place]));
                match &answer.outcome {
                    // A pair is answered from both sides.
                    Outcome::Paired(paired) => {
                        let counterpart = paired.counterpart.place();
                        assert!(std::ptr::eq(
                            paired.counterpart.function(),
                            &other[counterpart]
                        ));
                        let Outcome::Paired(back) = &others[counterpart].outcome else {
                            panic!("{:?}", others[counterpart]);
                        };
                        assert_eq!(back.counterpart.place(), place);
                        assert_eq!(back.evidence, paired.evidence);
                    }
                    // A candidate is unpaired and names this one back.
                    Outcome::Unpaired { candidates } => {
                        for candidate in candidates {
                            assert!(std::ptr::eq(
                                candidate.function(),
                                &other[candidate.place()]
                            ));
                            let Outcome::Unpaired { candidates: back } =
                                &others[candidate.place()].outcome
                            else {
                                panic!("{:?}", others[candidate.place()]);
                            };
                            assert!(back.iter().any(|back| back.place() == place));
                        }
                    }
                }
            }
        }
        let seen = seen(&correspondence);
        assert_eq!(seen.pairs.len(), 1);
        assert_eq!(seen.left, [unpaired(1, &[0, 1]), unpaired(2, &[])]);
        assert_eq!(seen.right, [unpaired(0, &[1]), unpaired(1, &[1])]);
    }

    const OLD_HASH: &str = "_ZN3foo4init17h0123456789abcdefE";
    const NEW_HASH: &str = "_ZN3foo4init17hfedcba9876543210E";

    #[test]
    fn a_changed_hash_pairs_by_the_demangled_name_only_where_asked() {
        let left = [function("a.o", 1, OLD_HASH, &[1, 2, 3, 4])];
        let right = [function("a.o", 1, NEW_HASH, &[5, 6, 7, 8])];

        let symbols = correspond(&left, &right, Names::Symbols);
        assert!(symbols.pairs.is_empty());
        assert_eq!(symbols.left, [unpaired(0, &[])]);
        assert_eq!(symbols.right, [unpaired(0, &[])]);

        let demangled = correspond(&left, &right, Names::SymbolsThenDemangled);
        let [pair] = demangled.pairs.as_slice() else {
            panic!("{:?}", demangled.pairs);
        };
        assert_eq!((pair.left, pair.right), (0, 0));
        assert_eq!(pair.evidence, Evidence::SameDemangledName);
        assert!(demangled.left.is_empty() && demangled.right.is_empty());
    }

    #[test]
    fn legacy_names_that_differ_by_their_hash_alone_stay_two_functions() {
        let left = [
            function("a.o", 1, OLD_HASH, &[1, 2, 3, 4]),
            function("a.o", 2, NEW_HASH, &[5, 6, 7, 8]),
        ];
        let right = [
            function("a.o", 1, OLD_HASH, &[1, 2, 3, 9]),
            function("a.o", 2, NEW_HASH, &[5, 6, 7, 9]),
        ];
        let correspondence = correspond(&left, &right, Names::SymbolsThenDemangled);
        let pairs: Vec<(usize, usize, Evidence)> = correspondence
            .pairs
            .iter()
            .map(|pair| (pair.left, pair.right, pair.evidence))
            .collect();
        assert_eq!(
            pairs,
            [(0, 0, Evidence::SameName), (1, 1, Evidence::SameName)]
        );
    }

    #[test]
    fn two_demangled_namesakes_are_left_with_their_candidates() {
        let left = [function("a.o", 1, OLD_HASH, &[1, 2, 3, 4])];
        let right = [
            function("a.o", 1, NEW_HASH, &[5, 6, 7, 8]),
            function(
                "b.o",
                1,
                "_ZN3foo4init17h1111111111111111E",
                &[9, 10, 11, 12],
            ),
        ];
        let correspondence = correspond(&left, &right, Names::SymbolsThenDemangled);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1])]);
        assert_eq!(correspondence.right, [unpaired(0, &[0]), unpaired(1, &[0])]);
    }

    #[test]
    fn a_tie_of_similarity_leaves_every_function_with_its_candidates() {
        let left = [function("b.o", 1, "f", &[1, 2, 3, 4])];
        let right = [
            function("a.o", 1, "f", &[1, 2, 3, 9]),
            function("c.o", 1, "f", &[1, 2, 3, 8]),
        ];
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1])]);
        assert_eq!(correspondence.right, [unpaired(0, &[0]), unpaired(1, &[0])]);
    }

    #[test]
    fn a_tie_of_bodies_names_its_candidates_by_body() {
        let left = [function("a.o", 1, "one", &[1, 2, 3, 4])];
        let right = [
            function("a.o", 1, "two", &[1, 2, 3, 4]),
            function("a.o", 2, "three", &[1, 2, 3, 4]),
        ];
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1])]);
    }

    #[test]
    fn a_function_of_one_side_has_no_candidate() {
        let left = [
            function("a.o", 1, "kept", &[1, 2, 3, 4]),
            function("a.o", 2, "gone", &[20, 21, 22, 23]),
        ];
        let right = [
            function("a.o", 1, "kept", &[1, 2, 3, 4]),
            function("a.o", 2, "new", &[30, 31, 32, 33]),
        ];
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert_eq!(correspondence.pairs.len(), 1);
        assert_eq!(correspondence.left, [unpaired(1, &[])]);
        assert_eq!(correspondence.right, [unpaired(1, &[])]);
    }

    #[test]
    fn functions_without_a_body_pair_by_name_alone() {
        let left = [
            function("a.o", 1, "start", &[]),
            function("a.o", 2, "gone", &[]),
        ];
        let right = [
            function("a.o", 1, "start", &[]),
            function("a.o", 2, "new", &[]),
        ];
        let correspondence = correspond(&left, &right, Names::Symbols);
        let pairs: Vec<(usize, usize, Evidence)> = correspondence
            .pairs
            .iter()
            .map(|pair| (pair.left, pair.right, pair.evidence))
            .collect();
        assert_eq!(pairs, [(0, 0, Evidence::SameName)]);
        // Two empty bodies are neither one body nor alike.
        assert_eq!(correspondence.left, [unpaired(1, &[])]);
        assert_eq!(correspondence.right, [unpaired(1, &[])]);
    }

    #[test]
    fn unnamed_functions_pair_by_their_bodies_alone() {
        let left = [function("a.o", 1, "", &[1, 2, 3, 4])];
        let right = [function("a.o", 1, "", &[5, 6, 7, 8])];
        let correspondence = correspond(&left, &right, Names::SymbolsThenDemangled);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[])]);
        assert_eq!(correspondence.right, [unpaired(0, &[])]);
        let right = [function("b.o", 1, "", &[1, 2, 3, 4])];
        let correspondence = correspond(&left, &right, Names::SymbolsThenDemangled);
        let [pair] = correspondence.pairs.as_slice() else {
            panic!("{:?}", correspondence.pairs);
        };
        assert_eq!(pair.evidence, Evidence::ExactBody);
    }

    #[test]
    fn a_refused_charge_ends_the_correspondence_with_its_error() {
        let left = [function("a.o", 1, "f", &[1, 2, 3, 4])];
        let right = [function("a.o", 1, "g", &[1, 2, 3, 9])];
        let mut spent = 0_u64;
        let result = correlate(
            &left,
            &right,
            Names::Symbols,
            Policy::default(),
            &mut |cost| {
                if let Cost::Units(units) = cost {
                    spent = spent.saturating_add(units);
                }
                if spent > 4 { Err(spent) } else { Ok(()) }
            },
        );
        assert!(matches!(result, Err(spent) if spent > 4));
    }

    #[test]
    fn the_charge_counts_every_comparison() {
        let tokens: Vec<u32> = (1..=30).collect();
        let mut changed = tokens.clone();
        changed[29] = 99;
        let left = [function("a.o", 1, "f", &tokens)];
        let right = [function("a.o", 1, "g", &changed)];
        let mut spent = 0_u64;
        let Ok(correspondence) = correlate::<Infallible, _>(
            &left,
            &right,
            Names::Symbols,
            Policy::default(),
            &mut |cost| {
                if let Cost::Units(units) = cost {
                    spent = spent.saturating_add(units);
                }
                Ok(())
            },
        );
        assert_eq!(seen(&correspondence).pairs.len(), 1);
        // At least the one body comparison of the pair, every token of one
        // against every token of the other.
        assert!(spent >= 30 * 30, "{spent}");
    }

    /// Six functions of three tokens each that share no token with one
    /// another or with tokens under 100.
    fn unrelated(from: usize) -> Vec<Function> {
        (0..6_u32)
            .map(|n| {
                let first = 100 + 3 * n;
                function(
                    "u.o",
                    from + n as usize,
                    &format!("u{n}"),
                    &[first, first + 1, first + 2],
                )
            })
            .collect()
    }

    #[test]
    fn a_candidate_the_prefilter_cuts_away_is_still_listed() {
        // Six right functions overlap the left one's shingles better than
        // the last, which shares only its first half and is cut away; the
        // six tie, so nothing pairs, and the last one still reaches the
        // floor.
        let tokens: Vec<u32> = (1..=12).collect();
        let left = [function("a.o", 1, "old", &tokens)];
        let mut right: Vec<Function> = (0..6_u32)
            .map(|n| {
                let mut changed = tokens.clone();
                changed[11] = 100 + n;
                function("a.o", n as usize + 1, &format!("near{n}"), &changed)
            })
            .collect();
        let half: Vec<u32> = (1..=6).chain(50..56).collect();
        right.push(function("a.o", 7, "half", &half));
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1, 2, 3, 4, 5, 6])]);
        let expected: Vec<_> = (0..7).map(|place| unpaired(place, &[0])).collect();
        assert_eq!(correspondence.right, expected);
    }

    #[test]
    fn a_candidate_of_another_size_is_listed_where_its_body_reaches_the_floor() {
        let small: Vec<u32> = (1..=10).collect();
        let large: Vec<u32> = (1..=10).chain(50..65).collect();
        let left = [function("a.o", 1, "small", &small)];
        let right = [function("a.o", 1, "large", &large)];
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert!(correspondence.pairs.is_empty());
        assert_eq!(correspondence.left, [unpaired(0, &[0])]);
        assert_eq!(correspondence.right, [unpaired(0, &[0])]);
    }

    #[test]
    fn a_demangled_name_another_function_shares_pairs_nothing() {
        let first = "_ZN3foo4init17h1111111111111111E";
        let second = "_ZN3foo4init17h2222222222222222E";
        let third = "_ZN3foo4init17h3333333333333333E";
        let left = [
            function("a.o", 1, first, &[1, 2, 3, 4]),
            function("a.o", 2, second, &[5, 6, 7, 8]),
        ];
        let right = [
            function("a.o", 1, first, &[1, 2, 3, 4]),
            function("a.o", 2, third, &[40, 41, 42, 43]),
        ];
        let correspondence = correspond(&left, &right, Names::SymbolsThenDemangled);
        let pairs: Vec<(usize, usize, Evidence)> = correspondence
            .pairs
            .iter()
            .map(|pair| (pair.left, pair.right, pair.evidence))
            .collect();
        assert_eq!(pairs, [(0, 0, Evidence::SameName)]);
        assert_eq!(correspondence.left, [unpaired(1, &[1])]);
        assert_eq!(correspondence.right, [unpaired(1, &[1])]);
    }

    /// The prefilter's cut keeps every overlap equal to the sixth: of
    /// seven right functions that overlap the left one equally (none has a
    /// shingle), all are compared, and the most similar one, at the lowest
    /// place, pairs; no place decides.
    #[test]
    fn a_tie_at_the_prefilter_cut_is_compared() {
        let left = [function("a.o", 1, "old", &[1, 2, 3])];
        let mut right = vec![function("a.o", 1, "best", &[1, 2, 3, 4])];
        right.extend(unrelated(2).into_iter().take(5));
        right.push(function("a.o", 7, "kept", &[1, 2, 99]));
        let correspondence = correspond(&left, &right, Names::Symbols);
        let pairs: Vec<(usize, usize, Evidence)> = correspondence
            .pairs
            .iter()
            .map(|pair| (pair.left, pair.right, pair.evidence))
            .collect();
        assert_eq!(pairs, [(0, 0, Evidence::Similar { ppm: 857_142 })]);
        assert!(correspondence.left.is_empty());
        let expected: Vec<_> = (1..7).map(|place| unpaired(place, &[])).collect();
        assert_eq!(correspondence.right, expected);
    }

    /// `function` calling `callees`, in order.
    fn calling(mut function: Function, callees: &[&str]) -> Function {
        function.calls = callees.iter().map(|callee| (*callee).into()).collect();
        function
    }

    /// The pairs of a correspondence by places, with their evidence.
    fn placed(correspondence: &Seen) -> Vec<(usize, usize, Evidence)> {
        correspondence
            .pairs
            .iter()
            .map(|pair| (pair.left, pair.right, pair.evidence))
            .collect()
    }

    /// An equal top score is a tie even where a ratio of nothing makes
    /// every score dominate: neither right function pairs.
    #[test]
    fn an_equal_top_score_is_a_tie_whatever_the_ratio() {
        let tokens: Vec<u32> = (1..=10).collect();
        let near: Vec<u32> = (1..=7).chain(50..53).collect();
        let left = [function("a.o", 1, "f", &tokens)];
        let right = [
            function("a.o", 1, "g", &near),
            function("a.o", 2, "h", &near),
        ];
        let policy = Policy {
            dominance_ratio: 0,
            ..Policy::default()
        };
        let Ok(correspondence) =
            correlate::<Infallible, _>(&left, &right, Names::Symbols, policy, &mut |_| Ok(()));
        let correspondence = seen(&correspondence);
        assert_eq!(placed(&correspondence), []);
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1])]);
        assert_eq!(correspondence.right, [unpaired(0, &[0]), unpaired(1, &[0])]);
    }

    /// Two expected candidates of equal support and equal similarity tie
    /// even where the policy asks no margin.
    #[test]
    fn an_equal_neighbourhood_candidate_is_a_tie_whatever_the_margin() {
        let tokens: Vec<u32> = (1..=10).collect();
        let near: Vec<u32> = (1..=7).chain(50..53).collect();
        let left = [
            calling(function("a.o", 1, "main", &[60, 61, 62, 63]), &["x"]),
            function("a.o", 2, "x", &tokens),
        ];
        let right = [
            calling(function("a.o", 1, "main", &[60, 61, 62, 64]), &["y1", "y2"]),
            function("a.o", 2, "y1", &near),
            function("a.o", 3, "y2", &near),
        ];
        let policy = Policy {
            margin_ppm: 0,
            ..Policy::default()
        };
        let Ok(correspondence) =
            correlate::<Infallible, _>(&left, &right, Names::Symbols, policy, &mut |_| Ok(()));
        let correspondence = seen(&correspondence);
        assert_eq!(placed(&correspondence), [(0, 0, Evidence::SameName)]);
        assert_eq!(correspondence.left, [unpaired(1, &[1, 2])]);
        assert_eq!(correspondence.right, [unpaired(1, &[1]), unpaired(2, &[1])]);
    }

    /// Two statics of one name in two members pair each by its member,
    /// though both bodies changed: they stay two.
    #[test]
    fn statics_of_one_name_in_two_members_pair_by_member() {
        let left = [
            function("a.o", 1, "s", &[1, 2, 3, 4, 5, 6]),
            function("b.o", 1, "s", &[20, 21, 22, 23, 24, 25]),
        ];
        let right = [
            function("a.o", 1, "s", &[1, 2, 3, 4, 5, 7]),
            function("b.o", 1, "s", &[20, 21, 22, 23, 24, 26]),
        ];
        for names in [Names::Symbols, Names::SymbolsThenDemangled] {
            let correspondence = correspond(&left, &right, names);
            assert_eq!(
                placed(&correspondence),
                [
                    (0, 0, Evidence::SameMemberName),
                    (1, 1, Evidence::SameMemberName)
                ]
            );
        }
    }

    /// A member and name some other function of its side shares pairs
    /// nothing by them.
    #[test]
    fn a_member_and_name_another_function_shares_pairs_nothing() {
        let left = [
            function("a.o", 1, "s", &[1, 2, 3, 4, 5, 6]),
            function("a.o", 2, "s", &[20, 21, 22, 23, 24, 25]),
        ];
        let right = [function("a.o", 1, "s", &[30, 31, 32, 33, 34, 35])];
        let correspondence = correspond(&left, &right, Names::Symbols);
        assert_eq!(placed(&correspondence), []);
        assert_eq!(correspondence.left, [unpaired(0, &[0]), unpaired(1, &[0])]);
    }

    /// The bytes every cost of `Bytes` asks, the correspondence's result,
    /// with the charge refusing past `limit` bytes.
    fn asked(left: &[Function], right: &[Function], limit: u64) -> (u64, Result<Seen, u64>) {
        let mut bytes = 0_u64;
        let result = correlate(
            left,
            right,
            Names::Symbols,
            Policy::default(),
            &mut |cost| match cost {
                Cost::Units(_) => Ok(()),
                Cost::Bytes(more) => {
                    bytes = bytes.saturating_add(more);
                    if bytes > limit { Err(bytes) } else { Ok(()) }
                }
            },
        )
        .map(|correspondence| seen(&correspondence));
        (bytes, result)
    }

    /// The bytes asked cover every entry of the candidate sets, and a limit
    /// below them ends the correspondence with the charge's error before it
    /// answers.
    #[test]
    fn the_candidate_sets_are_admitted_before_they_grow() {
        let tokens: Vec<u32> = (1..=10).collect();
        let near: Vec<u32> = (1..=7).chain(50..53).collect();
        let left = [function("a.o", 1, "f", &tokens)];
        let right = [
            function("a.o", 1, "g", &near),
            function("a.o", 2, "h", &near),
        ];
        let (need, result) = asked(&left, &right, u64::MAX);
        let Ok(correspondence) = result else {
            panic!("{result:?}", result = result.err());
        };
        // Both candidates of the left function and the left one in each
        // right function's set: four entries in three sets, and the three
        // answers with their four candidates.
        assert_eq!(correspondence.left, [unpaired(0, &[0, 1])]);
        let bytes = |count: u64, size: usize| count * u64::try_from(size).unwrap_or(u64::MAX);
        let sets = bytes(4, size_of::<Node<'_, Function>>())
            + bytes(
                3,
                size_of::<(Node<'_, Function>, BTreeSet<Node<'_, Function>>)>(),
            )
            + 7 * TABLE_ENTRY;
        let answers = bytes(3, size_of::<Answer<'_, Function>>())
            + bytes(4, size_of::<Member<'_, Function>>());
        assert!(need >= sets + answers, "{need}");
        let (_, result) = asked(&left, &right, need - 1);
        assert!(
            matches!(result, Err(bytes) if bytes >= need),
            "{:?}",
            result.ok().map(|s| s.left)
        );
        let (_, result) = asked(&left, &right, need);
        assert!(result.is_ok());
    }

    /// Every list of up to `length` items out of three.
    fn lists(length: usize) -> Vec<Vec<u8>> {
        let mut all = vec![vec![]];
        let mut last = vec![vec![]];
        for _ in 0..length {
            last = last
                .iter()
                .flat_map(|list: &Vec<u8>| {
                    (0..3).map(move |item| {
                        let mut longer = list.clone();
                        longer.push(item);
                        longer
                    })
                })
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    /// Items that correspond as names do, and as a pair of the
    /// correspondence does beside them: the left 0 also with the right 1.
    const RELATIONS: [fn(&u8, &u8) -> bool; 2] = [
        |left, right| left == right,
        |left, right| left == right || (*left == 0 && *right == 1),
    ];

    /// The table of common lengths cell by cell: `table[i][j]` for the left
    /// items from `i` on and the right items from `j` on.
    fn table(left: &[u8], right: &[u8], corresponds: fn(&u8, &u8) -> bool) -> Vec<Vec<usize>> {
        let mut lengths = vec![vec![0; right.len() + 1]; left.len() + 1];
        for (i, item) in left.iter().enumerate().rev() {
            for (j, other) in right.iter().enumerate().rev() {
                lengths[i][j] = if corresponds(item, other) {
                    lengths[i + 1][j + 1] + 1
                } else {
                    lengths[i + 1][j].max(lengths[i][j + 1])
                };
            }
        }
        lengths
    }

    #[test]
    fn a_row_s_rises_count_the_table_s_common_lengths_for_every_pair_of_short_lists() {
        let lists = lists(4);
        assert_eq!(lists.len(), 121);
        for corresponds in RELATIONS {
            for left in &lists {
                for right in &lists {
                    let table = table(left, right, corresponds);
                    let rows = rows(left, right, corresponds);
                    assert_eq!(rows.len(), table.len(), "{left:?} {right:?}");
                    for (i, row) in rows.iter().enumerate() {
                        for j in 0..=right.len() {
                            assert_eq!(
                                row.common_from(j),
                                table[i][j],
                                "{left:?} {right:?} {i} {j}"
                            );
                            let after = table[i].get(j + 1).copied().unwrap_or(0);
                            assert_eq!(row.common_after(j), after, "{left:?} {right:?} {i} {j}");
                        }
                        // The rises stand in their order, each once.
                        assert!(
                            row.rises
                                .array_windows()
                                .all(|[later, sooner]| later > sooner),
                            "{left:?} {right:?} {:?}",
                            row.rises
                        );
                    }
                    // A cell passes the one after both items by one at
                    // most, and is that and one exactly where it is greater.
                    for i in 0..left.len() {
                        for j in 0..right.len() {
                            assert!(table[i][j] <= table[i + 1][j + 1] + 1);
                            assert_eq!(
                                rows[i].common_from(j) > rows[i + 1].common_after(j),
                                table[i][j] == table[i + 1][j + 1] + 1,
                                "{left:?} {right:?} {i} {j}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_anchors_are_those_of_the_walk_through_the_table_for_every_pair_of_short_lists() {
        for corresponds in RELATIONS {
            for left in &lists(4) {
                for right in &lists(4) {
                    let lengths = table(left, right, corresponds);
                    let mut walked = Vec::new();
                    let (mut i, mut j) = (0, 0);
                    while i < left.len() && j < right.len() {
                        if corresponds(&left[i], &right[j])
                            && lengths[i][j] == lengths[i + 1][j + 1] + 1
                        {
                            walked.push((i, j));
                            i += 1;
                            j += 1;
                        } else if lengths[i + 1][j] >= lengths[i][j + 1] {
                            i += 1;
                        } else {
                            j += 1;
                        }
                    }
                    assert_eq!(
                        anchors(left, right, corresponds),
                        walked,
                        "{left:?} {right:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_shared_part_of_two_sets_is_held_in_parts_per_million() {
        for (left, right, expected) in [
            (&[1, 2, 3][..], &[2, 3, 4][..], 500_000),
            (&[1, 2, 3], &[1, 2, 3], 1_000_000),
            (&[1, 2, 3], &[3], 333_333),
            (&[1, 2], &[3, 4], 0),
            // Interleaved, of two lengths: 3 and 7 shared of 7.
            (&[1, 3, 5, 7], &[2, 3, 4, 7, 9], 285_714),
            (&[1], &[], 0),
            // Nothing to compare.
            (&[], &[], 0),
        ] {
            assert_eq!(jaccard_ppm(left, right), expected, "{left:?} {right:?}");
            assert_eq!(jaccard_ppm(right, left), expected, "{right:?} {left:?}");
        }
    }

    #[test]
    fn sizes_are_comparable_up_to_twice_the_smaller_and_sixteen_bytes() {
        for (left, right, expected) in [
            (10, 36, true),
            (10, 37, false),
            (0, 16, true),
            (0, 17, false),
            (5, 5, true),
            (0, 0, true),
        ] {
            assert_eq!(comparable(left, right), expected, "{left} {right}");
            assert_eq!(comparable(right, left), expected, "{right} {left}");
        }
    }

    #[test]
    fn a_size_whose_double_no_usize_holds_is_compared_with_nothing() {
        let half = usize::MAX / 2;
        // Twice this and sixteen is the last sum a `usize` holds.
        assert!(comparable(half - 8, usize::MAX - 1));
        assert!(!comparable(half - 7, usize::MAX));
        assert!(!comparable(half, usize::MAX));
        assert!(!comparable(usize::MAX, usize::MAX));
    }
}
