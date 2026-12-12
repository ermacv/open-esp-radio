//! The comparison of kind "same result": a span is one call of a procedure
//! that departs from the vendor's order but not from its result, marked on
//! each side ([`Mark::SpanBegan`], [`Mark::SpanEnded`]). Inside a span
//! neither plane is compared: each side's are counted. At its end the
//! words written inside it are compared by their last values there. The
//! planes outside the spans are compared as before.
//!
//! The nth span of ours pairs with the nth of the vendor's. Where the
//! counts differ, nothing pairs, and the planes are compared whole.

use core::ops::Range;

use oer_tools_analysis_journal_run::planes::{Mark, Planed, Time, Viewed};
use oer_tools_test_journal::{Direction, Entry, Region};

/// The vendor's function whose calls are the spans: the TX DC search
/// through the power detector, in whose place ours runs
/// `tx_dc_pwdet_search` (the PHY's `Span::TxDcPowerDetector`).
pub const FUNCTION: &str = "phy_txdc_cal_pwdet_new";

/// The span's name, as the PHY names it.
pub const NAME: &str = "TxDcPowerDetector";

/// What one side did inside one span: its accesses and its time, counted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub writes: usize,
    pub reads: usize,
    /// Waits for a device, and their samples.
    pub waits: usize,
    pub samples: u64,
    /// Holds and timer's waits.
    pub holds: usize,
}

/// A word written inside a span, by its last value there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Written {
    pub region: Region,
    pub offset: usize,
    pub value: u32,
}

/// One side's span: the record's entries it covers, its counts, and the
/// words written in it, each once, by its last value, in the order of
/// their first write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Side {
    pub entries: Range<usize>,
    pub counts: Counts,
    pub written: Vec<Written>,
}

/// A word whose values at a pair's end differ: none where a side did not
/// write it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parted {
    pub region: Region,
    pub offset: usize,
    pub ours: Option<u32>,
    pub vendor: Option<u32>,
}

/// A pair of spans and how their states at the end compare.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pair {
    pub ours: Side,
    pub vendor: Side,
    /// The words written on either side.
    pub words: usize,
    /// The words whose values differ, in the order of the vendor's first
    /// writes, then ours.
    pub parted: Vec<Parted>,
}

/// A case's spans.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Spans {
    /// The two sides' spans, paired in their order.
    Paired(Vec<Pair>),
    /// The sides marked unequal counts of spans: nothing is paired.
    Unpaired { ours: usize, vendor: usize },
}

impl Spans {
    /// The spans of two sides' records and their views.
    pub fn of(
        (ours, ours_view): (&[Entry<Mark>], &[Viewed]),
        (vendor, vendor_view): (&[Entry<Mark>], &[Viewed]),
    ) -> Self {
        let ours = sides(ours, ours_view);
        let vendor = sides(vendor, vendor_view);
        if ours.len() != vendor.len() {
            return Self::Unpaired {
                ours: ours.len(),
                vendor: vendor.len(),
            };
        }
        Self::Paired(
            ours.into_iter()
                .zip(vendor)
                .map(|(ours, vendor)| pair(ours, vendor))
                .collect(),
        )
    }

    /// The view outside `side`'s spans, as the planes compare it: the
    /// whole view where nothing pairs.
    pub fn outside(&self, view: &[Viewed], side: impl Fn(&Pair) -> &Side) -> Vec<Viewed> {
        let pairs = match self {
            Self::Paired(pairs) => pairs,
            Self::Unpaired { .. } => return view.to_vec(),
        };
        view.iter()
            .filter(|viewed| {
                !pairs
                    .iter()
                    .any(|pair| side(pair).entries.contains(&viewed.at))
            })
            .copied()
            .collect()
    }

    /// Whether every pair's state at its end is the same and the counts
    /// paired.
    pub fn same(&self) -> bool {
        match self {
            Self::Paired(pairs) => pairs.iter().all(|pair| pair.parted.is_empty()),
            Self::Unpaired { .. } => false,
        }
    }
}

/// The entries each span of `entries` covers, from its beginning mark to
/// its ending one, or to the record's end where none ends it. Neither
/// side nests a span: the machine marks a call's return before the next
/// call, and ours is marked by one procedure that does not call itself.
fn ranges(entries: &[Entry<Mark>]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut began = None;
    for (at, entry) in entries.iter().enumerate() {
        match (entry, began) {
            (Entry::Mark(Mark::SpanBegan), None) => began = Some(at),
            (Entry::Mark(Mark::SpanEnded), Some(start)) => {
                ranges.push(start..at.saturating_add(1));
                began = None;
            }
            _ => {}
        }
    }
    if let Some(start) = began {
        ranges.push(start..entries.len());
    }
    ranges
}

/// Each span of a side's record `entries` with `view`, the view of it.
fn sides(entries: &[Entry<Mark>], view: &[Viewed]) -> Vec<Side> {
    ranges(entries)
        .into_iter()
        .map(|range| {
            let mut written: Vec<Written> = Vec::new();
            for entry in entries.get(range.clone()).unwrap_or_default() {
                let Entry::Access(access) = entry else {
                    continue;
                };
                if access.direction != Direction::Write {
                    continue;
                }
                match written
                    .iter_mut()
                    .find(|word| word.region == access.region && word.offset == access.offset)
                {
                    Some(word) => word.value = access.value,
                    None => written.push(Written {
                        region: access.region,
                        offset: access.offset,
                        value: access.value,
                    }),
                }
            }
            let mut counts = Counts::default();
            for viewed in view.iter().filter(|viewed| range.contains(&viewed.at)) {
                match viewed.entry {
                    Planed::Access(access) => match access.direction {
                        Direction::Write => counts.writes = counts.writes.saturating_add(1),
                        Direction::Read => counts.reads = counts.reads.saturating_add(1),
                    },
                    Planed::Time(Time::Wait { .. }) => {
                        counts.waits = counts.waits.saturating_add(1);
                        counts.samples = counts.samples.saturating_add(u64::from(viewed.samples));
                    }
                    Planed::Time(Time::Hold(_) | Time::Timer(_)) => {
                        counts.holds = counts.holds.saturating_add(1);
                    }
                    Planed::Time(Time::Unplaced(_)) => {}
                }
            }
            Side {
                entries: range,
                counts,
                written,
            }
        })
        .collect()
}

/// Two sides' spans, their states at the end compared.
fn pair(ours: Side, vendor: Side) -> Pair {
    let value = |side: &Side, region: Region, offset: usize| {
        side.written
            .iter()
            .find(|word| word.region == region && word.offset == offset)
            .map(|word| word.value)
    };
    let mut words = 0_usize;
    let mut parted = Vec::new();
    let only_ours = ours
        .written
        .iter()
        .filter(|word| value(&vendor, word.region, word.offset).is_none());
    for word in vendor.written.iter().chain(only_ours) {
        words = words.saturating_add(1);
        let (one, other) = (
            value(&ours, word.region, word.offset),
            value(&vendor, word.region, word.offset),
        );
        if one != other {
            parted.push(Parted {
                region: word.region,
                offset: word.offset,
                ours: one,
                vendor: other,
            });
        }
    }
    Pair {
        ours,
        vendor,
        words,
        parted,
    }
}

#[cfg(test)]
mod tests;
