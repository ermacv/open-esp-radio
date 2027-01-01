//! What was sent and is not acknowledged: a record for each segment, in the
//! stream's order, with when it last went and what became of it.
//!
//! SOURCE: RFC 8985, 5.2 (Per-Segment Variables); RFC 2018, 8 (the sender's
//! use of what a peer keeps); RFC 9937, 6.2 (the data in flight).
//!
//! The records are the composition's memory. What works on them is written
//! once, for any number of them.

use heapless::deque::DequeInner;
use heapless::vec::{OwnedVecStorage, VecStorage, ViewVecStorage};
use oer_portable_time_values::Instant;
use oer_protocols_network_wire::tcp::{SackBlock, SequenceNumber, Span, Way};

use crate::tcp::{later, span};

/// One segment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Record {
    /// Past its last number. Its first is where the record before it ends, or
    /// SND.UNA.
    end: SequenceNumber,
    /// When it went last.
    sent: Instant,
    stands: Stands,
    times: Times,
    went: Went,
}

/// Whether the numbers of a record went together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Went {
    /// As one segment.
    Whole,
    /// As several, which were lost and are one record since
    /// ([`FlightView::lose_larger`]): nobody sent a segment as large.
    InPieces,
}

/// What became of a segment the last time it went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    UnderWay,
    /// It is taken for lost, and goes again.
    Lost,
    /// The peer said that it has it. It may still take that back (RFC 2018,
    /// 8), so the octets stay until SND.UNA passes them.
    Kept,
}

/// How often a segment went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Times {
    Once,
    /// All of it, or a part, went before.
    Again,
}

/// A segment that is with the peer now, for the first time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Delivered {
    pub(crate) end: SequenceNumber,
    pub(crate) octets: Span,
    pub(crate) sent: Instant,
    pub(crate) times: Times,
    pub(crate) went: Went,
    pub(crate) how: How,
}

/// How the peer said it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum How {
    /// It has everything up to there.
    Acknowledged,
    /// It keeps this, past a gap.
    Kept,
}

/// How many octets an acknowledgement told of.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Told {
    /// SND.UNA moved by so many.
    pub(crate) acknowledged: Span,
    /// So many are with the peer that were not before.
    pub(crate) delivered: Span,
    /// Of them, past a gap.
    pub(crate) held: Span,
}

/// Numbers from `at` to before `end`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Range {
    pub(crate) at: SequenceNumber,
    pub(crate) end: SequenceNumber,
}

/// The segments of one stream. [`Flight`] has places for them, and
/// [`FlightView`] is any of those.
pub(crate) struct FlightInner<S: VecStorage<Record> + ?Sized> {
    /// SND.UNA.
    first: SequenceNumber,
    /// Octets under way, kept as every choice of a segment asks for them;
    /// only this module changes them, with the records.
    under_way: Span,
    /// Segments lost, and segments the peer keeps, for the same reason.
    lost: u16,
    held: u16,
    /// Their octets that are kept.
    held_octets: Span,
    /// Segments that went again. The others lie in the order in which they went.
    again: u16,
    records: DequeInner<Record, S>,
}

impl<S: VecStorage<Record> + ?Sized> core::fmt::Debug for FlightInner<S> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Flight")
            .field("first", &self.first)
            .field("under_way", &self.under_way)
            .finish_non_exhaustive()
    }
}

/// With places for `SEGMENTS`.
pub(crate) type Flight<const SEGMENTS: usize> = FlightInner<OwnedVecStorage<Record, SEGMENTS>>;
/// With any number of places.
pub(crate) type FlightView = FlightInner<ViewVecStorage<Record>>;

impl<const SEGMENTS: usize> Flight<SEGMENTS> {
    pub(crate) const fn new() -> Self {
        const {
            if SEGMENTS == 0 || SEGMENTS > u16::MAX as usize {
                panic!("a stream has some segments under way");
            }
        };
        Self {
            first: SequenceNumber::new(0),
            under_way: Span::ZERO,
            lost: 0,
            held: 0,
            held_octets: Span::ZERO,
            again: 0,
            records: DequeInner::new(),
        }
    }

    pub(crate) const fn view_mut(&mut self) -> &mut FlightView {
        self
    }
}

/// What a look at a segment under way decides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fate {
    Stays,
    Lost,
    /// It went behind whoever is asked about, and so did each that lies behind it and went once.
    WentLater,
}

impl FlightView {
    /// Begin a stream whose first number is `first`, nothing of it sent.
    pub(crate) fn begin(&mut self, first: SequenceNumber) {
        self.records.clear();
        self.first = first;
        self.under_way = Span::ZERO;
        self.held_octets = Span::ZERO;
        self.lost = 0;
        self.held = 0;
        self.again = 0;
    }

    /// SND.UNA: the first number not acknowledged.
    pub(crate) const fn first(&self) -> SequenceNumber {
        self.first
    }

    /// SND.NXT: past every number sent.
    pub(crate) fn high(&self) -> SequenceNumber {
        self.records.back().map_or(self.first, |last| last.end)
    }

    /// Whether some of it is lost.
    pub(crate) const fn has_lost(&self) -> bool {
        self.lost != 0
    }

    /// FlightSize: what was sent and is not acknowledged.
    pub(crate) fn outstanding(&self) -> Span {
        span(self.first, self.high())
    }

    /// What is in the network: neither lost nor kept.
    pub(crate) const fn under_way(&self) -> Span {
        self.under_way
    }

    /// Octets the peer keeps past a gap.
    pub(crate) const fn kept_octets(&self) -> Span {
        self.held_octets
    }

    /// Segments the peer keeps past a gap.
    pub(crate) const fn kept(&self) -> u16 {
        self.held
    }

    /// Segments that are to go again.
    pub(crate) const fn lost(&self) -> u16 {
        self.lost
    }

    pub(crate) fn segments(&self) -> usize {
        self.records.storage_len()
    }

    /// Whether one segment more has no record: it waits.
    pub(crate) fn is_full(&self) -> bool {
        self.records.is_full()
    }

    /// The first numbers that are to go again: every lost segment up to the
    /// next that is not.
    pub(crate) fn first_lost(&self) -> Option<Range> {
        if self.lost == 0 {
            return None;
        }
        let mut begin = self.first;
        let mut range: Option<Range> = None;
        for record in &self.records {
            match (record.stands, &mut range) {
                (Stands::Lost, Some(range)) => range.end = record.end,
                (Stands::Lost, None) => {
                    range = Some(Range {
                        at: begin,
                        end: record.end,
                    });
                }
                (Stands::UnderWay | Stands::Kept, Some(_)) => break,
                (Stands::UnderWay | Stands::Kept, None) => {}
            }
            begin = record.end;
        }
        range
    }

    /// The segment with the highest numbers.
    pub(crate) fn last(&self) -> Option<Range> {
        let last = self.records.back()?;
        Some(Range {
            at: self.begins(self.records.storage_len().checked_sub(1)?),
            end: last.end,
        })
    }

    /// Where the record at `index` begins.
    fn begins(&self, index: usize) -> SequenceNumber {
        index
            .checked_sub(1)
            .and_then(|before| self.records.get(before))
            .map_or(self.first, |before| before.end)
    }

    /// The numbers from `at` to before `to` went at `now`, for the first time
    /// or again: `at` is where a record begins, or [`Self::high`]. Of a record
    /// that goes on past `to` the rest stands as it stood.
    pub(crate) fn goes(&mut self, at: SequenceNumber, to: SequenceNumber, now: Instant) {
        // New text has no record, and stands behind them all: each of them is looked at for what goes again alone.
        if at == self.high() {
            self.enters(Stands::UnderWay, span(at, to), Whole::Yes);
            let record = Record {
                end: to,
                sent: now,
                stands: Stands::UnderWay,
                times: Times::Once,
                went: Went::Whole,
            };
            self.replace(self.records.storage_len(), 0, record);
            return;
        }
        let index = self
            .records
            .iter()
            .position(|record| span(at, record.end) != Span::ZERO)
            .unwrap_or(self.records.storage_len());
        let mut begin = at;
        let mut gone = 0_usize;
        while let Some(record) = self.records.get(index.saturating_add(gone)).copied()
            && record.end.to(to) != Way::Behind
        {
            self.leaves(record.stands, span(begin, record.end), Whole::Yes);
            begin = record.end;
            gone = gone.saturating_add(1);
        }
        let mut to = to;
        let next = self.records.get(index.saturating_add(gone)).copied();
        let cut = next.filter(|_| begin != to);
        if let Some(record) = cut {
            if gone == 0 && self.records.is_full() {
                // No place for its two parts: the whole counts as sent, and
                // what was not is found by the timer.
                self.leaves(record.stands, span(begin, record.end), Whole::Yes);
                to = record.end;
                gone = 1;
            } else {
                self.leaves(record.stands, span(begin, to), Whole::No);
            }
        }
        let record = Record {
            end: to,
            sent: now,
            stands: Stands::UnderWay,
            times: if gone != 0 || cut.is_some() {
                Times::Again
            } else {
                Times::Once
            },
            went: Went::Whole,
        };
        self.enters(Stands::UnderWay, span(at, to), Whole::Yes);
        self.replace(index, gone, record);
        self.counts_again();
    }

    /// Count those that went again, where records were put together or cut: rare beside the looks that ask for it.
    fn counts_again(&mut self) {
        let again = self.records.iter();
        let again = again.filter(|record| record.times == Times::Again).count();
        self.again = u16::try_from(again).unwrap_or(u16::MAX);
    }

    /// Put `record` in the place of the `gone` ones from `index` on. For none
    /// it needs a free place, which who chose the segment looked for.
    fn replace(&mut self, index: usize, gone: usize, record: Record) {
        let Some(more) = gone.checked_sub(1) else {
            let behind = index == self.records.storage_len();
            if self.records.push_back(record).is_ok() && !behind {
                // Each from `index` on moves one place back.
                let mut moved = record;
                for place in self.records.iter_mut().skip(index) {
                    core::mem::swap(place, &mut moved);
                }
            }
            return;
        };
        if let Some(place) = self.records.get_mut(index) {
            *place = record;
        }
        if more == 0 {
            return;
        }
        let mut from = index.saturating_add(gone);
        while let Some(moved) = self.records.get(from).copied() {
            if let Some(place) = self.records.get_mut(from.saturating_sub(more)) {
                *place = moved;
            }
            from = from.saturating_add(1);
        }
        let left = self.records.storage_len().saturating_sub(more);
        self.records.truncate(left);
    }

    /// The peer has everything before `to`, and what `blocks` name past it.
    /// `to` is not past [`Self::high`]. `each` hears of every whole segment
    /// that is with the peer and was not known to be, in the stream's order.
    ///
    /// A block of numbers that were never sent is no block, and one that
    /// covers a part of a segment says nothing of it.
    pub(crate) fn acknowledge(
        &mut self,
        to: SequenceNumber,
        blocks: &[SackBlock],
        mut each: impl FnMut(&Delivered),
    ) -> Told {
        let mut told = Told {
            acknowledged: span(self.first, to),
            ..Told::default()
        };
        while let Some(record) = self
            .records
            .pop_front_if(|record| record.end.to(to) != Way::Behind)
        {
            let octets = span(self.first, record.end);
            self.leaves(record.stands, octets, Whole::Yes);
            self.first = record.end;
            if record.times == Times::Again {
                self.again = self.again.saturating_sub(1);
            }
            if record.stands != Stands::Kept {
                told.delivered = told.delivered.saturating_and(octets);
                each(&record.delivered(octets, How::Acknowledged));
            }
        }
        if let Some(stands) = self.records.front().map(|record| record.stands) {
            let octets = span(self.first, to);
            self.leaves(stands, octets, Whole::No);
            if stands != Stands::Kept {
                told.delivered = told.delivered.saturating_and(octets);
            }
        }
        self.first = later(self.first, to);
        if blocks.is_empty() {
            return told;
        }
        let high = self.high();
        let mut begin = self.first;
        let mut index = 0;
        while let Some(record) = self.records.get(index).copied() {
            let octets = span(begin, record.end);
            let covered = |block: &SackBlock| {
                block.left.to(begin) != Way::Behind
                    && record.end.to(block.right) != Way::Behind
                    && block.right.to(high) != Way::Behind
            };
            if record.stands != Stands::Kept && blocks.iter().any(covered) {
                self.stands(index, Stands::Kept, octets);
                told.delivered = told.delivered.saturating_and(octets);
                told.held = told.held.saturating_and(octets);
                each(&record.delivered(octets, How::Kept));
            }
            begin = record.end;
            index = index.saturating_add(1);
        }
        told
    }

    /// Ask `fate` of each segment under way, and take the lost ones for that.
    pub(crate) fn lose(&mut self, mut fate: impl FnMut(&Delivered) -> Fate) {
        let mut begin = self.first;
        let mut index = 0;
        while let Some(record) = self.records.get(index).copied() {
            let octets = span(begin, record.end);
            if record.stands == Stands::UnderWay {
                match fate(&record.delivered(octets, How::Acknowledged)) {
                    Fate::Stays => {}
                    Fate::Lost => self.stands(index, Stands::Lost, octets),
                    Fate::WentLater if self.again == 0 => return,
                    Fate::WentLater => {}
                }
            }
            begin = record.end;
            index = index.saturating_add(1);
        }
    }

    /// The first segment is lost, unless it is already, or kept.
    pub(crate) fn lose_first(&mut self) {
        let first = self.records.front().copied();
        if let Some(record) = first.filter(|record| record.stands == Stands::UnderWay) {
            self.stands(0, Stands::Lost, span(self.first, record.end));
        }
    }

    /// The segment that begins at `at`, if it is not acknowledged: how many
    /// numbers it has.
    pub(crate) fn begins_at(&self, at: SequenceNumber) -> Option<Span> {
        let mut begin = self.first;
        for record in &self.records {
            if begin == at {
                return Some(span(begin, record.end));
            }
            begin = record.end;
        }
        None
    }

    /// Whether `at` to before `to` are sent with the records there are: `at` is
    /// where a record begins, or [`Self::high`].
    pub(crate) fn needs(&self, at: SequenceNumber, to: SequenceNumber) -> Needs {
        match self.begins_at(at) {
            // Every record it covers whole is one it takes the place of.
            Some(octets) if octets <= span(at, to) => Needs::Nothing,
            Some(_) | None => Needs::Record,
        }
    }

    /// Each segment of more than `most` numbers is lost, and lost ones that
    /// border are one: they are cut anew, into more than they were.
    pub(crate) fn lose_larger(&mut self, most: Span) {
        self.lose(|segment| {
            if segment.octets > most {
                Fate::Lost
            } else {
                Fate::Stays
            }
        });
        let mut to = 0_usize;
        let mut from = 0_usize;
        while let Some(record) = self.records.get(from).copied() {
            from = from.saturating_add(1);
            if record.stands == Stands::Lost
                && let Some(before) = to.checked_sub(1).and_then(|at| self.records.get_mut(at))
                && before.stands == Stands::Lost
            {
                // Who hears of all of it hears of what went last, too.
                before.end = record.end;
                before.sent = before.sent.max(record.sent);
                before.went = Went::InPieces;
                if record.times == Times::Again {
                    before.times = Times::Again;
                }
                self.lost = self.lost.saturating_sub(1);
                continue;
            }
            if let Some(place) = self.records.get_mut(to) {
                *place = record;
            }
            to = to.saturating_add(1);
        }
        self.records.truncate(to);
        self.counts_again();
    }

    /// Everything under way is lost.
    pub(crate) fn lose_all(&mut self) {
        self.lose(|_| Fate::Lost);
    }

    /// Forget what the peer said it keeps: it may have taken it back (RFC
    /// 2018, 8). Each such segment is under way again until it is judged.
    pub(crate) fn forget_kept(&mut self) {
        let mut begin = self.first;
        let mut index = 0;
        while let Some(record) = self.records.get(index).copied() {
            if record.stands == Stands::Kept {
                self.stands(index, Stands::UnderWay, span(begin, record.end));
            }
            begin = record.end;
            index = index.saturating_add(1);
        }
    }

    fn stands(&mut self, index: usize, stands: Stands, octets: Span) {
        if let Some(record) = self.records.get_mut(index) {
            let before = record.stands;
            record.stands = stands;
            self.leaves(before, octets, Whole::Yes);
            self.enters(stands, octets, Whole::Yes);
        }
    }

    fn leaves(&mut self, stands: Stands, octets: Span, whole: Whole) {
        let one = u16::from(whole == Whole::Yes);
        match stands {
            Stands::UnderWay => self.under_way = self.under_way.less(octets),
            Stands::Lost => self.lost = self.lost.saturating_sub(one),
            Stands::Kept => {
                self.held = self.held.saturating_sub(one);
                self.held_octets = self.held_octets.less(octets);
            }
        }
    }

    fn enters(&mut self, stands: Stands, octets: Span, whole: Whole) {
        let one = u16::from(whole == Whole::Yes);
        match stands {
            Stands::UnderWay => self.under_way = self.under_way.saturating_and(octets),
            Stands::Lost => self.lost = self.lost.saturating_add(one),
            Stands::Kept => {
                self.held = self.held.saturating_add(one);
                self.held_octets = self.held_octets.saturating_and(octets);
            }
        }
    }
}

/// Whether a segment needs a record more than there are in use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Needs {
    Nothing,
    Record,
}

/// Whether a record goes, or some of its octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Whole {
    Yes,
    No,
}

impl Record {
    const fn delivered(&self, octets: Span, how: How) -> Delivered {
        Delivered {
            end: self.end,
            octets,
            sent: self.sent,
            times: self.times,
            went: self.went,
            how,
        }
    }
}

#[cfg(test)]
mod tests;
