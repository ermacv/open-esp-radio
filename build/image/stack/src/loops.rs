//! The loops of a function's own control-flow graph
//! ([`FunctionFacts::edges`](crate::FunctionFacts::edges)): whether an
//! address lies in one, and the head of the innermost one around it.

use oer_portable_values_address_space::{Address, Image};
use std::collections::{BTreeMap, BTreeSet};

/// The head of the innermost loop of `edges` that holds `address`, or
/// `None` when no cycle of the graph passes through it.
///
/// A loop is the strongly connected part of the graph that holds the
/// address; its head is where it is entered: the lowest of its addresses
/// that an edge from outside it reaches, or `entry` when it lies inside,
/// or its lowest address when nothing enters it. The loop inside it is
/// what stays a cycle through the address once the edges back into the
/// head are taken away, until the address is a head or lies on no cycle.
pub(crate) fn head(
    edges: &[(Address<Image>, Address<Image>)],
    entry: Address<Image>,
    address: Address<Image>,
) -> Option<Address<Image>> {
    let mut inner: Vec<(Address<Image>, Address<Image>)> = edges.to_vec();
    let mut head = None;
    loop {
        let part = component(&inner, address);
        if part.is_empty() {
            return head;
        }
        let entered = |node: Address<Image>| {
            node == entry
                || edges
                    .iter()
                    .any(|&(from, to)| to == node && !part.contains(&from))
        };
        let found = part
            .iter()
            .copied()
            .find(|&node| entered(node))
            .or_else(|| part.first().copied())?;
        head = Some(found);
        if found == address {
            return head;
        }
        inner.retain(|&(from, to)| part.contains(&from) && part.contains(&to) && to != found);
    }
}

/// The addresses that lie on a cycle of `edges` with `address`, `address`
/// included; empty when it lies on none.
fn component(
    edges: &[(Address<Image>, Address<Image>)],
    address: Address<Image>,
) -> BTreeSet<Address<Image>> {
    let forward = reach(edges, address, |&(from, to)| (from, to));
    let backward = reach(edges, address, |&(from, to)| (to, from));
    let mut part: BTreeSet<Address<Image>> = forward.intersection(&backward).copied().collect();
    // `address` itself is in both; it lies on a cycle only when an edge
    // returns to it.
    if !edges
        .iter()
        .any(|&(from, to)| to == address && part.contains(&from))
    {
        part.clear();
    }
    part
}

/// The addresses reached from `start` over at least one edge, oriented by
/// `orient` as (from, to). The edges are indexed by their origin once, so
/// each edge is followed once.
fn reach(
    edges: &[(Address<Image>, Address<Image>)],
    start: Address<Image>,
    orient: impl Fn(&(Address<Image>, Address<Image>)) -> (Address<Image>, Address<Image>),
) -> BTreeSet<Address<Image>> {
    let mut next: BTreeMap<Address<Image>, Vec<Address<Image>>> = BTreeMap::new();
    for (from, to) in edges.iter().map(&orient) {
        next.entry(from).or_default().push(to);
    }
    let mut seen = BTreeSet::new();
    let mut work = vec![start];
    while let Some(at) = work.pop() {
        for &to in next.get(&at).map_or(&[][..], Vec::as_slice) {
            if seen.insert(to) {
                work.push(to);
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests;
