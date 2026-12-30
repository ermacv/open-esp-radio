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
//! A call whose operation ours makes before the compared part ([`crate::pairs::Before`]) is
//! expected to have nothing of ours in its region; the pair's expectation over its steps is held
//! against what ours made before that part, all of it.
//!
//! A region that holds leaves both views, and the planes compare the rest. A
//! region that does not stays: its accesses part as any other, and the
//! report names the first step where ours is not the expectation.

use std::{
    collections::BTreeSet,
    ops::{Range, RangeInclusive},
};

use oer_analysis_journal_run::planes::{Planed, Viewed};
use oer_portable_machine_model::{Direction, EntryIndex};
use oer_portable_values_address_space::{Address, Image, Offset};

use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::ReadWrite;

use crate::{
    blocks::{self, Block, Item, Plane},
    pairs::{Bus, Departure, End, Extent, Step, found_at, matched},
    registration::State,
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
        let last = blocks.iter().rfind(inside).or(before);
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
/// `calls` what its pair expects, elsewhere the vendor's own steps. A call made
/// inside another's is taken first, and the other's pair expects over what that
/// one expects.
fn expected(part: &[(usize, Viewed)], bus: &Bus, calls: &[Extent]) -> Vec<Step> {
    let mut out = Vec::new();
    let mut rest = part;
    while let Some(((_, viewed), behind)) = rest.split_first() {
        let Some(call) = calls.iter().find(|call| call.holds(viewed.at)) else {
            out.extend(bus.step(viewed));
            rest = behind;
            continue;
        };
        let made = rest.partition_point(|(_, viewed)| call.holds(viewed.at));
        let (made, behind) = rest.split_at_checked(made).unwrap_or((rest, &[]));
        if call.before.is_none() {
            let inside: Vec<Extent> = calls
                .iter()
                .filter(|other| call.encloses(other))
                .copied()
                .collect();
            out.extend(call.pair.expected.of(&expected(made, bus, &inside)));
        }
        rest = behind;
    }
    out
}

/// The entries of each side's record that a pair leaves to ours: a procedure's own steps, compared
/// by what they leave.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Own {
    pub ours: Vec<RangeInclusive<EntryIndex>>,
    pub vendor: Vec<RangeInclusive<EntryIndex>>,
}

/// The vendor's entries of `call` in whose place its pair has steps of ours's own; none for
/// a pair that has none. They begin with the call; what the pair expects behind them stands
/// for as many of the vendor's last steps.
fn own_of(
    call: &Extent,
    part: &[(usize, Viewed)],
    bus: &Bus,
) -> Option<RangeInclusive<EntryIndex>> {
    let made: Vec<(EntryIndex, Step)> = part
        .iter()
        .filter(|(_, viewed)| call.holds(viewed.at))
        .filter_map(|(_, viewed)| bus.step(viewed).map(|step| (viewed.at, step)))
        .collect();
    let steps: Vec<Step> = made.iter().map(|(_, step)| *step).collect();
    let expected = call.pair.expected.of(&steps);
    let [Step::Own, rest @ ..] = expected.as_slice() else {
        return None;
    };
    let behind = rest
        .iter()
        .filter(|step| !matches!(step, Step::Ends(_)))
        .count();
    let last = made.len().checked_sub(behind)?.checked_sub(1)?;
    Some(made.first()?.0..=made.get(last)?.0)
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
    /// Where ours makes them, if before the compared part.
    pub place: Option<&'static crate::pairs::Before>,
}

/// A word of the hardware's that a held call leaves as each side's own last read of it found it
/// ([`End::Found`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Found {
    pub region: oer_portable_machine_model::Region,
    pub offset: Offset,
    pub ours: u32,
    pub vendor: u32,
}

/// The words that `expected` says are left as they were found, by the last read of each side's steps.
fn found(expected: &[Step], ours: &[Step], vendor: &[Step]) -> Vec<Found> {
    let last = |steps: &[Step], region, offset| {
        steps
            .iter()
            .rev()
            .find_map(|step| found_at(step, region, offset))
    };
    expected
        .iter()
        .filter_map(|step| match *step {
            Step::Ends(End::Found { region, offset, .. }) => Some(Found {
                region,
                offset,
                ours: last(ours, region, offset)?,
                vendor: last(vendor, region, offset)?,
            }),
            _ => None,
        })
        .collect()
}

/// The pairs' calls compared, and what of each view is left to the planes.
pub struct Standing {
    pub stood: Vec<Stood>,
    pub ours: Vec<Viewed>,
    pub vendor: Vec<Viewed>,
    pub own: Own,
    /// What the calls that hold leave of the hardware's, in the record's order: the last of a word is what it holds,
    /// where nothing changes it behind them.
    pub found: Vec<Found>,
}

impl Standing {
    /// `before`, what ours made ahead of its compared part, held against the calls of `extents`
    /// whose operation stands there, the vendor's steps read from its whole record's `steps_of` a
    /// call; none where there is no such call.
    pub fn made_before(
        before: &[Step],
        extents: &[Extent],
        steps_of: impl Fn(&Extent) -> Vec<Step>,
    ) -> Option<Stood> {
        let calls: Vec<Extent> = extents
            .iter()
            .filter(|call| call.before.is_some())
            .copied()
            .collect();
        if calls.is_empty() {
            return None;
        }
        let vendor: Vec<Vec<Step>> = calls.iter().map(steps_of).collect();
        let expected: Vec<Step> = calls
            .iter()
            .zip(&vendor)
            .flat_map(|(call, steps)| call.pair.expected.of(steps))
            .collect();
        Some(Stood {
            ours: before.len(),
            vendor: vendor.iter().map(Vec::len).sum(),
            departs: matched(before, &expected).err().map(|departs| *departs),
            place: calls.iter().find_map(|call| call.before),
            calls,
        })
    }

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
        let parted = blocks::blocks(&our_items, &vendor_items, calls);
        let accesses = accesses(&vendor_items, extents);
        let mut stood = Vec::new();
        let mut own = Own::default();
        let mut left_found = Vec::new();
        let (mut ours_done, mut vendor_done) = (BTreeSet::new(), BTreeSet::new());
        for region in regions(&parted, &accesses) {
            let (our_part, vendor_part) = (part(ours, &region.ours), part(vendor, &region.vendor));
            let here: Vec<Extent> = extents
                .iter()
                .zip(&accesses)
                .filter(|(_, call)| {
                    region.vendor.start <= call.start && call.end <= region.vendor.end
                })
                .map(|(extent, _)| *extent)
                .collect();
            let made: Vec<(EntryIndex, Step)> = our_part
                .iter()
                .filter_map(|(_, viewed)| ours_bus.step(viewed).map(|step| (viewed.at, step)))
                .collect();
            let steps_made: Vec<Step> = made.iter().map(|(_, step)| *step).collect();
            let expected = expected(&vendor_part, vendor_bus, &here);
            let departs = match matched(&steps_made, &expected) {
                Ok(ranges) => {
                    left_found.extend(found(
                        &expected,
                        &steps_made,
                        &steps(&vendor_part, vendor_bus),
                    ));
                    ours_done.extend(our_part.iter().map(|(place, _)| *place));
                    vendor_done.extend(vendor_part.iter().map(|(place, _)| *place));
                    own.ours.extend(ranges.into_iter().filter_map(|range| {
                        let made = made.get(range)?;
                        Some(made.first()?.0..=made.last()?.0)
                    }));
                    own.vendor.extend(
                        here.iter()
                            .filter_map(|call| own_of(call, &vendor_part, vendor_bus)),
                    );
                    None
                }
                Err(departs) => Some(*departs),
            };
            stood.push(Stood {
                calls: here,
                ours: made.len(),
                vendor: steps(&vendor_part, vendor_bus).len(),
                departs,
                place: None,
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
            own,
            found: left_found,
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

/// `state`, the vendor's at its end, as it would be had each call of `calls` whose operation ours
/// makes before the compared part been made there in the vendor's run too, by what its pair expects of ours: a word or an
/// analog register that such a call wrote holds what another of `steps` wrote last; where none did, what the
/// pairs' expectations write there last; and where they write nothing, what stood in `start`, the
/// vendor's at its beginning. `steps` are the vendor's record's, each with its entry.
pub fn reordered(
    mut state: State,
    start: &State,
    steps: &[(EntryIndex, Step)],
    calls: &[Extent],
) -> State {
    let calls: Vec<&Extent> = calls.iter().filter(|call| call.before.is_some()).collect();
    let within = |call: &Extent| {
        steps
            .iter()
            .filter(|(at, _)| call.holds(*at))
            .map(|(_, step)| *step)
            .collect::<Vec<_>>()
    };
    let moved: Vec<Step> = calls.iter().flat_map(|call| within(call)).collect();
    let expected: Vec<Step> = calls
        .iter()
        .flat_map(|call| call.pair.expected.of(&within(call)))
        .collect();
    let others: Vec<Step> = steps
        .iter()
        .filter(|(at, _)| !calls.iter().any(|call| call.holds(*at)))
        .map(|(_, step)| *step)
        .collect();
    // What a place that the calls wrote holds at the end; none where they did not write it.
    let ends = |of: &dyn Fn(&Step) -> Option<u32>, stood: Option<u32>| {
        let last = |steps: &[Step]| steps.iter().rev().find_map(of);
        let written = last(&moved)?;
        let behind = last(&others).or_else(|| last(&expected)).or(stood)?;
        Some((written, behind))
    };
    for (memory, (region, words)) in state.memories.iter_mut().enumerate() {
        for (index, word) in words.iter_mut().enumerate() {
            let written = |step: &Step| match step {
                Step::Access(access)
                    if access.direction == Direction::Write
                        && access.region == *region
                        && access.offset.get() as usize == index.saturating_mul(4) =>
                {
                    Some(access.value)
                }
                _ => None,
            };
            let stood = start
                .memories
                .get(memory)
                .and_then(|(_, words)| words.get(index))
                .copied();
            if let Some((moved, behind)) = ends(&written, stood) {
                // The bits that the word does not hold as they were written stay as it holds them.
                let kept = moved ^ *word;
                *word = behind & !kept | *word & kept;
            }
        }
    }
    for (address, byte) in &mut state.analog {
        let written = |step: &Step| match step {
            Step::Command(command)
                if command.direction == ReadWrite::Write && command.address == *address =>
            {
                Some(u32::from(command.byte))
            }
            _ => None,
        };
        let stood = start
            .analog
            .iter()
            .find(|(at, _)| at == address)
            .map(|(_, byte)| u32::from(*byte));
        if let Some((_, behind)) = ends(&written, stood) {
            *byte = behind.to_le_bytes()[0];
        }
    }
    state
}

#[cfg(test)]
mod tests;
