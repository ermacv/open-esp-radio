//! The time plane over the whole run: each place of time put by the access
//! plane's blocks ([`crate::blocks`]).
//!
//! A place of time lies after a number of accesses of its side's view.
//! Between two blocks the sides make the same accesses, one for one, so a
//! place there has its counterpart on the other side, as far from the run
//! of shared accesses' start: the two are compared ([`Place::same`]). A
//! block owns its places from its first access's to its last's, both
//! borders included: what a side asked of time in a block that parts is
//! reported with that block, counted, not compared. A place before the
//! first access and after the last is compared where no block borders it.
//!
//! What a declaration admits has left the views before they come here (a
//! departure's time between its first access and its last, a span's
//! whole): its time is its declaration's.

use std::collections::BTreeMap;

use oer_tools_analysis_journal_run::planes::{Place, Viewed, time_by_place};

use crate::blocks::Block;

/// A parting of time: the place on each side, after so many accesses of
/// its view, and what each asked there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parting {
    pub ours_after: usize,
    pub vendor_after: usize,
    pub ours: Vec<Viewed>,
    pub vendor: Vec<Viewed>,
}

/// The places of time a parted block owns on each side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InBlock {
    /// The block's number in its plane's report, from 1.
    pub number: usize,
    pub ours: usize,
    pub vendor: usize,
}

/// The time plane compared.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Compared {
    /// The places compared: where either side asked something of time
    /// between the blocks.
    pub compared: usize,
    /// Each place compared where the sides asked otherwise.
    pub partings: Vec<Parting>,
    /// Each block that owns a place of time, with its places.
    pub in_blocks: Vec<InBlock>,
}

/// The places of `places` from `from` to `to`, both included.
fn count(places: &BTreeMap<usize, Vec<Viewed>>, from: usize, to: usize) -> usize {
    places.range(from..=to).count()
}

/// The time planes of `ours` and `vendor` (views), put by `blocks`, the
/// access plane's blocks over the same views in their order, and compared
/// between them; `ours_accesses` the number of our view's accesses. Past
/// the last block the vendor's accesses are ours, one for one.
pub fn compare(
    (ours, vendor): (&[Viewed], &[Viewed]),
    ours_accesses: usize,
    blocks: &[Block],
) -> Compared {
    let (mut ours_places, mut vendor_places) = (time_by_place(ours), time_by_place(vendor));
    let mut compared = Compared::default();
    // Each run of shared accesses: where it begins on each side, its
    // length, and whether a block borders it before and after.
    let mut start = (0_usize, 0_usize);
    let mut bordered_before = false;
    let mut runs = Vec::with_capacity(blocks.len().saturating_add(1));
    for (number, block) in blocks.iter().enumerate() {
        runs.push((
            start,
            block.ours.start.saturating_sub(start.0),
            bordered_before,
            true,
        ));
        let (ours_in, vendor_in) = (
            count(&ours_places, block.ours.start, block.ours.end),
            count(&vendor_places, block.vendor.start, block.vendor.end),
        );
        if ours_in > 0 || vendor_in > 0 {
            compared.in_blocks.push(InBlock {
                number: number.saturating_add(1),
                ours: ours_in,
                vendor: vendor_in,
            });
        }
        start = (block.ours.end, block.vendor.end);
        bordered_before = true;
    }
    runs.push((
        start,
        ours_accesses.saturating_sub(start.0),
        bordered_before,
        false,
    ));
    for ((ours_start, vendor_start), length, before, after) in runs {
        let first = usize::from(before);
        let last = if after {
            length.checked_sub(1)
        } else {
            Some(length)
        };
        let Some(last) = last.filter(|last| *last >= first) else {
            continue;
        };
        for offset in first..=last {
            let (ours_after, vendor_after) = (
                ours_start.saturating_add(offset),
                vendor_start.saturating_add(offset),
            );
            let place = Place {
                after: ours_after,
                first: ours_places.remove(&ours_after).unwrap_or_default(),
                second: vendor_places.remove(&vendor_after).unwrap_or_default(),
            };
            if place.first.is_empty() && place.second.is_empty() {
                continue;
            }
            compared.compared = compared.compared.saturating_add(1);
            if !place.same() {
                compared.partings.push(Parting {
                    ours_after,
                    vendor_after,
                    ours: place.first,
                    vendor: place.second,
                });
            }
        }
    }
    compared
}

#[cfg(test)]
mod tests;
