//! An entry's record by procedure: the vendor's run marks each call its
//! parent function makes ([`Mark::Called`]), and the two sides' writes,
//! where they are the same in order and value, carry those starts onto our
//! record. Each entry of a record belongs to the procedure of the write
//! that follows it (a read before a write is the read of its procedure);
//! the entries after the last write belong to the last procedure.

use std::collections::BTreeMap;

use oer_tools_analysis_journal_run::planes::{self, Mark, Planed, Time};
use oer_tools_test_journal::{Access, Direction, Entry, Region};

/// What one side asked in one procedure.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tally {
    pub writes: u32,
    pub reads: u32,
    /// Polls begun (ours, through its counter: each a measurement whose
    /// readiness it waits for).
    pub polls: u32,
    /// Reads of the words our side polls anywhere in the entry.
    pub polled_word_reads: u32,
    /// Holds by their length in microseconds: how many of each.
    pub holds: BTreeMap<u64, u32>,
    /// Waits for a device the view places, and their samples.
    pub waits: u32,
    pub samples: u32,
}

impl Tally {
    /// The holds' sum in microseconds.
    pub fn held(&self) -> u64 {
        self.holds
            .iter()
            .map(|(&micros, &count)| micros.saturating_mul(u64::from(count)))
            .sum()
    }
}

/// One procedure: the vendor's function its parent called (none: before
/// the parent's first call), and each side's tally.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Procedure {
    pub called: Option<u32>,
    pub ours: Tally,
    pub vendor: Tally,
}

/// The entry by procedure, or where it cannot be: the write at which the
/// two sides' writes part before the last procedure's start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Procedures {
    Split(Vec<Procedure>),
    /// The writes part at this index (of the writes), before the start of a
    /// procedure: our record's procedures are not established.
    WritesPart(usize),
}

fn write(entry: &Entry<Mark>) -> Option<(Region, usize, u32)> {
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

/// For each entry, the number of writes before the next write at or after
/// it: the index of the write that entry belongs with.
fn next_write(entries: &[Entry<Mark>]) -> Vec<usize> {
    let mut writes: usize = 0;
    entries
        .iter()
        .map(|entry| {
            let at = writes;
            if write(entry).is_some() {
                writes = writes.saturating_add(1);
            }
            at
        })
        .collect()
}

/// The words `entries` polls: the first read after each poll's start.
fn polled_words(entries: &[Entry<Mark>]) -> Vec<(Region, usize)> {
    let mut words = Vec::new();
    let mut began = false;
    for entry in entries {
        match entry {
            Entry::Mark(Mark::PollBegan) => began = true,
            Entry::Access(access) if began && access.direction == Direction::Read => {
                if !words.contains(&(access.region, access.offset)) {
                    words.push((access.region, access.offset));
                }
                began = false;
            }
            _ => {}
        }
    }
    words
}

/// `entries` tallied into procedures, each entry by the index of its write
/// (`writes`) against the procedures' first writes (`starts`).
fn tally(entries: &[Entry<Mark>], starts: &[usize], words: &[(Region, usize)]) -> Vec<Tally> {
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
            Entry::Mark(Mark::PollBegan) => tally.polls = tally.polls.saturating_add(1),
            Entry::Mark(_) => {}
        }
    }
    for viewed in planes::view(entries) {
        let Some(tally) = tallies.get_mut(procedure(viewed.at)) else {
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
    for entry in vendor {
        match entry {
            Entry::Mark(Mark::Called(target)) => {
                starts.push(writes);
                called.push(Some(*target));
            }
            entry if write(entry).is_some() => writes = writes.saturating_add(1),
            _ => {}
        }
    }
    let last = starts.last().copied().unwrap_or(0);
    let ours_writes: Vec<_> = ours.iter().filter_map(write).collect();
    let vendor_writes: Vec<_> = vendor.iter().filter_map(write).collect();
    if let Some(parted) = (0..last).find(|&at| ours_writes.get(at) != vendor_writes.get(at)) {
        return Procedures::WritesPart(parted);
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
