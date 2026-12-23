//! The pairs in a whole run: at each call of a pair's vendor function the
//! pair's expectation stands over the vendor's steps of that call, and ours
//! is compared with it, step by step, as the pair compares its own runs.
//!
//! Where ours lies at a call is what the access plane's blocks say
//! ([`crate::blocks`]): outside them the sides make the same accesses, one
//! for one. A call with every block that touches it, and every call and
//! block those touch, is one [`Region`] of both records; what lies in it
//! outside the calls is expected as the vendor made it. Inside a region the
//! steps are the bus's level ([`crate::pairs::Bus`]) with the time asked
//! between them, its places at both borders included.
//!
//! A region that holds leaves both views, and the planes compare the rest. A
//! region that does not stays: its accesses part as any other, and the
//! report names the first step where ours is not the expectation.

use std::{collections::BTreeSet, ops::Range};

use oer_analysis_journal_run::planes::{Planed, Viewed};
use oer_portable_machine_model::EntryIndex;
use oer_portable_values_address_space::{Address, Image};

use crate::{
    blocks::{self, Block, Item, Plane},
    pairs::{Bus, Extent, Step},
};

/// A part of both records where calls of pairs' functions lie: its accesses
/// on each side, by their index in the plane of every access.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Region {
    ours: Range<usize>,
    vendor: Range<usize>,
}

/// Whether a block of the vendor's accesses `block` touches the accesses
/// `call`: it shares one of them, or, where it has none (ours alone parts
/// there), lies among them or at their edge.
const fn touches(block: &Range<usize>, call: &Range<usize>) -> bool {
    if block.start == block.end {
        call.start <= block.start && block.start <= call.end
    } else {
        block.start < call.end && call.start < block.end
    }
}

/// The accesses of the vendor's `items` in each call of `calls`.
fn accesses(items: &[Item], calls: &[Extent]) -> Vec<Range<usize>> {
    calls
        .iter()
        .map(|call| {
            items.partition_point(|(at, _)| *at < call.begins)
                ..items.partition_point(|(at, _)| *at < call.ends)
        })
        .collect()
}

/// The regions of the calls that make the vendor's accesses `calls`, the
/// sides parting at `blocks`, in the record's order.
fn regions(blocks: &[Block], calls: &[Range<usize>]) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    for call in calls {
        let mut vendor = call.clone();
        // The blocks the region touches, until it touches no other.
        loop {
            let grown = blocks
                .iter()
                .map(|block| &block.vendor)
                .filter(|range| touches(range, &vendor))
                // A call at the region's edge shares the time asked there.
                .chain(
                    calls
                        .iter()
                        .filter(|call| call.start <= vendor.end && vendor.start <= call.end),
                )
                .fold(vendor.clone(), |grown, range| {
                    grown.start.min(range.start)..grown.end.max(range.end)
                });
            if grown == vendor {
                break;
            }
            vendor = grown;
        }
        if out.last().is_some_and(|last| last.vendor == vendor) {
            continue;
        }
        // Ours begins as far after the last block before the region as the
        // vendor's, and ends as far after the last block in it.
        let ours = |at: usize, last: Option<&Block>| {
            last.map_or(at, |block| {
                block
                    .ours
                    .end
                    .saturating_add(at.saturating_sub(block.vendor.end))
            })
        };
        let inside = |block: &&Block| touches(&block.vendor, &vendor);
        let before = blocks
            .iter()
            .filter(|block| !inside(block))
            .take_while(|block| block.vendor.end <= vendor.start)
            .last();
        let last = blocks.iter().filter(inside).next_back().or(before);
        out.push(Region {
            ours: ours(vendor.start, before)..ours(vendor.end, last),
            vendor,
        });
    }
    out
}

/// The entries of `view` in the accesses `range`, each with its place in the
/// view: those accesses, and the time asked from the place before the first
/// to the place after the last.
fn part(view: &[Viewed], range: &Range<usize>) -> Vec<(usize, Viewed)> {
    let mut accesses = 0_usize;
    let mut out = Vec::new();
    for (place, viewed) in view.iter().enumerate() {
        let inside = match viewed.entry {
            Planed::Access(_) => {
                let at = accesses;
                accesses = accesses.saturating_add(1);
                range.contains(&at)
            }
            Planed::Time(_) => range.start <= accesses && accesses <= range.end,
        };
        if inside {
            out.push((place, *viewed));
        }
    }
    out
}

/// The steps `part` makes at its bus's level.
fn steps(part: &[(usize, Viewed)], bus: &Bus) -> Vec<Step> {
    part.iter()
        .filter_map(|(_, viewed)| bus.step(viewed))
        .collect()
}

/// What ours is expected to do where the vendor did `part`: in each call of
/// `calls` what its pair expects, elsewhere the vendor's own steps.
fn expected(part: &[(usize, Viewed)], bus: &Bus, calls: &[Extent]) -> Vec<Step> {
    let call_of =
        |(_, viewed): &(usize, Viewed)| calls.iter().position(|call| call.holds(viewed.at));
    part.chunk_by(|one, other| call_of(one) == call_of(other))
        .flat_map(|run| {
            let steps = steps(run, bus);
            match run.first().and_then(call_of).and_then(|at| calls.get(at)) {
                Some(call) => (call.pair.expected)(&steps),
                None => steps,
            }
        })
        .collect()
}

/// The first step where ours is not the expectation, by its index, and each
/// side's step there (none where that side has ended).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Departure {
    pub at: usize,
    pub ours: Option<Step>,
    pub expected: Option<Step>,
}

/// Calls of pairs' functions compared with what the pairs expect.
#[derive(Clone, Debug)]
pub struct Stood {
    /// The calls, in the record's order.
    pub calls: Vec<Extent>,
    /// The steps of ours there, and of the vendor's.
    pub ours: usize,
    pub vendor: usize,
    /// Where ours is not the expectation; none where it is.
    pub departs: Option<Departure>,
}

/// The pairs' calls compared, and what of each view is left to the planes.
pub struct Standing {
    pub stood: Vec<Stood>,
    pub ours: Vec<Viewed>,
    pub vendor: Vec<Viewed>,
}

impl Standing {
    /// Compare the calls `extents` of the vendor's record with ours, the
    /// sides' views given with their bus's levels, the vendor's cut at its
    /// `calls`.
    pub fn of(
        (ours, ours_bus): (&[Viewed], &Bus),
        (vendor, vendor_bus): (&[Viewed], &Bus),
        calls: &[(EntryIndex, Address<Image>)],
        extents: &[Extent],
    ) -> Self {
        let (our_items, vendor_items) = (
            blocks::items(ours, Plane::Accesses),
            blocks::items(vendor, Plane::Accesses),
        );
        let found = blocks::blocks(&our_items, &vendor_items, calls);
        let accesses = accesses(&vendor_items, extents);
        let mut stood = Vec::new();
        let (mut ours_done, mut vendor_done) = (BTreeSet::new(), BTreeSet::new());
        for region in regions(&found, &accesses) {
            let (our_part, vendor_part) = (part(ours, &region.ours), part(vendor, &region.vendor));
            let here: Vec<Extent> = extents
                .iter()
                .zip(&accesses)
                .filter(|(_, call)| {
                    region.vendor.start <= call.start && call.end <= region.vendor.end
                })
                .map(|(extent, _)| *extent)
                .collect();
            let made = steps(&our_part, ours_bus);
            let expected = expected(&vendor_part, vendor_bus, &here);
            let departs = departure(&made, &expected);
            if departs.is_none() {
                ours_done.extend(our_part.iter().map(|(place, _)| *place));
                vendor_done.extend(vendor_part.iter().map(|(place, _)| *place));
            }
            stood.push(Stood {
                calls: here,
                ours: made.len(),
                vendor: steps(&vendor_part, vendor_bus).len(),
                departs,
            });
        }
        let left = |view: &[Viewed], done: &BTreeSet<usize>| -> Vec<Viewed> {
            view.iter()
                .enumerate()
                .filter(|(place, _)| !done.contains(place))
                .map(|(_, viewed)| *viewed)
                .collect()
        };
        Self {
            ours: left(ours, &ours_done),
            vendor: left(vendor, &vendor_done),
            stood,
        }
    }

    /// The regions where ours is not what the pairs expect.
    pub fn departures(&self) -> usize {
        self.stood
            .iter()
            .filter(|stood| stood.departs.is_some())
            .count()
    }
}

/// Where `ours` is not `expected` first; none where it is.
fn departure(ours: &[Step], expected: &[Step]) -> Option<Departure> {
    let at = ours
        .iter()
        .zip(expected)
        .position(|(one, two)| !one.same(two))
        .unwrap_or_else(|| ours.len().min(expected.len()));
    let (ours, expected) = (ours.get(at).copied(), expected.get(at).copied());
    (ours.is_some() || expected.is_some()).then_some(Departure { at, ours, expected })
}

#[cfg(test)]
mod tests;
