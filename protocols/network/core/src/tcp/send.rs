//! What we send, from the application's `send` to the peer's
//! acknowledgement: the application's own blocks, in the stream's order.
//!
//! A segment is cut from them each time it goes, so a repeat need not be the
//! segment that was lost (RFC 9293, 3.8.6 lets a sender repackage). An
//! acknowledgement may end anywhere: a block goes home when all of it is
//! acknowledged, and until then stays whole.

use heapless::Deque;
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::tcp::{SequenceNumber, Span, Way};

use crate::block::{Block, Pool};
use crate::tcp::store_span;

/// One block of the stream.
#[derive(Debug)]
struct Piece<'m, B, const SIZE: usize> {
    /// The number past its last octet. It follows from the blocks before it;
    /// it is kept so that the block of a number is found by halving, with no
    /// look into each block's own memory.
    end: SequenceNumber,
    block: Block<'m, B, SIZE>,
}

/// The octets given and not acknowledged, in at most `BLOCKS` blocks.
#[derive(Debug)]
pub struct SendStore<'m, B, const SIZE: usize, const BLOCKS: usize> {
    /// The first octet not acknowledged: SND.UNA, past our SYN.
    start: SequenceNumber,
    /// No block of it is empty, and all but the first lie wholly past
    /// `start`.
    pieces: Deque<Piece<'m, B, SIZE>, BLOCKS>,
}

/// A block the store does not take, and why.
#[derive(Debug)]
pub struct GiveRefused<'m, B, const SIZE: usize> {
    pub block: Block<'m, B, SIZE>,
    pub reason: GiveRefusal,
}

/// Why a block is not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GiveRefusal {
    /// It has no octet, so no acknowledgement would ever send it home.
    Empty,
    /// The store has all its blocks: one goes with an acknowledgement.
    Full,
}

/// The numbers asked for are not all in the store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotHeld;

impl<'m, B, const SIZE: usize, const BLOCKS: usize> SendStore<'m, B, SIZE, BLOCKS> {
    /// An empty store in its place, before [`Self::begin`].
    #[must_use]
    pub const fn new() -> Self {
        const {
            if store_span(SIZE, BLOCKS).is_none() {
                panic!("a store holds some octets, and less than 2^30");
            }
        };
        Self {
            start: SequenceNumber::new(0),
            pieces: Deque::new(),
        }
    }

    /// Begin a stream whose first octet is `first`. What an earlier stream
    /// left goes to `pool`.
    pub fn begin<const N: usize>(
        &mut self,
        first: SequenceNumber,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) {
        self.release(pool);
        self.start = first;
    }

    /// Give every block to `pool`: the stream ends here, sent or not.
    pub fn release<const N: usize>(&mut self, pool: &mut Pool<'m, B, SIZE, N>) {
        self.start = self.end();
        while let Some(piece) = self.pieces.pop_front() {
            pool.give(piece.block);
        }
    }

    /// The first octet not acknowledged.
    #[must_use]
    pub const fn start(&self) -> SequenceNumber {
        self.start
    }

    /// The number the next octet given takes.
    #[must_use]
    pub fn end(&self) -> SequenceNumber {
        self.pieces.back().map_or(self.start, |piece| piece.end)
    }

    /// The blocks held.
    #[cfg(test)]
    #[must_use]
    pub const fn blocks(&self) -> usize {
        self.pieces.len()
    }

    /// Take `block` behind the others: its octets are the stream's next.
    ///
    /// # Errors
    /// [`GiveRefused`], with the block.
    pub fn give(&mut self, block: Block<'m, B, SIZE>) -> Result<(), GiveRefused<'m, B, SIZE>> {
        let octets = block.octets().len();
        if octets == 0 {
            let reason = GiveRefusal::Empty;
            return Err(GiveRefused { block, reason });
        }
        let end = self.end().plus(Span::up_to(octets));
        self.pieces
            .push_back(Piece { end, block })
            .map_err(|Piece { block, .. }| GiveRefused {
                block,
                reason: GiveRefusal::Full,
            })
    }

    /// Copy the stream's octets from `at` into the whole of `room`, and add
    /// them to `sum`: one read of them.
    ///
    /// # Errors
    /// [`NotHeld`]: some of them are acknowledged already, or not given yet.
    /// Nothing was written.
    pub fn cut(
        &self,
        at: SequenceNumber,
        room: &mut [u8],
        mut sum: Checksum,
    ) -> Result<Checksum, NotHeld> {
        let asked = Span::up_to(room.len());
        let left = self.ahead(at).and_then(|()| ahead(at, self.end()))?;
        if asked > left {
            return Err(NotHeld);
        }
        let passed = |piece: &Piece<'m, B, SIZE>| ahead(piece.end, at).is_ok();
        let (older, newer) = self.pieces.as_slices();
        // One of the two halves holds it: the older, if its last block ends
        // past `at`.
        let (first, then) = match older.last() {
            Some(last) if !passed(last) => (older, newer),
            _ => (newer, &[][..]),
        };
        let from = first.partition_point(passed);
        let mut at = at;
        let mut room = room;
        for piece in first.iter().skip(from).chain(then) {
            if room.is_empty() {
                break;
            }
            let octets = piece.block.octets();
            let rest = ahead(at, piece.end)?.octets();
            let skip = octets.len().saturating_sub(rest);
            let octets = octets.get(skip..).ok_or(NotHeld)?;
            let octets = octets.get(..room.len()).unwrap_or(octets);
            sum = sum.copied(octets, room).map_err(|_| NotHeld)?;
            at = at.plus(Span::up_to(octets.len()));
            room = room.get_mut(octets.len()..).ok_or(NotHeld)?;
        }
        Ok(sum)
    }

    /// The peer has every octet before `to`. Each block that lies wholly
    /// before it goes to `pool`.
    ///
    /// # Errors
    /// [`NotHeld`]: `to` is before the first octet not acknowledged, or past
    /// the last one given. Nothing changed.
    pub fn acknowledge<const N: usize>(
        &mut self,
        to: SequenceNumber,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) -> Result<(), NotHeld> {
        self.ahead(to)?;
        ahead(to, self.end())?;
        self.start = to;
        while let Some(piece) = self
            .pieces
            .pop_front_if(|piece| ahead(piece.end, to).is_ok())
        {
            pool.give(piece.block);
        }
        Ok(())
    }

    /// Whether `at` is the first octet not acknowledged or past it.
    fn ahead(&self, at: SequenceNumber) -> Result<(), NotHeld> {
        ahead(self.start, at).map(|_| ())
    }
}

impl<B, const SIZE: usize, const BLOCKS: usize> Default for SendStore<'_, B, SIZE, BLOCKS> {
    fn default() -> Self {
        Self::new()
    }
}

/// How far `to` is ahead of `from`.
const fn ahead(from: SequenceNumber, to: SequenceNumber) -> Result<Span, NotHeld> {
    match from.to(to) {
        Way::Ahead(span) => Ok(span),
        Way::Behind => Err(NotHeld),
    }
}

#[cfg(test)]
mod tests;
