//! A circulation: `DEPTH` tickets that go down by a queue, each with a
//! value, and come up by another, each with its end. The tickets are the
//! buffers' handles of a memory of `DEPTH` buffers, or the permits of `DEPTH`
//! commands: what holds one may write its buffer or give its command, and what
//! sends it down has neither until it comes up.
//!
//! Neither end can refuse. Each queue has a cell for every ticket, so a send
//! and a raise answer nothing. The proof is the brand, a type: a [`Grant`] of it is
//! made once, a circulation's split consumes it and mints the brand's `DEPTH`
//! tickets. No other value of the brand can be made, so no queue holds more
//! values than it has cells.
//!
//! **One circulation a brand.** A brand is new for one of two reasons, and a second
//! circulation takes another of either:
//!
//! - it is a [`Scope`], the fresh lifetime of one body ([`generation`]). Nothing of it
//!   leaves the body;
//! - it is a [`Single`], a type of one value in the program's life, which the grant uses
//!   up ([`Grant::of`]): a right of the program's series. Its ends go wherever the place
//!   does, to a level's task among them, and its place is split once.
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
//!
//! Two rights of a program are two circulations:
//!
//! ```
//! use oer_portable_memory_hand_over::{Circulation, Grant};
//! use oer_portable_memory_placement::{Program, Rights};
//! fn two(
//!     rights: Rights<Program>,
//!     a: &'static mut Circulation<u8, (), 2>,
//!     b: &'static mut Circulation<u8, (), 2>,
//! ) {
//!     let (one, rights) = rights.next();
//!     let (other, _rest) = rights.next();
//!     let mut first = a.split(Grant::of(one));
//!     let mut second = b.split(Grant::of(other));
//!     let [ticket, _] = first.tickets;
//!     first.send.send(ticket, 1);
//!     let [ticket, _] = second.tickets;
//!     second.send.send(ticket, 1);
//! }
//! ```
//!
//! One right is not two:
//!
//! ```compile_fail,E0382
//! use oer_portable_memory_hand_over::{Circulation, Grant};
//! use oer_portable_memory_placement::{Program, Right};
//! fn two(
//!     right: Right<Program>,
//!     a: &'static mut Circulation<u8, (), 2>,
//!     b: &'static mut Circulation<u8, (), 2>,
//! ) {
//!     let _first = a.split(Grant::of(right));
//!     let _second = b.split(Grant::of(right));
//! }
//! ```
//!
//! And a ticket of another right does not enter:
//!
//! ```compile_fail,E0308
//! use oer_portable_memory_hand_over::{Circulation, Grant};
//! use oer_portable_memory_placement::{Program, Rights};
//! fn two(
//!     rights: Rights<Program>,
//!     a: &'static mut Circulation<u8, (), 2>,
//!     b: &'static mut Circulation<u8, (), 2>,
//! ) {
//!     let (one, rights) = rights.next();
//!     let (other, _rest) = rights.next();
//!     let first = a.split(Grant::of(one));
//!     let mut second = b.split(Grant::of(other));
//!     let [ticket, _] = first.tickets;
//!     second.send.send(ticket, 1);
//! }
//! ```
//!
//! What may be made twice is no brand:
//!
//! ```compile_fail,E0277
//! use oer_portable_memory_hand_over::Grant;
//! let _grant = Grant::of(());
//! ```
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::fmt::{Debug, Formatter};
use core::marker::PhantomData;

use oer_portable_memory_placement::Single;
use oer_portable_values_bounded::Index;

use super::{AffineSpscQueue, Leaves};

/// The marker of the brand `G`, invariant in it, so no other brand stands for it. It names a
/// brand and proves nothing. What proves a brand new is a [`Grant`].
type Brand<G> = PhantomData<fn(G) -> G>;

/// The brand of one scope: the lifetime that [`generation`] gives its body.
#[derive(Debug)]
pub struct Scope<'id>(PhantomData<fn(&'id ()) -> &'id ()>);

/// The proof that the brand `G` is new and held by nothing: made for a scope by
/// [`generation`] and for a value there is one of by [`Self::of`], neither `Copy` nor
/// `Clone`, consumed by a circulation's split.
#[must_use = "a grant is one circulation's: split its place by it"]
pub struct Grant<G> {
    _brand: Brand<G>,
}

impl<G> Debug for Grant<G> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Grant")
    }
}

impl<S: Single + 'static> Grant<S> {
    /// The grant of the brand `S`, for its one value, which is used up. No code makes a second
    /// value of `S`, so there is no second grant.
    pub fn of(single: S) -> Self {
        drop(single);
        Self {
            _brand: PhantomData,
        }
    }
}

/// Run `body` with a fresh brand and its one grant. Nothing branded by
/// `'id` leaves `body`; a nested scope has its own brand. The body's future
/// is made here, before the caller's first poll, so a large body is not
/// made a second time inside another future.
pub fn generation<R>(
    body: impl for<'id> AsyncFnOnce(Grant<Scope<'id>>) -> R,
) -> impl Future<Output = R> {
    body(Grant {
        _brand: PhantomData,
    })
}

/// One buffer's ticket: its index among the circulation's `DEPTH`, of the
/// brand `G`. Neither `Copy` nor `Clone`: one holder a buffer.
#[must_use = "a ticket is a buffer: send it down, raise it up or give it to the reunion"]
pub struct Ticket<G, const DEPTH: usize> {
    index: Index<DEPTH>,
    _brand: Brand<G>,
}

impl<G, const DEPTH: usize> Debug for Ticket<G, DEPTH> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> core::fmt::Result {
        formatter.debug_tuple("Ticket").field(&self.index).finish()
    }
}

impl<G, const DEPTH: usize> Ticket<G, DEPTH> {
    const fn new(index: Index<DEPTH>) -> Self {
        Self {
            index,
            _brand: PhantomData,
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
    pub fn split<'place, G>(
        &'place mut self,
        grant: Grant<G>,
    ) -> Circulating<'place, G, T, E, DEPTH> {
        let Grant { _brand: _ } = grant;
        self.down.drain();
        self.up.drain();
        let place: &'place Self = self;
        Circulating {
            send: CirculationSend {
                place,
                _brand: PhantomData,
                _not_sync: PhantomData,
            },
            receive: CirculationReceive {
                place,
                _brand: PhantomData,
                _not_sync: PhantomData,
            },
            raise: CirculationRaise {
                place,
                _brand: PhantomData,
                _not_sync: PhantomData,
            },
            take: CirculationTake {
                place,
                _brand: PhantomData,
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
    pub fn reunite<'place, G>(
        ends: Ends<'place, G, T, E, DEPTH>,
        tickets: [Ticket<G, DEPTH>; DEPTH],
    ) -> Whole<G> {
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
            _brand: PhantomData,
        }
    }
}

/// What a split gives: the four ends and the tickets.
pub struct Circulating<'place, G, T, E, const DEPTH: usize> {
    /// The down queue's sender: the holder of free tickets.
    pub send: CirculationSend<'place, G, T, E, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, G, T, E, DEPTH>,
    /// The up queue's raiser.
    pub raise: CirculationRaise<'place, G, T, E, DEPTH>,
    /// The up queue's reader: the holder of free tickets.
    pub take: CirculationTake<'place, G, T, E, DEPTH>,
    /// Every ticket, free.
    pub tickets: [Ticket<G, DEPTH>; DEPTH],
}

/// The ends the reunion takes: all but the up queue's raiser.
pub struct Ends<'place, G, T, E, const DEPTH: usize> {
    /// The down queue's sender.
    pub send: CirculationSend<'place, G, T, E, DEPTH>,
    /// The down queue's receiver.
    pub receive: CirculationReceive<'place, G, T, E, DEPTH>,
    /// The up queue's reader.
    pub take: CirculationTake<'place, G, T, E, DEPTH>,
}

/// The reunion's proof: every ticket of `G` came back, the place is
/// empty.
#[must_use = "the proof that the memory is whole is what its retirement takes"]
pub struct Whole<G> {
    _brand: Brand<G>,
}

impl<G> Debug for Whole<G> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Whole")
    }
}

/// The down queue's one sender. Neither `Copy` nor `Clone`.
pub struct CirculationSend<'place, G, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<G>,
    // Moving the end is valid; sharing it between two producers is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<G, T, E, const DEPTH: usize> CirculationSend<'_, G, T, E, DEPTH> {
    /// Send `ticket`'s buffer down with `value`. It cannot refuse: the
    /// queue has a cell for every ticket of its brand.
    pub fn send(&mut self, ticket: Ticket<G, DEPTH>, value: T) {
        let Ticket { index, _brand: _ } = ticket;
        // The cell's vacancy is the ticket's proof, not the consumer's cursor
        // (`AffineSpscQueue::publish`).
        self.place.down.publish_next((index, value));
    }
}

/// The down queue's one receiver. Neither `Copy` nor `Clone`.
pub struct CirculationReceive<'place, G, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<G>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<G, T, E, const DEPTH: usize> CirculationReceive<'_, G, T, E, DEPTH> {
    /// Whether none waits. One that is sent behind this look tells of itself as any other.
    pub fn is_empty(&self) -> bool {
        self.place.down.is_empty()
    }

    /// The next buffer sent down, its ticket with it; `None` while none
    /// waits.
    pub fn receive(&mut self) -> Option<(Ticket<G, DEPTH>, T)> {
        self.place
            .down
            .try_receive(Leaves::Octets)
            .ok()
            .map(|(index, value)| (Ticket::new(index), value))
    }
}

/// The up queue's one raiser. Neither `Copy` nor `Clone`.
pub struct CirculationRaise<'place, G, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<G>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<G, T, E, const DEPTH: usize> CirculationRaise<'_, G, T, E, DEPTH> {
    /// Give `ticket` up with its `end`, behind those given up before. It cannot
    /// refuse: the queue has a cell for every ticket of its brand.
    pub fn raise(&mut self, ticket: Ticket<G, DEPTH>, end: E) {
        let Ticket { index, _brand: _ } = ticket;
        self.place.up.publish_next((index, end));
    }
}

/// The up queue's one reader. Neither `Copy` nor `Clone`.
pub struct CirculationTake<'place, G, T, E, const DEPTH: usize> {
    place: &'place Circulation<T, E, DEPTH>,
    _brand: Brand<G>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<G, T, E, const DEPTH: usize> CirculationTake<'_, G, T, E, DEPTH> {
    /// Whether none was given up that was not taken.
    pub fn is_empty(&self) -> bool {
        self.place.up.is_empty()
    }

    /// The next ticket given up, with its end, in the order they were; `None` while
    /// none is.
    #[must_use = "a ticket taken and dropped is lost until the next split"]
    pub fn take(&mut self) -> Option<(Ticket<G, DEPTH>, E)> {
        self.place
            .up
            .try_receive(Leaves::Octets)
            .ok()
            .map(|(index, end)| (Ticket::new(index), end))
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
