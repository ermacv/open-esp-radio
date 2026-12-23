//! A circulation: `DEPTH` tickets that go down by a queue, each with a
//! value, and up by a latch, by their index alone. The tickets are the
//! buffers' handles of a memory of `DEPTH` buffers: what holds one may
//! write its buffer, what sends it down gives the buffer up.
//!
//! Neither end can refuse. The down queue has a cell for every ticket, and
//! the up latch a bit for every ticket, so a send and a raise answer
//! nothing. The proof is the _brand: a [`Grant`] is made only by
//! [`generation`], once a scope, and a circulation's split consumes it and
//! mints the brand's `DEPTH` tickets. No other value of the brand can be
//! made, so no queue holds more values than it has cells.
//!
//! **One circulation a brand.** A second circulation takes a scope of its
//! own. This is a limit of the language: two types cannot be proven
//! different at compile time, a fresh lifetime of a scope can.
//!
//! A ticket of another scope does not enter:
//!
//! ```compile_fail
//! use oer_portable_memory_hand_over::{Circulation, generation};
//! async fn two(a: &mut Circulation<u8, 2>, b: &mut Circulation<u8, 2>) {
//!     generation(async |grant| {
//!         let first = a.split(grant);
//!         generation(async |other| {
//!             let mut second = b.split(other);
//!             let [ticket, _] = first.tickets;
//!             second.send.send(ticket, 1);
//!         })
//!         .await;
//!     })
//!     .await;
//! }
//! ```
//!
//! Its own scope's does:
//!
//! ```
//! use oer_portable_memory_hand_over::{Circulation, generation};
//! async fn two(a: &mut Circulation<u8, 2>, b: &mut Circulation<u8, 2>) {
//!     generation(async |grant| {
//!         let _first = a.split(grant);
//!         generation(async |other| {
//!             let mut second = b.split(other);
//!             let [ticket, _] = second.tickets;
//!             second.send.send(ticket, 1);
//!         })
//!         .await;
//!     })
//!     .await;
//! }
//! ```
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::marker::PhantomData;

use oer_portable_values_bounded::{Index, lacks};

use super::AffineSpscQueue;
use crate::latch::{Latch, LatchSet};

/// The brand of one scope, invariant in `'id`: a marker, which names a
/// brand and proves nothing. What proves a brand fresh is a [`Grant`].
pub(crate) struct Brand<'id>(PhantomData<fn(&'id ()) -> &'id ()>);

impl<'id> Brand<'id> {
    /// The marker of `'id`.
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

impl Default for Brand<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Brand<'_> {
    fn clone(&self) -> Self {
        *self
    }
}

impl Copy for Brand<'_> {}

impl core::fmt::Debug for Brand<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Brand")
    }
}

/// The proof that the brand `'id` is new and held by nothing: made by
/// [`generation`] alone, neither `Copy` nor `Clone`, consumed by a
/// circulation's split.
#[derive(Debug)]
pub struct Grant<'id> {
    _brand: Brand<'id>,
}

// A second grant would mint a brand's tickets twice.
lacks!(Grant<'static>: Clone, Copy, Default);

/// Run `body` with a fresh brand and its one grant. Nothing branded by
/// `'id` leaves `body`; a nested scope has its own brand. The body's future
/// is made here, before the caller's first poll, so a large body is not
/// made a second time inside another future.
pub fn generation<R>(body: impl for<'id> AsyncFnOnce(Grant<'id>) -> R) -> impl Future<Output = R> {
    body(Grant {
        _brand: Brand::new(),
    })
}

/// One buffer's ticket: its index among the circulation's `DEPTH`, of the
/// brand `'id`. Neither `Copy` nor `Clone`: one holder a buffer.
#[derive(Debug)]
#[must_use = "a ticket is a buffer: send it down, raise it up or give it to the reunion"]
pub struct Ticket<'id, const DEPTH: usize> {
    index: Index<DEPTH>,
    _brand: Brand<'id>,
}

// The queue writes a ticket's cell without a look at the consumer's cursor: a
// second ticket of one index would write over a value that was not read.
lacks!(Ticket<'static, 2>: Clone, Copy, Default);

impl<'id, const DEPTH: usize> Ticket<'id, DEPTH> {
    const fn new(index: Index<DEPTH>) -> Self {
        Self {
            index,
            _brand: Brand::new(),
        }
    }

    /// The buffer's index.
    pub const fn index(&self) -> Index<DEPTH> {
        self.index
    }
}

/// The tickets the latch holds: a bit a ticket, its index's.
#[derive(Clone, Copy)]
struct Raised<const DEPTH: usize>(u32);

impl<const DEPTH: usize> LatchSet for Raised<DEPTH> {
    fn word(self) -> u32 {
        self.0
    }

    fn of_word(word: u32) -> Self {
        Self(word)
    }
}

impl<const DEPTH: usize> Raised<DEPTH> {
    /// The bit of `index`. `DEPTH` is at most 32 (`Circulation::new`), so
    /// the shift's amount is below the word's width and does not wrap.
    const fn of(index: Index<DEPTH>) -> Self {
        Self(1_u32.wrapping_shl(index.to_u32()))
    }
}

/// The place of a circulation of `DEPTH` buffers whose tickets go down with
/// a value of `T`: built empty in a static, split by a grant.
pub struct Circulation<T, const DEPTH: usize> {
    down: AffineSpscQueue<(Index<DEPTH>, T), DEPTH>,
    up: Latch<Raised<DEPTH>>,
}

impl<T, const DEPTH: usize> Default for Circulation<T, DEPTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const DEPTH: usize> Circulation<T, DEPTH> {
    /// The place, empty. Its tickets fit the latch's word.
    ///
    /// ```compile_fail,E0080
    /// use oer_portable_memory_hand_over::Circulation;
    /// let place = Circulation::<u8, 33>::new();
    /// ```
    pub const fn new() -> Self {
        const {
            if DEPTH > 32 {
                panic!("a circulation's tickets fit the latch's word: 32 at most");
            }
        }
        Self {
            down: AffineSpscQueue::new(),
            up: Latch::new(),
        }
    }

    /// The four ends and the brand's `DEPTH` tickets, the grant consumed.
    /// What an earlier circulation of this place left without its reunion
    /// (its ends dropped, a scope unwound) is dropped first: the new
    /// tickets count from an empty queue and an empty latch. After a
    /// reunion there is nothing to drop.
    pub fn split<'place, 'id>(
        &'place mut self,
        grant: Grant<'id>,
    ) -> Circulating<'place, 'id, T, DEPTH> {
        let Grant { _brand: _ } = grant;
        self.down.drain();
        self.up.clear();
        let place: &'place Self = self;
        Circulating {
            send: CirculationSend {
                place,
                _brand: Brand::new(),
                _not_sync: PhantomData,
            },
            receive: CirculationReceive {
                place,
                _brand: Brand::new(),
                _not_sync: PhantomData,
            },
            raise: CirculationRaise {
                place,
                _brand: Brand::new(),
                _not_sync: PhantomData,
            },
            take: CirculationTake {
                place,
                _brand: Brand::new(),
                _not_sync: PhantomData,
            },
            tickets: Index::<DEPTH>::every().map(Ticket::new),
        }
    }

    /// The reunion of [`Self::split`]: the down queue's two ends, the up
    /// latch's reader and every ticket, so the queue and the latch hold
    /// nothing. It cannot refuse. The tickets cross by value: their count
    /// is the type. The up latch's raiser stays with the port it was given
    /// to, which ends it with its own take-down: no ticket is left for it
    /// to raise, and the place is not split again while it lives.
    pub fn reunite<'place, 'id>(
        ends: Ends<'place, 'id, T, DEPTH>,
        tickets: [Ticket<'id, DEPTH>; DEPTH],
    ) -> Whole<'id> {
        let Ends {
            send,
            receive,
            take,
        } = ends;
        let CirculationSend { .. } = send;
        let CirculationReceive { .. } = receive;
        let CirculationTake { .. } = take;
        for Ticket {
            index: _,
            _brand: _,
        } in tickets
        {}
        Whole {
            _brand: Brand::new(),
        }
    }
}

/// What a split gives: the four ends and the tickets.
pub struct Circulating<'place, 'id, T, const DEPTH: usize> {
    /// The down queue's sender: the holder of free tickets.
    pub send: CirculationSend<'place, 'id, T, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, 'id, T, DEPTH>,
    /// The up latch's raiser.
    pub raise: CirculationRaise<'place, 'id, T, DEPTH>,
    /// The up latch's reader: the holder of free tickets.
    pub take: CirculationTake<'place, 'id, T, DEPTH>,
    /// Every ticket, free.
    pub tickets: [Ticket<'id, DEPTH>; DEPTH],
}

/// The ends the reunion takes: all but the up latch's raiser, the port's.
pub struct Ends<'place, 'id, T, const DEPTH: usize> {
    /// The down queue's sender.
    pub send: CirculationSend<'place, 'id, T, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, 'id, T, DEPTH>,
    /// The up latch's reader.
    pub take: CirculationTake<'place, 'id, T, DEPTH>,
}

/// The reunion's proof: every ticket of `'id` came back, the place is
/// empty.
#[derive(Debug)]
#[must_use = "the proof that the memory is whole is what its retirement takes"]
pub struct Whole<'id> {
    _brand: Brand<'id>,
}

/// The down queue's one sender. Neither `Copy` nor `Clone`.
pub struct CirculationSend<'place, 'id, T, const DEPTH: usize> {
    place: &'place Circulation<T, DEPTH>,
    _brand: Brand<'id>,
    // Moving the end is valid; sharing it between two producers is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, const DEPTH: usize> CirculationSend<'_, 'id, T, DEPTH> {
    /// Send `ticket`'s buffer down with `value`. It cannot refuse: the
    /// queue has a cell for every ticket of its brand.
    pub fn send(&mut self, ticket: Ticket<'id, DEPTH>, value: T) {
        let Ticket { index, _brand: _ } = ticket;
        let queue = &self.place.down;
        // ORDERING: Relaxed: the producer reads its own cursor, which only it
        // writes. The cell's vacancy is the ticket's proof, not the
        // consumer's cursor (`AffineSpscQueue::publish`).
        let producer = queue.producer.load(core::sync::atomic::Ordering::Relaxed);
        queue.publish(producer, (index, value));
    }
}

/// The down queue's one receiver. Neither `Copy` nor `Clone`.
pub struct CirculationReceive<'place, 'id, T, const DEPTH: usize> {
    place: &'place Circulation<T, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, const DEPTH: usize> CirculationReceive<'_, 'id, T, DEPTH> {
    /// The next buffer sent down, its ticket with it; `None` while none
    /// waits.
    pub fn receive(&mut self) -> Option<(Ticket<'id, DEPTH>, T)> {
        self.place
            .down
            .try_receive()
            .ok()
            .map(|(index, value)| (Ticket::new(index), value))
    }
}

/// The up latch's one raiser. Neither `Copy` nor `Clone`.
pub struct CirculationRaise<'place, 'id, T, const DEPTH: usize> {
    place: &'place Circulation<T, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, const DEPTH: usize> CirculationRaise<'_, 'id, T, DEPTH> {
    /// Give `ticket`'s buffer up. It cannot refuse: the latch has a bit for
    /// every ticket of its brand, and one ticket an index exists.
    pub fn raise(&self, ticket: Ticket<'id, DEPTH>) {
        let Ticket { index, _brand: _ } = ticket;
        self.place.up.raise_set(Raised::of(index));
    }
}

/// The up latch's one reader. Neither `Copy` nor `Clone`.
pub struct CirculationTake<'place, 'id, T, const DEPTH: usize> {
    place: &'place Circulation<T, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, const DEPTH: usize> CirculationTake<'_, 'id, T, DEPTH> {
    /// Every buffer given up since the last take, by its ticket.
    pub fn take(&mut self) -> Tickets<'id, DEPTH> {
        Tickets {
            raised: self.place.up.take_set(),
            next: Some(Index::constant::<0>()),
            _brand: Brand::new(),
        }
    }
}

/// The tickets one take holds, in their indices' order.
#[must_use = "the tickets taken are buffers: dropping them loses the buffers until the next split"]
pub struct Tickets<'id, const DEPTH: usize> {
    raised: Raised<DEPTH>,
    next: Option<Index<DEPTH>>,
    _brand: Brand<'id>,
}

impl<'id, const DEPTH: usize> Iterator for Tickets<'id, DEPTH> {
    type Item = Ticket<'id, DEPTH>;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(index) = self.next {
            self.next = index.next();
            if self.raised.0 & Raised::of(index).0 != 0 {
                return Some(Ticket::new(index));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
