//! The keeper of a receive walk: what is done with each unit a walk offers,
//! where its spares rest, the queue the units cross on and the long places it lends.
//!
//! A walk is a service of a receive list, given by its order
//! ([`Walk`]). The keeper sees a unit
//! as a buffer's handle and a length, a chain as bytes to join; it reads no
//! frame, knows no descriptor and names no chip. Its policy, unit by unit in
//! the walk's order:
//!
//! - a single unit is rebound for a spare and its buffer goes down; with no
//!   spare it is left, and the service stops;
//! - a chain is joined into a long place, which goes down; a chain longer
//!   than a place is discarded and counted; with no place it is left, and the
//!   service stops.
//!
//! An entry keeps one order, so that nothing is taken before the
//! step that could still refuse has answered: the slot down reserved; the
//! unit asked for the proof of its exchange or its fit; the spare or the place
//! taken; the walk's atom; the send.
//!
//! What the walk's hardware must not do is not the keeper's: the walk's end
//! is its order's, taken by the order's caller after the keeper is done.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(test)]
extern crate std;

use oer_ip_espressif_wifi_mac_receive_order::{
    CopyRefused, FrameBytes, Offered, Port, RebindBlocked, UnitBytes, Walk,
};
use oer_portable_memory_dma::arena::{Brand, Handle, HandleSet};
use oer_portable_memory_hand_over::{AffineSpscSender, Lender, Lent};

#[cfg(test)]
mod tests;

/// Where the spares rest between whoever gives one back and the keeper, which takes them. It
/// has room for every one of them, so a spare given is never refused; which one is taken is of no
/// weight.
pub trait Spares {
    /// A buffer's handle.
    type Buffer;

    /// `buffer` rests there.
    fn put(&self, buffer: Self::Buffer);

    /// One spare, if one rests there.
    fn pick(&self) -> Option<Self::Buffer>;
}

impl<B: Brand> Spares for HandleSet<B> {
    type Buffer = Handle<B>;

    fn put(&self, buffer: Handle<B>) {
        Self::put(self, buffer);
    }

    fn pick(&self) -> Option<Handle<B>> {
        Self::pick(self)
    }
}

/// A long place: `L` bytes a chain is joined into, lent by its owner, with its way home.
pub type Place<'p, const L: usize> = Lent<'p, &'p mut [u8; L]>;

/// What goes down: a frame with its bytes.
///
/// Its buffer is a bare handle where the brand is an arena's, and no owner that goes home by itself: that
/// home is where the units of the network come back to, and the port's round counts each that comes for a
/// place that was lent. So whoever takes one gives it on, to a place of the port's or to the spares.
#[derive(Debug)]
#[must_use = "a unit that is let go takes its buffer out of the ring's for good"]
pub enum Down<'p, B, const L: usize> {
    /// A single unit's buffer, rebound: its frame's bytes.
    Rebound {
        /// The buffer, CPU-held.
        buffer: B,
        /// Its frame's bytes.
        len: FrameBytes,
    },
    /// A chain joined into a long place from its unit's first octet: its
    /// header, then its frame, as they lie in a rebound unit's buffer.
    Joined {
        /// The place.
        place: Place<'p, L>,
        /// Its unit's bytes, its header's included.
        len: UnitBytes,
    },
}

/// The keeper's spares and its ends of its two queues, held in its owner's place, for
/// units of `LONGEST` bytes at most, their headers' included: a long place of `L` bytes holds the
/// longest, checked at monomorphization.
///
/// ```compile_fail,E0080
/// use oer_portable_memory_hand_over::{AffineSpscQueue, Lending};
/// use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Spares};
/// use oer_ip_espressif_wifi_mac_model::{Buffer, Model};
/// use oer_ip_espressif_wifi_mac_receive_order::ReceiveList;
/// # struct Nowhere;
/// # impl Spares for Nowhere {
/// #     type Buffer = Buffer;
/// #     fn put(&self, _: Buffer) {}
/// #     fn pick(&self) -> Option<Buffer> { None }
/// # }
/// let mut down = AffineSpscQueue::<Down<'_, Buffer, 1_500>, 4>::new();
/// let store = Box::leak(Box::new([[0; 1_500]; 2]));
/// let places = Box::leak(Box::new(Lending::<_, 2>::new()));
/// let mut ends = Ends::<'_, '_, Nowhere, 1_500, 1_600, 4, 2> {
///     down: down.split().0,
///     spares: &Nowhere,
///     places: places.of(store.each_mut()).0,
/// };
/// // A place of 1 500 bytes for units of 1 600: refused.
/// let mut model = Model::<4>::published();
/// let mut list = ReceiveList::<4>::published::<Model<4>, 0>();
/// let _ = ends.serve(&mut list.walk(&mut model));
/// ```
pub struct Ends<
    'q,
    'p,
    S: Spares,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    /// Units down.
    pub down: AffineSpscSender<'q, Down<'p, S::Buffer, L>, DOWN>,
    /// Where the spares rest.
    pub spares: &'q S,
    /// The long places, each lent with a joined unit and its ways home.
    pub places: Lender<'p, &'p mut [u8; L], PLACES>,
}

/// MEASURE: the longest join, in cycles of the hart.
pub const JOIN: oer_portable_memory_placement::UncachedRef<core::sync::atomic::AtomicU32> =
    JOINS.shared();
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static JOINS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0), shared, in "measure_join";
}

/// Why a service stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// The walk offered nothing more.
    Walked,
    /// The down queue was full; the next unit, if any, was not asked.
    DownFull,
    /// A single unit was left: no spare.
    NoSpare,
    /// A chain was left: no long place.
    NoPlace,
    /// A unit was left: the order's reason.
    Blocked(RebindBlocked),
}

/// A service's report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Served {
    /// Single units rebound and sent down.
    pub rebound: u32,
    /// Chains joined and sent down.
    pub joined: u32,
    /// Chains longer than a place, discarded.
    pub longer: u32,
    /// Why it stopped.
    pub stop: Stop,
}

/// What became of one unit.
enum Entry {
    Rebound,
    Joined,
    Longer,
    Stopped(Stop),
}

impl<S: Spares, const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>
    Ends<'_, '_, S, L, LONGEST, DOWN, PLACES>
{
    /// One service of `walk`: its units, in its order, until one is left or
    /// the walk offers nothing more.
    pub fn serve<const N: usize, P: Port<N, Buffer = S::Buffer>>(
        &mut self,
        walk: &mut Walk<'_, N, P>,
    ) -> Served {
        const {
            if L < LONGEST {
                panic!("a long place holds the longest unit");
            }
        }
        let mut served = Served {
            rebound: 0,
            joined: 0,
            longer: 0,
            stop: Stop::Walked,
        };
        loop {
            match self.entry(walk) {
                Entry::Rebound => served.rebound = served.rebound.saturating_add(1),
                Entry::Joined => served.joined = served.joined.saturating_add(1),
                Entry::Longer => served.longer = served.longer.saturating_add(1),
                Entry::Stopped(stop) => {
                    served.stop = stop;
                    return served;
                }
            }
        }
    }

    /// One unit, in the entry's order.
    fn entry<const N: usize, P: Port<N, Buffer = S::Buffer>>(
        &mut self,
        walk: &mut Walk<'_, N, P>,
    ) -> Entry {
        let Ok(permit) = self.down.try_reserve() else {
            return Entry::Stopped(Stop::DownFull);
        };
        let Some(unit) = walk.next_unit() else {
            return Entry::Stopped(Stop::Walked);
        };
        match unit {
            Offered::Single(single) => {
                let len = single.len();
                let exchange = match single.exchange() {
                    Ok(exchange) => exchange,
                    Err((blocked, _left)) => return Entry::Stopped(Stop::Blocked(blocked)),
                };
                let Some(spare) = self.spares.pick() else {
                    return Entry::Stopped(Stop::NoSpare);
                };
                let buffer = exchange.rebind(spare);
                permit.send(Down::Rebound { buffer, len });
                Entry::Rebound
            }
            Offered::Chain(chain) => match chain.fit::<L>() {
                Ok(fit) => {
                    let Some(mut place) = self.places.lend() else {
                        return Entry::Stopped(Stop::NoPlace);
                    };
                    let began = oer_portable_machine_riscv::cycle32();
                    let len = fit.join(&mut place);
                    let took = oer_portable_machine_riscv::cycle32().since(began).count();
                    JOIN.fetch_max(took, core::sync::atomic::Ordering::Relaxed);
                    permit.send(Down::Joined { place, len });
                    Entry::Joined
                }
                Err((CopyRefused::Short { .. }, chain)) => match chain.discard() {
                    Ok(()) => Entry::Longer,
                    Err((blocked, _left)) => Entry::Stopped(Stop::Blocked(blocked)),
                },
                Err((CopyRefused::Blocked(blocked), _left)) => {
                    Entry::Stopped(Stop::Blocked(blocked))
                }
            },
        }
    }
}
