//! The record's two planes: a pure view over a run's whole record, which
//! keeps every entry and gives each one plane.
//!
//! - **Accesses:** every write, and every read that is not a sample of a
//!   wait. Compared exactly: order and values.
//! - **Time:** what the code asks of time. A hold (n µs, unconditional) is
//!   compared by its length; a wait for a device by its word, its bound
//!   (none for a wait without one) and how it ended. A wait's samples are
//!   counted and printed, never compared.
//!
//! A wait's first read stays an access: the code reads the word once
//! whatever the time; each read after it repeats the question "is it time
//! yet" and is a sample of the wait. Which reads are samples comes from
//! the code, never from the values:
//!
//! - ours: a settle the code begins ([`Mark::Settle`]) whose poll then ends
//!   ([`Mark::Polled`]) bounds a wait, and the reads between them of the
//!   word its first read reads are its samples; a settle no poll ends is a
//!   hold;
//! - the vendor's: a read the machine names a repeat of a load that changed
//!   nothing ([`Mark::Repeat`]) is a sample of the wait its earlier read of
//!   the same word began; `ets_delay_us(n)` is a hold ([`Mark::Delay`]).

use std::collections::BTreeMap;

use oer_tools_test_journal::{Access, Direction, Entry, Region};

/// A mark a run makes beside its accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    /// Ours: a settle begun, its limit in microseconds: a hold, or the
    /// bound of the poll that ends next.
    Settle(u32),
    /// Ours: the poll the last settle bounds ended after `reads` reads,
    /// ready or not.
    Polled { reads: u32, ready: bool },
    /// Ours: a timer's wait asked for these microseconds.
    Timer(u64),
    /// The vendor's: `ets_delay_us` asked for these microseconds.
    Delay(u32),
    /// The vendor's: the next read repeats a load that changed nothing.
    Repeat,
}

/// How a wait ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ended {
    /// The device answered ready.
    Ready,
    /// Its bound passed first.
    RanOut,
}

/// The word a wait reads: its block and its byte offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Word {
    pub region: Region,
    pub offset: usize,
}

/// An entry of the time plane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Time {
    /// A hold of these microseconds.
    Hold(u64),
    /// A timer's wait of these microseconds.
    Timer(u64),
    /// A wait for a device: the word, its bound in microseconds (none: no
    /// bound) and how it ended.
    Wait {
        word: Word,
        bound: Option<u32>,
        ended: Ended,
    },
    /// A mark no rule of the view places: shown, and compared as itself.
    Unplaced(Mark),
}

/// An entry of the view, of one plane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Planed {
    Access(Access),
    Time(Time),
}

/// One entry of the view: the index of the record's entry it stands for,
/// the entry, and for a wait its samples, which are not compared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Viewed {
    pub at: usize,
    pub entry: Planed,
    pub samples: u32,
}

/// The view of one run's whole record, in its order.
pub fn view(entries: &[Entry<Mark>]) -> Vec<Viewed> {
    let mut viewed = Vec::with_capacity(entries.len());
    let mut at = 0;
    while let Some(entry) = entries.get(at) {
        at = match *entry {
            Entry::Access(access) => vendor_access(entries, at, access, &mut viewed),
            Entry::Mark(Mark::Settle(micros)) => settle(entries, at, micros, &mut viewed),
            Entry::Mark(Mark::Delay(micros)) => {
                viewed.push(time(at, Time::Hold(u64::from(micros))));
                at.saturating_add(1)
            }
            Entry::Mark(Mark::Timer(micros)) => {
                viewed.push(time(at, Time::Timer(micros)));
                at.saturating_add(1)
            }
            Entry::Mark(mark @ (Mark::Polled { .. } | Mark::Repeat)) => {
                viewed.push(time(at, Time::Unplaced(mark)));
                at.saturating_add(1)
            }
        };
    }
    viewed
}

const fn time(at: usize, time: Time) -> Viewed {
    Viewed {
        at,
        entry: Planed::Time(time),
        samples: 0,
    }
}

const fn access(at: usize, access: Access) -> Viewed {
    Viewed {
        at,
        entry: Planed::Access(access),
        samples: 0,
    }
}

/// The word a read reads; none for a write.
const fn read_word(access: Access) -> Option<Word> {
    match access.direction {
        Direction::Read => Some(Word {
            region: access.region,
            offset: access.offset,
        }),
        Direction::Write => None,
    }
}

/// An access at `at`; a read that the vendor's repeats follow begins a wait
/// without a bound, whose repeats are its samples. The index after it.
fn vendor_access(
    entries: &[Entry<Mark>],
    at: usize,
    first: Access,
    viewed: &mut Vec<Viewed>,
) -> usize {
    viewed.push(access(at, first));
    let next = at.saturating_add(1);
    let Some(word) = read_word(first) else {
        return next;
    };
    let mut repeats = 0_u32;
    let mut cursor = next;
    while let (Some(Entry::Mark(Mark::Repeat)), Some(Entry::Access(read))) =
        (entries.get(cursor), entries.get(cursor.saturating_add(1)))
        && read_word(*read) == Some(word)
    {
        repeats = repeats.saturating_add(1);
        cursor = cursor.saturating_add(2);
    }
    if repeats > 0 {
        viewed.push(Viewed {
            at,
            entry: Planed::Time(Time::Wait {
                word,
                bound: None,
                ended: Ended::Ready,
            }),
            samples: repeats.saturating_add(1),
        });
    }
    cursor
}

/// Our settle at `at` of `micros`: a wait when a poll ends before the next
/// mark, else a hold. The index after it.
fn settle(entries: &[Entry<Mark>], at: usize, micros: u32, viewed: &mut Vec<Viewed>) -> usize {
    let start = at.saturating_add(1);
    let end = entries
        .get(start..)
        .and_then(|rest| {
            rest.iter()
                .position(|entry| matches!(entry, Entry::Mark(_)))
        })
        .map(|offset| start.saturating_add(offset));
    let Some((end, reads, ready)) = end.and_then(|end| match entries.get(end) {
        Some(Entry::Mark(Mark::Polled { reads, ready })) => Some((end, *reads, *ready)),
        _ => None,
    }) else {
        viewed.push(time(at, Time::Hold(u64::from(micros))));
        return start;
    };
    let mut word = None;
    for (index, entry) in entries.iter().enumerate().take(end).skip(start) {
        let Entry::Access(read) = *entry else {
            continue;
        };
        match (word, read_word(read)) {
            (None, Some(first)) => {
                word = Some(first);
                viewed.push(access(index, read));
                viewed.push(Viewed {
                    at: index,
                    entry: Planed::Time(Time::Wait {
                        word: first,
                        bound: Some(micros),
                        ended: if ready { Ended::Ready } else { Ended::RanOut },
                    }),
                    samples: reads,
                });
            }
            (Some(waited), Some(again)) if waited == again => {}
            _ => viewed.push(access(index, read)),
        }
    }
    if word.is_none() {
        viewed.push(time(at, Time::Unplaced(Mark::Settle(micros))));
        viewed.push(time(end, Time::Unplaced(Mark::Polled { reads, ready })));
    }
    end.saturating_add(1)
}

/// Whether an entry of the view is of the access plane.
pub const fn of_accesses(viewed: &Viewed) -> bool {
    matches!(viewed.entry, Planed::Access(_))
}

/// Where the access planes of two views part: its index in the plane and
/// each side's entry there (none where one side's plane ended).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parting {
    pub index: usize,
    pub ours: Option<Viewed>,
    pub vendor: Option<Viewed>,
}

/// The first access at which `ours` and `vendor` part; none when they made
/// the same accesses in the same order.
pub fn first_parting(ours: &[Viewed], vendor: &[Viewed]) -> Option<Parting> {
    let ours: Vec<Viewed> = ours
        .iter()
        .filter(|viewed| of_accesses(viewed))
        .copied()
        .collect();
    let vendor: Vec<Viewed> = vendor
        .iter()
        .filter(|viewed| of_accesses(viewed))
        .copied()
        .collect();
    let index = ours
        .iter()
        .zip(&vendor)
        .position(|(one, other)| one.entry != other.entry)
        .unwrap_or(ours.len().min(vendor.len()));
    let parting = Parting {
        index,
        ours: ours.get(index).copied(),
        vendor: vendor.get(index).copied(),
    };
    (parting.ours.is_some() || parting.vendor.is_some()).then_some(parting)
}

/// The time plane by place: each entry under the number of accesses made
/// before it, so that two sides whose accesses agree are compared where
/// each asked, and a wait one side does not show is a difference at its
/// place rather than a shift of every entry after it.
pub fn time_by_place(view: &[Viewed]) -> BTreeMap<usize, Vec<Viewed>> {
    let mut places: BTreeMap<usize, Vec<Viewed>> = BTreeMap::new();
    let mut accesses = 0_usize;
    for viewed in view {
        if of_accesses(viewed) {
            accesses = accesses.saturating_add(1);
        } else {
            places.entry(accesses).or_default().push(*viewed);
        }
    }
    places
}

/// One place of the time plane: the accesses before it and each side's
/// entries there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Place {
    pub after: usize,
    pub ours: Vec<Viewed>,
    pub vendor: Vec<Viewed>,
}

impl Place {
    /// Whether the two sides asked the same of time here: the entries
    /// compared, their samples not.
    pub fn same(&self) -> bool {
        self.ours.len() == self.vendor.len()
            && self
                .ours
                .iter()
                .zip(&self.vendor)
                .all(|(one, other)| one.entry == other.entry)
    }
}

/// Every place either side's time plane has an entry at, in order.
pub fn time_places(ours: &[Viewed], vendor: &[Viewed]) -> Vec<Place> {
    let mut ours = time_by_place(ours);
    let mut vendor = time_by_place(vendor);
    let mut after: Vec<usize> = ours.keys().chain(vendor.keys()).copied().collect();
    after.sort_unstable();
    after.dedup();
    after
        .into_iter()
        .map(|after| Place {
            after,
            ours: ours.remove(&after).unwrap_or_default(),
            vendor: vendor.remove(&after).unwrap_or_default(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
