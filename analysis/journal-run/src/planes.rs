//! The record's two planes: a pure view over a run's whole record, which
//! keeps every entry and gives each one plane.
//!
//! - **Accesses:** every write, and every read that is not a sample of a
//!   wait. Compared exactly: order and values.
//! - **Time:** what the code asks of time. A hold (n µs, unconditional) is
//!   compared by its length; a wait for a device by its word and how it
//!   ended, and by its bound where both sides state one. A wait's samples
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
//! - a procedure run natively: a settle the code begins ([`Mark::Settle`])
//!   whose poll then ends ([`Mark::Polled`]) bounds a wait, and the reads
//!   between them of the word its first read reads are its samples; a
//!   settle no poll ends is a hold;
//! - a run on the machine: the reads the machine names repeats of a load
//!   that changed nothing are counted, not recorded ([`Mark::Samples`]),
//!   right after the read they repeat: the samples of the wait that read
//!   began; a taken call is a hold ([`Mark::Hold`]).

use std::collections::BTreeMap;

use oer_portable_time_values::DomainDuration;
use oer_portable_values_address_space::{Address, Image, Offset};

use oer_portable_machine_model::{Access, Direction, Entry, EntryIndex, Region};

/// The clock of a run: the one both sides ask their holds, settles and
/// waits of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunClock {}

/// A length of time a run's code asks for.
pub type Asked = DomainDuration<RunClock>;

/// A mark a run makes beside its accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    /// A procedure run natively, through its counter: a settle begun, its
    /// limit in microseconds: a hold, or the bound of the poll that ends
    /// next.
    Settle(Asked),
    /// A procedure run natively, through its counter: the poll the last
    /// settle bounds ended after `reads` reads, ready or not.
    Polled { reads: u32, ready: bool },
    /// A procedure run natively, through its counter: a timer's wait asked
    /// for these microseconds.
    Timer(Asked),
    /// A procedure run natively, through its counter: a poll begins, its
    /// first read next. A settle the next mark of which this is was a hold
    /// before the poll, never its bound.
    PollBegan,
    /// The machine: a taken call held for these microseconds.
    Hold(Asked),
    /// The machine: the reads after the last one, each a repeat of a load
    /// that changed nothing, answered and counted, not recorded: the
    /// samples of a wait.
    Samples(u32),
    /// The machine: the function whose calls the run marks called the one
    /// at this address. It asks nothing of time and is no access: it names
    /// where a procedure begins.
    Called(Address<Image>),
    /// A procedure whose departure is of the kind "same result" begins:
    /// natively, its counter says so; on the machine, a call of the
    /// function the run names ([`crate::run::Calls::span`]). It asks nothing
    /// of time and is no access.
    SpanBegan,
    /// That procedure ends: natively its counter says so; on the machine,
    /// the call's return.
    SpanEnded,
    /// A procedure run natively, through its counter: here ours departs
    /// from the vendor's operations by the owner's word. It asks nothing of
    /// time and is no access.
    Departed(Departure),
    /// The machine: a call of a function a pair holds, at this address
    /// ([`crate::run::Calls::paired`]). It asks nothing of time and is no
    /// access: it names where that function's accesses begin.
    PairedBegan(Address<Image>),
    /// That call's return.
    PairedEnded(Address<Image>),
    /// The machine: a call of a weak function the run names
    /// ([`crate::run::Calls::overridden`]), which the product's link
    /// replaces by its own and the run does not. It asks nothing of time
    /// and is no access.
    Overridden(&'static str),
}

/// A departure of ours from the vendor's operations: the accesses a
/// comparison admits at its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Departure {
    /// The vendor's function, or the procedure, its accesses are made in.
    pub vendor_function: &'static str,
    /// The kinds of the vendor's accesses.
    pub vendor_kinds: Kinds,
    /// The vendor's accesses, at most.
    pub vendor_at_most: usize,
    /// Our accesses in their place, at most.
    pub ours_at_most: usize,
    /// Our accesses between the mark and that place.
    pub ours_before: usize,
}

/// The kinds of access a [`Departure`] admits of the vendor's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kinds {
    Reads,
    ReadsAndWrites,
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
    Hold(Asked),
    /// A timer's wait of these microseconds.
    Timer(Asked),
    /// A wait for a device: the word, its bound in microseconds (none: no
    /// bound) and how it ended.
    Wait {
        word: Word,
        bound: Option<Asked>,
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
            Entry::Access(access) => access_and_repeats(entries, at, access, &mut viewed),
            Entry::Mark(Mark::Settle(micros)) => settle(entries, at, micros, &mut viewed),
            Entry::Mark(Mark::Hold(micros)) => {
                viewed.push(time(at, Time::Hold(micros)));
                at.saturating_add(1)
            }
            Entry::Mark(Mark::Timer(micros)) => {
                viewed.push(time(at, Time::Timer(micros)));
                at.saturating_add(1)
            }
            // A fence orders accesses and asks nothing of time; the machine's
            // own leaves none, so no plane compares one.
            Entry::Fence(_) => at.saturating_add(1),
            // A poll's start places the settle before it; it asks nothing
            // of time itself.
            Entry::Mark(Mark::PollBegan) => at.saturating_add(1),
            // A call names a procedure's start; it asks nothing of time.
            Entry::Mark(
                Mark::Called(_)
                | Mark::SpanBegan
                | Mark::SpanEnded
                | Mark::Departed(_)
                | Mark::Overridden(_)
                | Mark::PairedBegan(_)
                | Mark::PairedEnded(_),
            ) => at.saturating_add(1),
            // A poll found ready at its first read with no settle before
            // it shows no wait, as a machine's read no repeat follows.
            Entry::Mark(Mark::Polled { reads, ready: true }) if reads <= 1 => at.saturating_add(1),
            Entry::Mark(mark @ (Mark::Polled { .. } | Mark::Samples(_))) => {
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

const fn access(at: usize, access: Access) -> Viewed {
    Viewed {
        at: EntryIndex::new(at),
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

/// An access at `at`; a read that the machine's repeats follow begins a
/// wait without a bound, whose repeats are its samples. The index after it.
fn access_and_repeats(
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
    let Some(&Entry::Mark(Mark::Samples(repeats))) = entries.get(next) else {
        return next;
    };
    viewed.push(Viewed {
        at: EntryIndex::new(at),
        entry: Planed::Time(Time::Wait {
            word,
            bound: None,
            ended: Ended::Ready,
        }),
        samples: repeats.saturating_add(1),
    });
    next.saturating_add(1)
}

/// A settle at `at` of `micros`: a wait when a poll ends before the next
/// mark, else a hold. The index after it.
fn settle(entries: &[Entry<Mark>], at: usize, micros: Asked, viewed: &mut Vec<Viewed>) -> usize {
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
        viewed.push(time(at, Time::Hold(micros)));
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
                // A word found ready at its first read shows no wait, as a
                // machine's read that no repeat follows shows none.
                if !(ready && reads <= 1) {
                    viewed.push(Viewed {
                        at: EntryIndex::new(index),
                        entry: Planed::Time(Time::Wait {
                            word: first,
                            bound: Some(micros),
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
/// compared by its word and how it ended, and by its bound only where both
/// sides have one: a wait without a bound (the machine's) states none to
/// compare. A hold and a timer's wait are compared by their length. Every
/// other entry is compared whole.
pub fn same_ask(one: &Planed, other: &Planed) -> bool {
    match (one, other) {
        (
            Planed::Time(Time::Wait { word, bound, ended }),
            Planed::Time(Time::Wait {
                word: other_word,
                bound: other_bound,
                ended: other_ended,
            }),
        ) => {
            word == other_word
                && ended == other_ended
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
