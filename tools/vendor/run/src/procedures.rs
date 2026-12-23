//! An entry's record by procedure: the vendor's run marks each call its
//! parent function makes ([`Mark::Called`]), and the two sides' writes,
//! where they are the same in order and value, carry those starts onto our
//! record. Each entry of a record belongs to the procedure of the write
//! that follows it (a read before a write is the read of its procedure);
//! the entries after the last write belong to the last procedure. The
//! writes inside a span of kind "same result" ([`Mark::SpanBegan`] to
//! [`Mark::SpanEnded`]) are not compared and carry no start: the span is
//! compared by its state at its end, and its writes are tallied in the
//! procedure of the first write after it.

use std::collections::BTreeMap;

use oer_analysis_journal_run::planes::{self, Mark, Planed, Time};
use oer_portable_machine_model::{Access, Direction, Entry, EntryIndex, Region, RunDuration};
use oer_portable_values_address_space::{Address, Image, Offset};

/// What one side asked in one procedure.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tally {
    pub writes: u32,
    pub reads: u32,
    /// Polls ended (ours, through its tally: each a measurement whose
    /// readiness it waits for).
    pub polls: u32,
    /// Reads of the words our side polls anywhere in the entry.
    pub polled_word_reads: u32,
    /// Holds by their length in microseconds: how many of each.
    pub holds: BTreeMap<RunDuration, u32>,
    /// Waits for a device the view places, and their samples.
    pub waits: u32,
    pub samples: u32,
}

impl Tally {
    /// The holds' sum.
    pub fn held(&self) -> RunDuration {
        RunDuration::from_micros(
            self.holds
                .iter()
                .map(|(&asked, &count)| asked.as_micros().saturating_mul(u64::from(count)))
                .fold(0, u64::saturating_add),
        )
    }
}

/// One procedure: the vendor's function its parent called (none: before
/// the parent's first call), and each side's tally.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Procedure {
    pub called: Option<Address<Image>>,
    pub ours: Tally,
    pub vendor: Tally,
}

/// The entry by procedure, or where it cannot be: the write at which the
/// two sides' writes part before the last procedure's start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Procedures {
    Split(Vec<Procedure>),
    /// The writes part before the start of a procedure: our record's
    /// procedures are not established.
    WritesPart(WritesParted),
}

/// Where the two sides' writes part: the index of the write (of the
/// writes), the vendor's procedure it falls in (the function its parent
/// called last before it; none: before the first call; ours is the same,
/// its writes before it the vendor's), and each side's writes around it,
/// each by its record entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WritesParted {
    pub at: usize,
    pub called: Option<Address<Image>>,
    pub ours: Vec<(EntryIndex, Access)>,
    pub vendor: Vec<(EntryIndex, Access)>,
}

/// The compared writes of `entries` from write `at - AROUND` to write
/// `at + AROUND`, each by its record entry.
fn writes_around(entries: &[Entry<Mark>], at: usize) -> Vec<(EntryIndex, Access)> {
    let around = oer_analysis_journal_run::report::AROUND;
    compared_writes(entries)
        .into_iter()
        .skip(at.saturating_sub(around))
        .take(at.min(around).saturating_add(around).saturating_add(1))
        .collect()
}

/// For each entry of `entries`, whether it is a write the split compares:
/// a write outside every span.
fn compared(entries: &[Entry<Mark>]) -> Vec<bool> {
    let mut inside = false;
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Mark(Mark::SpanBegan) => {
                inside = true;
                false
            }
            Entry::Mark(Mark::SpanEnded) => {
                inside = false;
                false
            }
            entry => !inside && write(entry).is_some(),
        })
        .collect()
}

/// The writes of `entries` the split compares, each by its record entry.
fn compared_writes(entries: &[Entry<Mark>]) -> Vec<(EntryIndex, Access)> {
    entries
        .iter()
        .zip(compared(entries))
        .enumerate()
        .filter_map(|(at, (entry, counted))| match entry {
            Entry::Access(access) if counted => Some((EntryIndex::new(at), *access)),
            _ => None,
        })
        .collect()
}

fn write(entry: &Entry<Mark>) -> Option<(Region, Offset, u32)> {
    match entry {
        Entry::Access(Access {
            region,
            offset,
            direction: Direction::Write,
            value,
            ..
        }) => Some((*region, *offset, *value)),
        _ => None,
    }
}

/// For each entry, the number of compared writes before the next compared
/// write at or after it: the index of the write that entry belongs with.
fn next_write(entries: &[Entry<Mark>]) -> Vec<usize> {
    let mut writes: usize = 0;
    compared(entries)
        .into_iter()
        .map(|counted| {
            let at = writes;
            if counted {
                writes = writes.saturating_add(1);
            }
            at
        })
        .collect()
}

/// The words `entries` polls: of each poll that ended, the first of its reads,
/// counted back from its end.
fn polled_words(entries: &[Entry<Mark>]) -> Vec<(Region, Offset)> {
    let mut words = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        let Entry::Mark(Mark::Polled { reads, .. }) = entry else {
            continue;
        };
        let polled = entries
            .iter()
            .take(at)
            .rev()
            .filter_map(|entry| match entry {
                Entry::Access(access) if access.direction == Direction::Read => {
                    Some((access.region, access.offset))
                }
                _ => None,
            })
            .take(usize::try_from(*reads).unwrap_or(usize::MAX))
            .last();
        if let Some(word) = polled
            && !words.contains(&word)
        {
            words.push(word);
        }
    }
    words
}

/// `entries` tallied into procedures, each entry by the index of its write
/// (`writes`) against the procedures' first writes (`starts`).
fn tally(entries: &[Entry<Mark>], starts: &[usize], words: &[(Region, Offset)]) -> Vec<Tally> {
    let mut tallies = vec![Tally::default(); starts.len()];
    let of = next_write(entries);
    let procedure = |at: usize| {
        let write = of.get(at).copied().unwrap_or(0);
        starts
            .partition_point(|&start| start <= write)
            .saturating_sub(1)
    };
    for (at, entry) in entries.iter().enumerate() {
        let Some(tally) = tallies.get_mut(procedure(at)) else {
            continue;
        };
        match entry {
            Entry::Access(access) if access.direction == Direction::Write => {
                tally.writes = tally.writes.saturating_add(1)
            }
            Entry::Access(access) => {
                tally.reads = tally.reads.saturating_add(1);
                if words.contains(&(access.region, access.offset)) {
                    tally.polled_word_reads = tally.polled_word_reads.saturating_add(1);
                }
            }
            Entry::Mark(Mark::Polled { .. }) => tally.polls = tally.polls.saturating_add(1),
            Entry::Mark(_) | Entry::Fence(_) | Entry::Asked(_) => {}
        }
    }
    for viewed in planes::view(entries) {
        let Some(tally) = tallies.get_mut(procedure(viewed.at.get())) else {
            continue;
        };
        match viewed.entry {
            Planed::Time(Time::Hold(micros)) => {
                let count = tally.holds.entry(micros).or_default();
                *count = count.saturating_add(1);
            }
            Planed::Time(Time::Wait { .. }) => {
                tally.waits = tally.waits.saturating_add(1);
                tally.samples = tally.samples.saturating_add(viewed.samples);
            }
            Planed::Time(_) | Planed::Access(_) => {}
        }
    }
    tallies
}

/// Our record (`ours`) and the vendor's (`vendor`), each from its entry's
/// start, by the procedures the vendor's call marks begin.
pub fn split(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> Procedures {
    // Each procedure's first write, on the vendor's side: the writes before
    // its call's mark.
    let mut starts = vec![0];
    let mut called = vec![None];
    let mut writes: usize = 0;
    for (entry, counted) in vendor.iter().zip(compared(vendor)) {
        match entry {
            Entry::Mark(Mark::Called(target)) => {
                starts.push(writes);
                called.push(Some(*target));
            }
            _ if counted => writes = writes.saturating_add(1),
            _ => {}
        }
    }
    let last = starts.last().copied().unwrap_or(0);
    let values = |entries: &[Entry<Mark>]| -> Vec<(Region, Offset, u32)> {
        compared_writes(entries)
            .iter()
            .filter_map(|(_, access)| write(&Entry::Access(*access)))
            .collect()
    };
    let (ours_writes, vendor_writes) = (values(ours), values(vendor));
    if let Some(at) = (0..last).find(|&at| ours_writes.get(at) != vendor_writes.get(at)) {
        let procedure = starts
            .partition_point(|&start| start <= at)
            .saturating_sub(1);
        return Procedures::WritesPart(WritesParted {
            at,
            called: called.get(procedure).copied().flatten(),
            ours: writes_around(ours, at),
            vendor: writes_around(vendor, at),
        });
    }
    let words = polled_words(ours);
    let ours = tally(ours, &starts, &words);
    let vendor = tally(vendor, &starts, &words);
    Procedures::Split(
        called
            .into_iter()
            .zip(ours.into_iter().zip(vendor))
            .map(|(called, (ours, vendor))| Procedure {
                called,
                ours,
                vendor,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests;
