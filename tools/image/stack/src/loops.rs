//! The loops of a function's own control-flow graph
//! ([`FunctionFacts::edges`](crate::FunctionFacts::edges)): whether an
//! address lies in one, and the head of the innermost one around it.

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
pub(crate) fn head(edges: &[(u32, u32)], entry: u32, address: u32) -> Option<u32> {
    let mut inner: Vec<(u32, u32)> = edges.to_vec();
    let mut head = None;
    loop {
        let part = component(&inner, address);
        if part.is_empty() {
            return head;
        }
        let entered = |node: u32| {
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
fn component(edges: &[(u32, u32)], address: u32) -> BTreeSet<u32> {
    let forward = reach(edges, address, |&(from, to)| (from, to));
    let backward = reach(edges, address, |&(from, to)| (to, from));
    let mut part: BTreeSet<u32> = forward.intersection(&backward).copied().collect();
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
    edges: &[(u32, u32)],
    start: u32,
    orient: impl Fn(&(u32, u32)) -> (u32, u32),
) -> BTreeSet<u32> {
    let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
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
