//! The comparison of kind "same result": a span is one call of a procedure
//! that departs from the vendor's order but not from its result, marked on
//! each side ([`Mark::SpanBegan`], [`Mark::SpanEnded`]). Inside a span
//! neither plane is compared: each side's are counted. At its end the
//! words written inside it are compared by their last values there, and
//! the analog registers its device models changed between its edges by
//! their values at its end. The planes outside the spans are compared as
//! before.
//!
//! The nth span of ours pairs with the nth of the vendor's. Where the
//! counts differ, nothing pairs, and the planes are compared whole.

use core::ops::Range;
use oer_portable_values_address_space::Offset;

use oer_analysis_journal_run::planes::{Mark, Planed, Time, Viewed};
use oer_portable_machine_model::{Direction, Entry, Region};
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;

/// The device models' analog registers written behind the bus, each with
/// its last byte, as a span's edge takes them.
pub type Analog = Vec<(Address, u8)>;

/// One side's record: its entries, their view, and the models' analog
/// registers at each span's edge, in the edges' order.
#[derive(Clone, Copy)]
pub struct Record<'r> {
    pub entries: &'r [Entry<Mark>],
    pub view: &'r [Viewed],
    pub edges: &'r [Analog],
}

/// The edges of spans marked in `entries`: the state taken at an edge
/// is the edge's by this count.
pub fn edges_in(entries: &[Entry<Mark>]) -> usize {
    entries
        .iter()
        .filter(|entry| matches!(entry, Entry::Mark(Mark::SpanBegan | Mark::SpanEnded)))
        .count()
}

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
    pub offset: Offset,
    pub value: u32,
}

/// The models' analog registers at a span's two edges.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Edges {
    Taken {
        began: Analog,
        ended: Analog,
    },
    /// The record ends inside the span, or no state was taken at an edge.
    Missing,
}

/// One side's span: the record's entries it covers, its counts, the
/// words written in it, each once, by its last value, in the order of
/// their first write, and the analog registers at its edges.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Side {
    pub entries: Range<usize>,
    pub counts: Counts,
    pub written: Vec<Written>,
    pub edges: Edges,
}

/// An analog register whose bytes at a pair's end differ: none where a
/// side's models hold no byte of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnalogParted {
    pub address: Address,
    pub ours: Option<u8>,
    pub vendor: Option<u8>,
}

/// How a pair's analog registers at its end compare.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnalogEnd {
    /// The registers either side's models changed between the span's
    /// edges, and those whose bytes at the end differ.
    Compared {
        changed: usize,
        parted: Vec<AnalogParted>,
    },
    /// A side's edges were not both taken: nothing to compare.
    Missing,
}

/// A word whose values at a pair's end differ: none where a side did not
/// write it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parted {
    pub region: Region,
    pub offset: Offset,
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
    pub analog: AnalogEnd,
}

impl Pair {
    /// Whether its state at its end is the same: every word and every
    /// analog register.
    pub fn same(&self) -> bool {
        self.parted.is_empty()
            && matches!(&self.analog, AnalogEnd::Compared { parted, .. } if parted.is_empty())
    }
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
    /// The spans of two sides' records.
    pub fn of(ours: Record<'_>, vendor: Record<'_>) -> Self {
        let ours = sides(ours);
        let vendor = sides(vendor);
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
                    .any(|pair| side(pair).entries.contains(&viewed.at.get()))
            })
            .copied()
            .collect()
    }

    /// Whether every pair's state at its end is the same and the counts
    /// paired.
    pub fn same(&self) -> bool {
        match self {
            Self::Paired(pairs) => pairs.iter().all(Pair::same),
            Self::Unpaired { .. } => false,
        }
    }
}

/// A span found in a record: the entries it covers, and the count of
/// edges before each of its marks (none where the record ends inside it).
#[derive(Clone, Debug, Eq, PartialEq)]
struct Found {
    entries: Range<usize>,
    began: usize,
    ended: Option<usize>,
}

/// Each span of `entries`, from its beginning mark to its ending one, or
/// to the record's end where none ends it. Neither side nests a span: the
/// machine marks a call's return before the next call, and ours is marked
/// by one procedure that does not call itself.
fn ranges(entries: &[Entry<Mark>]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut began = None;
    let mut edges: usize = 0;
    for (at, entry) in entries.iter().enumerate() {
        let edge = edges;
        match (entry, began) {
            (Entry::Mark(Mark::SpanBegan), None) => began = Some((at, edge)),
            (Entry::Mark(Mark::SpanEnded), Some((start, first))) => {
                found.push(Found {
                    entries: start..at.saturating_add(1),
                    began: first,
                    ended: Some(edge),
                });
                began = None;
            }
            _ => {}
        }
        if matches!(entry, Entry::Mark(Mark::SpanBegan | Mark::SpanEnded)) {
            edges = edges.saturating_add(1);
        }
    }
    if let Some((start, first)) = began {
        found.push(Found {
            entries: start..entries.len(),
            began: first,
            ended: None,
        });
    }
    found
}

/// Each span of a side's `record`.
fn sides(record: Record<'_>) -> Vec<Side> {
    let Record {
        entries,
        view,
        edges,
    } = record;
    ranges(entries)
        .into_iter()
        .map(|found| {
            let range = found.entries;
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
            for viewed in view
                .iter()
                .filter(|viewed| range.contains(&viewed.at.get()))
            {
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
                    Planed::Time(Time::Unplaced(_) | Time::Unended(_)) => {}
                }
            }
            let taken = found
                .ended
                .and_then(|ended| Some((edges.get(found.began)?, edges.get(ended)?)));
            Side {
                entries: range,
                counts,
                written,
                edges: taken.map_or(Edges::Missing, |(began, ended)| Edges::Taken {
                    began: began.clone(),
                    ended: ended.clone(),
                }),
            }
        })
        .collect()
}

/// Two sides' spans, their states at the end compared.
fn pair(ours: Side, vendor: Side) -> Pair {
    let value = |side: &Side, region: Region, offset: Offset| {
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
    let analog = analog(&ours.edges, &vendor.edges);
    Pair {
        ours,
        vendor,
        words,
        parted,
        analog,
    }
}

/// The byte `analog` holds at `address`.
fn byte(analog: &Analog, address: Address) -> Option<u8> {
    analog
        .iter()
        .find(|&&(at, _)| at == address)
        .map(|&(_, byte)| byte)
}

/// The analog registers either side's models changed between its span's
/// edges, compared by their bytes at the end.
fn analog(ours: &Edges, vendor: &Edges) -> AnalogEnd {
    let (
        Edges::Taken {
            began: ours_began,
            ended: ours_ended,
        },
        Edges::Taken {
            began: vendor_began,
            ended: vendor_ended,
        },
    ) = (ours, vendor)
    else {
        return AnalogEnd::Missing;
    };
    let mut changed: Vec<Address> = Vec::new();
    for (began, ended) in [(vendor_began, vendor_ended), (ours_began, ours_ended)] {
        for &(address, _) in ended.iter().chain(began.iter()) {
            if byte(began, address) != byte(ended, address) && !changed.contains(&address) {
                changed.push(address);
            }
        }
    }
    let parted = changed
        .iter()
        .filter_map(|&address| {
            let (one, other) = (byte(ours_ended, address), byte(vendor_ended, address));
            (one != other).then_some(AnalogParted {
                address,
                ours: one,
                vendor: other,
            })
        })
        .collect();
    AnalogEnd::Compared {
        changed: changed.len(),
        parted,
    }
}

#[cfg(test)]
mod tests;
