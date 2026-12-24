//! A circulation: `DEPTH` tickets that go down by a queue, each with a
//! value, and come up by another, each with its end. The tickets are the
//! buffers' handles of a memory of `DEPTH` buffers, or the permits of `DEPTH`
//! commands: what holds one may write its buffer or give its command, and what
//! sends it down has neither until it comes up.
//!
//! Neither end can refuse. Each queue has a cell for every ticket, so a send
//! and a raise answer nothing. The proof is the _brand: a [`Grant`] is made only by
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
//! async fn two(a: &mut Circulation<u8, (), 2>, b: &mut Circulation<u8, (), 2>) {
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
//! async fn two(a: &mut Circulation<u8, (), 2>, b: &mut Circulation<u8, (), 2>) {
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

use oer_portable_values_bounded::Index;

use super::AffineSpscQueue;
use crate::word::Word;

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

/// The place of a circulation of `DEPTH` tickets, which go down with a value of
/// `T` and come up with an end of `E`: built empty in a static, split by a
/// grant. `E` is `()` where that a ticket came up says it all.
pub struct Circulation<T, E, const DEPTH: usize> {
    down: AffineSpscQueue<(Index<DEPTH>, T), DEPTH>,
    up: AffineSpscQueue<(Index<DEPTH>, E), DEPTH>,
}

impl<T, E, const DEPTH: usize> Default for Circulation<T, E, DEPTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, E, const DEPTH: usize> Circulation<T, E, DEPTH> {
    /// The place, empty.
    pub const fn new() -> Self {
        Self {
            down: AffineSpscQueue::new(),
            up: AffineSpscQueue::new(),
        }
    }

    /// The four ends and the brand's `DEPTH` tickets, the grant consumed.
    /// What an earlier circulation of this place left without its reunion
    /// (its ends dropped, a scope unwound) is dropped first: the new
    /// tickets count from two empty queues. After a reunion there is nothing
    /// to drop.
    pub fn split<'place, 'id>(
        &'place mut self,
        grant: Grant<'id>,
    ) -> Circulating<'place, 'id, T, E, DEPTH> {
        let Grant { _brand: _ } = grant;
        self.down.drain();
        self.up.drain();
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
            tickets: Index::<DEPTH>::array().map(Ticket::new),
        }
    }

    /// The reunion of [`Self::split`]: the down queue's two ends, the up
    /// queue's reader and every ticket, so the queues hold nothing. It cannot
    /// refuse. The tickets cross by value: their count is the type. The up
    /// queue's raiser stays with the one it was given to, which ends it with
    /// its own take-down: no ticket is left for it to raise, and the place is
    /// not split again while it lives.
    pub fn reunite<'place, 'id>(
        ends: Ends<'place, 'id, T, E, DEPTH>,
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
pub struct Circulating<'place, 'id, T, E, const DEPTH: usize> {
    /// The down queue's sender: the holder of free tickets.
    pub send: CirculationSend<'place, 'id, T, E, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, 'id, T, E, DEPTH>,
    /// The up queue's raiser.
    pub raise: CirculationRaise<'place, 'id, T, E, DEPTH>,
    /// The up queue's reader: the holder of free tickets.
    pub take: CirculationTake<'place, 'id, T, E, DEPTH>,
    /// Every ticket, free.
    pub tickets: [Ticket<'id, DEPTH>; DEPTH],
}

/// The ends the reunion takes: all but the up queue's raiser.
pub struct Ends<'place, 'id, T, E, const DEPTH: usize> {
    /// The down queue's sender.
    pub send: CirculationSend<'place, 'id, T, E, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, 'id, T, E, DEPTH>,
    /// The up queue's reader.
    pub take: CirculationTake<'place, 'id, T, E, DEPTH>,
}

/// The reunion's proof: every ticket of `'id` came back, the place is
/// empty.
#[derive(Debug)]
#[must_use = "the proof that the memory is whole is what its retirement takes"]
pub struct Whole<'id> {
    _brand: Brand<'id>,
}

/// The down queue's one sender. Neither `Copy` nor `Clone`.
pub struct CirculationSend<'place, 'id, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<'id>,
    // Moving the end is valid; sharing it between two producers is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, E, const DEPTH: usize> CirculationSend<'_, 'id, T, E, DEPTH> {
    /// Send `ticket`'s buffer down with `value`. It cannot refuse: the
    /// queue has a cell for every ticket of its brand.
    pub fn send(&mut self, ticket: Ticket<'id, DEPTH>, value: T) {
        let Ticket { index, _brand: _ } = ticket;
        // The cell's vacancy is the ticket's proof, not the consumer's cursor
        // (`AffineSpscQueue::publish`).
        self.place
            .down
            .publish(self.place.down.producer.own(), (index, value));
    }
}

/// The down queue's one receiver. Neither `Copy` nor `Clone`.
pub struct CirculationReceive<'place, 'id, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, E, const DEPTH: usize> CirculationReceive<'_, 'id, T, E, DEPTH> {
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

/// The up queue's one raiser. Neither `Copy` nor `Clone`.
pub struct CirculationRaise<'place, 'id, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, E, const DEPTH: usize> CirculationRaise<'_, 'id, T, E, DEPTH> {
    /// Give `ticket` up with its `end`, behind those given up before. It cannot
    /// refuse: the queue has a cell for every ticket of its brand.
    pub fn raise(&mut self, ticket: Ticket<'id, DEPTH>, end: E) {
        let Ticket { index, _brand: _ } = ticket;
        self.place
            .up
            .publish(self.place.up.producer.own(), (index, end));
    }
}

/// The up queue's one reader. Neither `Copy` nor `Clone`.
pub struct CirculationTake<'place, 'id, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<'id>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'id, T, E, const DEPTH: usize> CirculationTake<'_, 'id, T, E, DEPTH> {
    /// The next ticket given up, with its end, in the order they were; `None` while
    /// none is.
    #[must_use = "a ticket taken and dropped is lost until the next split"]
    pub fn take(&mut self) -> Option<(Ticket<'id, DEPTH>, E)> {
        self.place
            .up
            .try_receive()
            .ok()
            .map(|(index, end)| (Ticket::new(index), end))
    }
}

#[cfg(test)]
mod tests;
