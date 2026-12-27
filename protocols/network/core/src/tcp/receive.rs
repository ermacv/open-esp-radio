//! What we receive, from a segment's arrival to the application's read.
//!
//! The window is cut into cells of one block each, from the first octet not
//! handed out. An arriving text is copied to its place in them, so how much
//! memory a window takes is told by its length, and never by how a peer cuts
//! its segments. What lies past a gap is known as an [`Island`].
//!
//! Only gaps are written: a text that comes again is summed and compared
//! with nothing, so one with a bad checksum changes no octet that is held.

use heapless::Vec;
use heapless::deque::DequeView;
use oer_portable_values_bounded::Length;
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::tcp::{SACK_BLOCKS, SequenceNumber, Span, Way};

use crate::block::{Block, Group, Pool};
use crate::tcp::{earlier, later, span};

/// How many islands a store keeps: as many as a header tells a peer of
/// (RFC 2018, 3), so none is held that the peer cannot be told of.
pub const ISLANDS: usize = SACK_BLOCKS;

/// Octets held past a gap: from `from` to before `to`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Island {
    pub from: SequenceNumber,
    pub to: SequenceNumber,
}

/// The octets received and not handed out, in as many blocks as there are
/// places for.
#[derive(Debug)]
pub struct ReceiveStore<'t, 'm, B, const SIZE: usize> {
    /// The first octet of the first cell.
    base: SequenceNumber,
    /// The first octet not handed out, in the first cell.
    unread: SequenceNumber,
    /// RCV.NXT: the first octet not received.
    next: SequenceNumber,
    /// RCV.NXT + RCV.WND as it was announced. It never moves left.
    edge: SequenceNumber,
    /// The largest window: what the holder of the stream keeps for it.
    most: Span,
    /// The cells, up to the one of the last octet held.
    cells: &'t mut DequeView<Block<'m, B, SIZE>>,
    /// In their order, with a gap before each.
    islands: Vec<Island, ISLANDS>,
    /// Within the island that grew last.
    newest: SequenceNumber,
}

/// What became of a text whose checksum is right.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entered {
    /// The stream goes on by so many octets, islands it reached with them.
    Next(Span),
    /// It lies past a gap.
    PastGap,
    /// Nothing of it was new, or nothing in the window.
    Nothing,
    /// It is not kept, and the peer must send it again.
    Dropped(Dropped),
}

/// Why a text is not kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dropped {
    /// It would make one island more than [`ISLANDS`].
    Islands,
    /// The pool has no block for a cell of it.
    Memory,
}

/// The checksum is wrong: nothing of the segment may be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BadChecksum;

/// The part before a gap needs a block of its own, and the pool has none.
/// The next read after the gap is filled, or after a block came back, has
/// it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoBlock;

/// Text of the stream, in a block that is its reader's now.
#[derive(Debug)]
pub struct ReceivedText<'m, B, const SIZE: usize> {
    block: Block<'m, B, SIZE>,
    /// Octets before the text, which an earlier read had.
    skip: Length<SIZE>,
}

impl<'m, B, const SIZE: usize> ReceivedText<'m, B, SIZE> {
    /// The octets.
    #[must_use]
    pub fn octets(&self) -> &[u8] {
        self.block.octets().get(self.skip.get()..).unwrap_or(&[])
    }

    /// The block, to give back.
    #[must_use]
    pub fn into_block(self) -> Block<'m, B, SIZE> {
        self.block
    }
}

impl<'t, 'm, B, const SIZE: usize> ReceiveStore<'t, 'm, B, SIZE> {
    /// An empty store over places for its cells, before [`Self::begin`].
    #[must_use]
    pub(crate) const fn new(cells: &'t mut DequeView<Block<'m, B, SIZE>>) -> Self {
        let first = SequenceNumber::new(0);
        Self {
            base: first,
            unread: first,
            next: first,
            edge: first,
            most: Span::ZERO,
            cells,
            islands: Vec::new(),
            newest: first,
        }
    }

    /// Begin a stream whose first octet is `first`, its window closed and
    /// never past `most`. What an earlier stream left goes to `pool`.
    pub fn begin<const N: usize>(
        &mut self,
        first: SequenceNumber,
        most: Span,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) {
        self.release(pool);
        self.base = first;
        self.unread = first;
        self.next = first;
        self.edge = first;
        self.most = most;
    }

    /// The window may grow to `most` from now on. One that is less changes
    /// nothing: what was announced stays.
    pub fn grow(&mut self, most: Span) {
        self.most = self.most.max(most);
    }

    /// The largest window.
    pub const fn largest(&self) -> Span {
        self.most
    }

    /// Give every cell to `pool`: what was not read is not read any more.
    /// The numbers stay, the window closed.
    pub fn release<const N: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, N>) {
        self.keep_cells(0, pool);
        self.islands.clear();
        self.base = self.next;
        self.unread = self.next;
        self.edge = self.next;
    }

    /// RCV.NXT: the first octet not received.
    #[must_use]
    pub const fn next(&self) -> SequenceNumber {
        self.next
    }

    /// RCV.WND: what was announced and has not come.
    #[must_use]
    pub const fn window(&self) -> Span {
        span(self.next, self.edge)
    }

    /// How many octets are received in order and not read.
    #[must_use]
    pub const fn unread(&self) -> Span {
        span(self.unread, self.next)
    }

    /// What is held past a gap, in the stream's order.
    #[must_use]
    pub fn islands(&self) -> &[Island] {
        &self.islands
    }

    /// How many of them there are.
    pub(crate) fn held(&self) -> Length<ISLANDS> {
        // The list has room for no more.
        Length::clamped(self.islands.len())
    }

    /// The same, the one that grew last first (RFC 2018, 4), and the rest in
    /// their order.
    pub(crate) fn newest_first(&self) -> impl Iterator<Item = Island> {
        let newest = self.newest;
        let grew = move |island: &&Island| {
            island.from.to(newest) != Way::Behind && newest.to(island.to) != Way::Behind
        };
        let first = self
            .islands
            .iter()
            .copied()
            .find(move |island| grew(&island));
        let rest = self.islands.iter().copied();
        first
            .into_iter()
            .chain(rest.filter(move |island| Some(*island) != first))
    }

    /// The cells held.
    #[cfg(test)]
    #[must_use]
    pub fn blocks(&self) -> usize {
        self.cells.storage_len()
    }

    /// The largest window there is memory for: the cells held, and `free`
    /// blocks more.
    #[must_use]
    pub fn room(&self, free: usize) -> Span {
        let cells = self.cells.storage_len().saturating_add(free);
        let octets = Span::up_to(cells.saturating_mul(SIZE)).min(self.most);
        span(self.next, self.base.plus(octets))
    }

    /// Announce `window` octets from RCV.NXT, or as many as the largest has,
    /// and answer what is announced now. The edge never moves left (RFC
    /// 9293, 3.8.6, SHLD-14): a window that is less than what the peer was
    /// told changes nothing.
    pub fn open(&mut self, window: Span) -> Span {
        let asked = earlier(self.next.plus(window), self.base.plus(self.most));
        self.edge = later(self.edge, asked);
        self.window()
    }

    /// A segment brought `text`, whose first octet is `at`. `sum` is that of
    /// the pseudo header and the segment's header. What is new of it, and in
    /// the window, is copied into its cells while the whole is summed.
    ///
    /// # Errors
    /// [`BadChecksum`]: nothing changed that a reader or a peer could see.
    pub fn arrive<const N: usize>(
        &mut self,
        at: SequenceNumber,
        text: &[u8],
        sum: Checksum,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) -> Result<Entered, BadChecksum> {
        let whole = Span::up_to(text.len());
        let new = Island {
            from: at.plus(span(at, self.next).min(whole)),
            to: at.plus(span(at, self.edge).min(whole)),
        };
        let had = self.cells.storage_len();
        let copied = self.make_way(new, pool).and_then(|()| {
            self.copy(at, text, new, sum)
                .ok_or(Entered::Dropped(Dropped::Memory))
        });
        let answer = match copied {
            Ok(sum) if sum.verifies() => return Ok(self.enter(new)),
            Err(entered) if sum.with(text).verifies() => Ok(entered),
            Ok(_) | Err(_) => Err(BadChecksum),
        };
        self.keep_cells(had, pool);
        answer
    }

    /// The next text in order, or none. It is the first cell's, all of it
    /// that is received. The cell itself goes to the reader, unless an
    /// island lies behind the text in the same cell: then the text is copied
    /// to a block of its own.
    ///
    /// # Errors
    /// [`NoBlock`]: there is a text, and it stays.
    pub fn read<const N: usize>(
        &mut self,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) -> Result<Option<ReceivedText<'m, B, SIZE>>, NoBlock> {
        let skip = self.place(self.unread).octets();
        let end = self.place(self.next).octets().min(SIZE);
        let (Ok(length), Ok(before)) = (Length::<SIZE>::new(end), Length::new(skip)) else {
            return Ok(None);
        };
        if skip >= end {
            return Ok(None);
        }
        let past = self.base.plus(Span::up_to(end));
        if end == SIZE || self.islands.is_empty() {
            let Some(mut block) = self.cells.pop_front() else {
                return Ok(None);
            };
            block.hold(length);
            self.base = past;
            self.unread = past;
            return Ok(Some(ReceivedText {
                block,
                skip: before,
            }));
        }
        let Some(text) = self
            .cells
            .front_mut()
            .and_then(|cell| cell.space().get(skip..end))
        else {
            return Ok(None);
        };
        let mut block = pool.take_as(Group::streams()).map_err(|_| NoBlock)?;
        if block.fill(text).is_err() {
            pool.give(block);
            return Err(NoBlock);
        }
        self.unread = past;
        Ok(Some(ReceivedText {
            block,
            skip: Length::ZERO,
        }))
    }

    /// How far `at` is past the first cell's first octet.
    const fn place(&self, at: SequenceNumber) -> Span {
        span(self.base, at)
    }

    /// Take the cells `new` needs.
    fn make_way<const N: usize>(
        &mut self,
        new: Island,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) -> Result<(), Entered> {
        if span(new.from, new.to) == Span::ZERO {
            return Err(Entered::Nothing);
        }
        let joins = new.from == self.next || self.islands.iter().any(|held| held.touches(new));
        if !joins && self.islands.is_full() {
            return Err(Entered::Dropped(Dropped::Islands));
        }
        let end = self.place(new.to).octets();
        while self.cells.storage_len().saturating_mul(SIZE) < end {
            let cell = pool
                .take_as(Group::streams())
                .map_err(|_| Entered::Dropped(Dropped::Memory))?;
            if let Err(cell) = self.cells.push_back(cell) {
                pool.give(cell);
                return Err(Entered::Dropped(Dropped::Memory));
            }
        }
        Ok(())
    }

    /// Sum `text`, which begins at `at`, and copy what of `new` is not held
    /// into its cells. `None` if the cells do not reach that far.
    fn copy(
        &mut self,
        at: SequenceNumber,
        text: &[u8],
        new: Island,
        sum: Checksum,
    ) -> Option<Checksum> {
        let base = self.base;
        let (old, mut text) = text.split_at_checked(span(at, new.from).octets())?;
        let mut sum = sum.with(old);
        let mut here = new.from;
        for held in &self.islands {
            // The gap before the island, then what the text says again of it.
            let gap = span(here, earlier(held.from, new.to));
            let (now, rest) = text.split_at_checked(gap.octets())?;
            sum = write(self.cells, span(base, here), now, sum)?;
            here = here.plus(gap);
            let again = span(here, earlier(held.to, new.to));
            let (now, rest) = rest.split_at_checked(again.octets())?;
            sum = sum.with(now);
            here = here.plus(again);
            text = rest;
        }
        let (now, late) = text.split_at_checked(span(here, new.to).octets())?;
        sum = write(self.cells, span(base, here), now, sum)?;
        Some(sum.with(late))
    }

    /// `new` is in its cells: the stream goes on, or an island grows.
    fn enter(&mut self, new: Island) -> Entered {
        let mut joined = new;
        self.islands.retain(|held| {
            let apart = !held.touches(joined);
            if !apart {
                joined = Island {
                    from: earlier(joined.from, held.from),
                    to: later(joined.to, held.to),
                };
            }
            apart
        });
        if joined.from == self.next {
            let on = span(self.next, joined.to);
            self.next = joined.to;
            return Entered::Next(on);
        }
        let behind = self
            .islands
            .iter()
            .take_while(|held| held.from.to(joined.from) != Way::Behind)
            .count();
        match self.islands.push(joined) {
            Ok(()) => {
                // Each from `behind` on moves one place back.
                let mut moved = joined;
                for place in self.islands.iter_mut().skip(behind) {
                    core::mem::swap(place, &mut moved);
                }
                self.newest = joined.from;
                Entered::PastGap
            }
            Err(_) => Entered::Dropped(Dropped::Islands),
        }
    }

    /// Give the cells past the first `count` to `pool`.
    fn keep_cells<const N: usize>(&mut self, count: usize, pool: &mut Pool<'m, B, SIZE, N>) {
        for _ in count..self.cells.storage_len() {
            if let Some(cell) = self.cells.pop_back() {
                pool.give(cell);
            }
        }
    }
}

impl Island {
    /// Whether no gap lies between the two.
    fn touches(self, other: Self) -> bool {
        self.from.to(other.to) != Way::Behind && other.from.to(self.to) != Way::Behind
    }
}

/// Copy `text` into the cells from `place` on, and sum it. `None` if they end
/// before it does.
fn write<B, const SIZE: usize>(
    cells: &mut DequeView<Block<'_, B, SIZE>>,
    place: Span,
    text: &[u8],
    mut sum: Checksum,
) -> Option<Checksum> {
    let (first, mut from) = (
        place.octets().checked_div(SIZE)?,
        place.octets().checked_rem(SIZE)?,
    );
    let mut rest = text;
    for cell in cells.iter_mut().skip(first) {
        if rest.is_empty() {
            break;
        }
        let space = cell.space().get_mut(from..)?;
        let (now, later) = rest.split_at_checked(space.len().min(rest.len()))?;
        sum = sum.copied(now, space).ok()?;
        rest = later;
        from = 0;
    }
    rest.is_empty().then_some(sum)
}

#[cfg(test)]
mod tests;
