//! The record's two planes: a pure view over a run's whole record, which
//! keeps every entry and gives each one plane.
//!
//! - **Accesses:** every write, and every read that is not a sample of a
//!   wait. Compared exactly: order and values.
//! - **Time:** what the code asks of time. A hold (n µs, unconditional) is
//!   compared by its length; a wait for a device by its word, by what it holds
//!   between its samples and how it ended, and by its bound where both sides state one. A wait's samples
//!   are counted and printed, never compared; a word found ready at its
//!   first read shows no wait on either side. A hold and a timer's wait of
//!   one length ask the same. The plane is compared where the accesses
//!   agree: its places are keyed by the accesses before them.
//!
//! A wait's first read stays an access: the code reads the word once
//! whatever the time; each read after it repeats the question "is it time
//! yet" and is a sample of the wait. Which reads are samples comes from
//! the code, never from the values:
//!
//! - a procedure run natively: a poll the code begins ([`Asked::Poll`]) whose
//!   end its tally then tells ([`Mark::Polled`]) is a wait with a bound, and
//!   the reads between them of the word its first read reads are its samples;
//!   so is a poll bounded by its samples, whose every read but the last has one
//!   hold behind it: the hold is the wait's pace, and its bound is in no record;
//!   a hold ([`Asked::Hold`]) and a timer's wait ([`Asked::Wait`]) are
//!   themselves;
//! - a run on the machine: the reads the machine names repeats of a load
//!   that changed nothing are counted, not recorded ([`Mark::Samples`]),
//!   right after the read they repeat, and the last of them behind the count: the samples of
//!   the wait that read began; a taken call is a hold, as a settle's.

use std::collections::BTreeMap;

use oer_portable_values_address_space::{Address, Image, Offset};

use oer_portable_machine_model::{
    Asked, Direction, Entry, EntryIndex, RawAccess, Region, RunDuration,
};

/// A mark a run makes beside its accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    /// A procedure run natively, through its counter's tally: a poll ended
    /// after `reads` reads, ready or not.
    Polled { reads: u32, ready: bool },
    /// The machine: the reads after the last one, each a repeat of a load
    /// that changed nothing, answered and counted, not recorded: the
    /// samples of a wait, which `begins` says the first read of.
    Samples { repeats: u32, begins: Begins },
    /// The machine: the function whose calls the run marks called the one
    /// at this address. It asks nothing of time and is no access: it names
    /// where a procedure begins.
    Called(Address<Image>),
    /// The machine: a call of a function a pair holds, at this address
    /// ([`crate::run::Calls::paired`]). It asks nothing of time and is no
    /// access: it names where that function's accesses begin.
    PairedBegan(Address<Image>),
    /// That call's return.
    PairedEnded(Address<Image>),
}

/// Which of the reads recorded before a loop's counted samples its wait begins with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Begins {
    /// The last one.
    AtTheLast,
    /// The one before it: the same instruction read the same word there, on the loop's first turn, which
    /// left a register otherwise than it found it; so the second turn's read was recorded too.
    AtTheOneBefore,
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
    pub offset: Offset,
}

/// An entry of the time plane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Time {
    /// A hold of these microseconds.
    Hold(RunDuration),
    /// A timer's wait of these microseconds.
    Timer(RunDuration),
    /// A wait for a device: the word, its bound in microseconds (none: no
    /// bound), what it holds between two samples (none: it reads again at once) and how it ended.
    Wait {
        word: Word,
        bound: Option<RunDuration>,
        pace: Option<RunDuration>,
        ended: Ended,
    },
    /// Readings of a clock in a row, by the time they lasted: what they were to wait for is not
    /// known, so it is compared as itself and is no hold.
    Spun(RunDuration),
    /// A bounded poll whose end nothing told, by its bound.
    Unended(RunDuration),
    /// A mark no rule of the view places: shown, and compared as itself.
    Unplaced(Mark),
}

/// An entry of the view, of one plane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Planed {
    Access(RawAccess),
    Time(Time),
}

/// One entry of the view: the index of the record's entry it stands for,
/// the entry, and for a wait its samples, which are not compared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Viewed {
    pub at: EntryIndex,
    pub entry: Planed,
    pub samples: u32,
}

/// The view of one run's whole record, in its order.
pub fn view(entries: &[Entry<Mark>]) -> Vec<Viewed> {
    let mut viewed = Vec::with_capacity(entries.len());
    let mut at = 0;
    while let Some(entry) = entries.get(at) {
        at = match *entry {
            Entry::Access(access) => match paced_poll(entries, at) {
                Some(paced) => {
                    viewed.push(self::access(at, access.with_numbers()));
                    viewed.push(paced.wait);
                    paced.behind
                }
                None => access_and_repeats(entries, at, access.with_numbers(), &mut viewed),
            },
            Entry::Asked(Asked::Poll(micros)) => poll(entries, at, micros, &mut viewed),
            Entry::Asked(Asked::Hold(micros)) => {
                viewed.push(time(at, Time::Hold(micros)));
                at.saturating_add(1)
            }
            Entry::Asked(Asked::Wait(micros)) => {
                viewed.push(time(at, Time::Timer(micros)));
                at.saturating_add(1)
            }
            Entry::Spun(length) => {
                viewed.push(time(at, Time::Spun(length)));
                at.saturating_add(1)
            }
            // A fence orders accesses and asks nothing of time; the machine's
            // own leaves none, so no plane compares one.
            Entry::Fence(_) => at.saturating_add(1),
            // A call names a procedure's start; it asks nothing of time.
            Entry::Mark(Mark::Called(_) | Mark::PairedBegan(_) | Mark::PairedEnded(_)) => {
                at.saturating_add(1)
            }
            // The end of a poll that no settle bounds and that is no
            // [`paced_poll`]: each of its tries is a transaction with its own
            // waits, or a read that stands as an access, and what it holds
            // between them is its own entry. The end itself asks nothing of
            // time.
            Entry::Mark(Mark::Polled { .. }) => at.saturating_add(1),
            Entry::Mark(mark @ Mark::Samples { .. }) => {
                viewed.push(time(at, Time::Unplaced(mark)));
                at.saturating_add(1)
            }
        };
    }
    viewed
}

const fn time(at: usize, time: Time) -> Viewed {
    Viewed {
        at: EntryIndex::new(at),
        entry: Planed::Time(time),
        samples: 0,
    }
}

const fn access(at: usize, access: RawAccess) -> Viewed {
    Viewed {
        at: EntryIndex::new(at),
        entry: Planed::Access(access),
        samples: 0,
    }
}

/// The word a read reads; none for a write.
const fn read_word(access: RawAccess) -> Option<Word> {
    match access.direction {
        Direction::Read => Some(Word {
            region: access.region,
            offset: access.offset,
        }),
        Direction::Write => None,
    }
}

/// A poll that holds between its samples.
struct Paced {
    /// The wait that it is.
    wait: Viewed,
    /// The index after its end's mark.
    behind: usize,
}

/// The poll whose first sample is the read at `at`: reads of one word, one hold behind each that was not
/// ready, and the end's mark, which counts as many reads. None for any other record: a poll whose samples
/// are more than a read each, one that holds ahead of its first, and one ready at its first read.
fn paced_poll(entries: &[Entry<Mark>], at: usize) -> Option<Paced> {
    let mut word = None;
    let mut pace = None;
    let mut seen = 0_u32;
    let mut held = 0_u32;
    for (index, entry) in entries.iter().enumerate().skip(at) {
        match *entry {
            // Each read but the first stands behind a hold.
            Entry::Access(read) if held == seen => {
                let read = read_word(read.with_numbers())?;
                if *word.get_or_insert(read) != read {
                    return None;
                }
                seen = seen.saturating_add(1);
            }
            Entry::Asked(Asked::Hold(hold)) if held < seen => {
                if *pace.get_or_insert(hold) != hold {
                    return None;
                }
                held = held.saturating_add(1);
            }
            Entry::Fence(_) => {}
            Entry::Mark(Mark::Polled { reads, ready }) if reads == seen && held > 0 => {
                return Some(Paced {
                    wait: Viewed {
                        at: EntryIndex::new(at),
                        entry: Planed::Time(Time::Wait {
                            word: word?,
                            bound: None,
                            pace,
                            ended: if ready { Ended::Ready } else { Ended::RanOut },
                        }),
                        samples: reads,
                    },
                    behind: index.saturating_add(1),
                });
            }
            _ => return None,
        }
    }
    None
}

/// An access at `at`; a read that the machine's repeats follow begins a
/// wait without a bound, whose repeats are its samples. The index after it.
fn access_and_repeats(
    entries: &[Entry<Mark>],
    at: usize,
    first: RawAccess,
    viewed: &mut Vec<Viewed>,
) -> usize {
    viewed.push(access(at, first));
    let next = at.saturating_add(1);
    let Some(word) = read_word(first) else {
        return next;
    };
    let behind = next.saturating_add(1);
    let (samples, end) = match (entries.get(next), entries.get(behind)) {
        (Some(&Entry::Mark(Mark::Samples { repeats, .. })), _) => {
            (repeats.saturating_add(1), behind)
        }
        (
            Some(Entry::Access(second)),
            Some(&Entry::Mark(Mark::Samples {
                repeats,
                begins: Begins::AtTheOneBefore,
            })),
        ) if read_word(second.with_numbers()) == Some(word) => {
            (repeats.saturating_add(2), behind.saturating_add(1))
        }
        _ => return next,
    };
    // The last sample stands behind the mark.
    match entries.get(end) {
        Some(Entry::Access(last)) if read_word(last.with_numbers()) == Some(word) => {}
        _ => return next,
    }
    viewed.push(Viewed {
        at: EntryIndex::new(at),
        entry: Planed::Time(Time::Wait {
            word,
            bound: None,
            pace: None,
            ended: Ended::Ready,
        }),
        samples,
    });
    end.saturating_add(1)
}

/// A poll begun at `at` within `micros`: the wait its end's mark closes, that
/// mark the next entry that is no access and no fence. The index after it.
fn poll(
    entries: &[Entry<Mark>],
    at: usize,
    micros: RunDuration,
    viewed: &mut Vec<Viewed>,
) -> usize {
    let start = at.saturating_add(1);
    let end = entries
        .get(start..)
        .and_then(|rest| {
            rest.iter().position(|entry| {
                matches!(entry, Entry::Mark(_) | Entry::Asked(_) | Entry::Spun(_))
            })
        })
        .map(|offset| start.saturating_add(offset));
    let Some((end, reads, ready)) = end.and_then(|end| match entries.get(end) {
        Some(Entry::Mark(Mark::Polled { reads, ready })) => Some((end, *reads, *ready)),
        _ => None,
    }) else {
        viewed.push(time(at, Time::Unended(micros)));
        return start;
    };
    let mut word = None;
    for (index, entry) in entries.iter().enumerate().take(end).skip(start) {
        let Entry::Access(read) = *entry else {
            continue;
        };
        let read = read.with_numbers();
        match (word, read_word(read)) {
            (None, Some(first)) => {
                word = Some(first);
                viewed.push(access(index, read));
                // A word found ready at its first read shows no wait, as a
                // machine's read that no repeat follows shows none.
                if !(ready && reads <= 1) {
                    viewed.push(Viewed {
                        at: EntryIndex::new(index),
                        entry: Planed::Time(Time::Wait {
                            word: first,
                            bound: Some(micros),
                            pace: None,
                            ended: if ready { Ended::Ready } else { Ended::RanOut },
                        }),
                        samples: reads,
                    });
                }
            }
            (Some(waited), Some(again)) if waited == again => {}
            _ => viewed.push(access(index, read)),
        }
    }
    if word.is_none() {
        viewed.push(time(at, Time::Unended(micros)));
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
    pub first: Option<Viewed>,
    pub second: Option<Viewed>,
}

/// The first access at which `first` and `second` part; none when they
/// made the same accesses in the same order.
pub fn first_parting(first: &[Viewed], second: &[Viewed]) -> Option<Parting> {
    let first: Vec<Viewed> = first
        .iter()
        .filter(|viewed| of_accesses(viewed))
        .copied()
        .collect();
    let second: Vec<Viewed> = second
        .iter()
        .filter(|viewed| of_accesses(viewed))
        .copied()
        .collect();
    let index = first
        .iter()
        .zip(&second)
        .position(|(one, other)| one.entry != other.entry)
        .unwrap_or(first.len().min(second.len()));
    let parting = Parting {
        index,
        first: first.get(index).copied(),
        second: second.get(index).copied(),
    };
    (parting.first.is_some() || parting.second.is_some()).then_some(parting)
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
    pub first: Vec<Viewed>,
    pub second: Vec<Viewed>,
}

/// Whether two entries of the time plane ask the same of time. A wait is
/// compared by its word, its pace and how it ended, and by its bound only where both
/// sides have one: a wait without a bound (the machine's) states none to
/// compare. A hold and a timer's wait are compared by their length. Every
/// other entry is compared whole.
pub fn same_ask(one: &Planed, other: &Planed) -> bool {
    match (one, other) {
        (
            Planed::Time(Time::Wait {
                word,
                bound,
                pace,
                ended,
            }),
            Planed::Time(Time::Wait {
                word: other_word,
                bound: other_bound,
                pace: other_pace,
                ended: other_ended,
            }),
        ) => {
            word == other_word
                && ended == other_ended
                && pace == other_pace
                && (bound.is_none() || other_bound.is_none() || bound == other_bound)
        }
        // A hold and a timer's wait of one length ask the same: n µs,
        // whatever the code waits them on.
        (
            Planed::Time(Time::Hold(micros) | Time::Timer(micros)),
            Planed::Time(Time::Hold(other_micros) | Time::Timer(other_micros)),
        ) => micros == other_micros,
        _ => one == other,
    }
}

impl Place {
    /// Whether the two sides asked the same of time here: the entries
    /// compared by [`same_ask`], their samples not.
    pub fn same(&self) -> bool {
        self.first.len() == self.second.len()
            && self
                .first
                .iter()
                .zip(&self.second)
                .all(|(one, other)| same_ask(&one.entry, &other.entry))
    }
}

/// Every place either side's time plane has an entry at, in order.
pub fn time_places(first: &[Viewed], second: &[Viewed]) -> Vec<Place> {
    let mut first = time_by_place(first);
    let mut second = time_by_place(second);
    let mut after: Vec<usize> = first.keys().chain(second.keys()).copied().collect();
    after.sort_unstable();
    after.dedup();
    after
        .into_iter()
        .map(|after| Place {
            after,
            first: first.remove(&after).unwrap_or_default(),
            second: second.remove(&after).unwrap_or_default(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
