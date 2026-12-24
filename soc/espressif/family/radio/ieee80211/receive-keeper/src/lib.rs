//! The keeper of a receive walk: what is done with each unit a walk offers,
//! where its spares rest and the queues the units and the long places cross on.
//!
//! A walk is a service of a receive list, given by its order (on the
//! ESP32-S31, `oer-soc-espressif-family-radio-ieee80211-receive-list`). The keeper sees a unit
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

use oer_portable_memory_dma::arena::{Brand, Handle, HandleSet};
use oer_portable_memory_hand_over::{AffineSpscReceiver, AffineSpscSender};

#[cfg(test)]
mod tests;

/// A unit a walk offers: one descriptor's frame, or a chain over several.
pub enum Unit<S, C> {
    /// A frame in one buffer.
    Single(S),
    /// A frame over several buffers.
    Chain(C),
}

/// What the keeper needs of a walk: its units, in order.
pub trait Walk {
    /// A buffer's handle.
    type Buffer;
    /// Why a unit may not leave now: the walk's own reason, carried to the
    /// keeper's report and never read.
    type Blocked;
    /// A single unit of this walk.
    type Single<'u>: Single<Buffer = Self::Buffer, Blocked = Self::Blocked>
    where
        Self: 'u;
    /// A chain of this walk.
    type Chain<'u>: Chain<Blocked = Self::Blocked>
    where
        Self: 'u;

    /// The next unit, or none. A unit let go stays in the walk, and the walk
    /// offers nothing after it.
    fn next_unit(&mut self) -> Option<Unit<Self::Single<'_>, Self::Chain<'_>>>;
}

/// A single unit.
pub trait Single: Sized {
    /// A buffer's handle.
    type Buffer;
    /// Why it may not leave now.
    type Blocked;
    /// The proof of its exchange.
    type Exchange: Exchange<Buffer = Self::Buffer>;

    /// Its frame's bytes.
    fn frame_len(&self) -> FrameBytes;

    /// Whether its buffer may leave for a spare: the proof, or what blocks it
    /// with the unit back. Nothing changes while it answers.
    ///
    /// # Errors
    ///
    /// What blocks, with the unit.
    fn exchange(self) -> Result<Self::Exchange, (Self::Blocked, Self)>;
}

/// A single unit inside the limits of its exchange.
pub trait Exchange {
    /// A buffer's handle.
    type Buffer;

    /// The unit's buffer out for `spare`.
    fn rebind(self, spare: Self::Buffer) -> Self::Buffer;
}

/// Why a chain does not fit a long place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FitRefused<K> {
    /// Its unit is longer than a place.
    Longer,
    /// It may not leave now.
    Blocked(K),
}

/// A chain.
pub trait Chain: Sized {
    /// Why it may not leave now.
    type Blocked;
    /// The proof that it may be joined into a place of `L` bytes.
    type Fit<const L: usize>: Fit<L>;

    /// Whether it may be joined into a place of `L` bytes: the proof, or what
    /// refuses with the chain back. Nothing changes while it answers.
    ///
    /// # Errors
    ///
    /// What refuses, with the chain.
    fn fit<const L: usize>(self) -> Result<Self::Fit<L>, (FitRefused<Self::Blocked>, Self)>;

    /// Its buffers re-armed unread.
    ///
    /// # Errors
    ///
    /// What blocks, with the chain.
    fn discard(self) -> Result<(), (Self::Blocked, Self)>;
}

/// A chain inside the limits of a join into a place of `L` bytes.
pub trait Fit<const L: usize> {
    /// The unit joined into `place` from its first octet, its header included:
    /// its bytes.
    fn join(self, place: &mut [u8; L]) -> UnitBytes;
}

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

/// A long place: `L` bytes a chain is joined into, lent by its owner.
pub type Place<'p, const L: usize> = &'p mut [u8; L];

/// The octets of a frame behind its header, as the hardware wrote them: a word more than the frame
/// itself at most.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameBytes(usize);

impl FrameBytes {
    /// `octets` of them.
    pub const fn new(octets: usize) -> Self {
        Self(octets)
    }

    /// Their number.
    pub const fn get(self) -> usize {
        self.0
    }
}

/// The octets of a unit from its first: its header, then its frame's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitBytes(usize);

impl UnitBytes {
    /// `octets` of them.
    pub const fn new(octets: usize) -> Self {
        Self(octets)
    }

    /// Their number.
    pub const fn get(self) -> usize {
        self.0
    }
}

/// What goes down: a frame with its bytes.
#[derive(Debug, Eq, PartialEq)]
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
/// use oer_portable_memory_hand_over::AffineSpscQueue;
/// use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{
///     Down, Ends, Place, Spares, Unit, Walk,
/// };
/// # struct Nowhere;
/// # impl Spares for Nowhere {
/// #     type Buffer = u32;
/// #     fn put(&self, _: u32) {}
/// #     fn pick(&self) -> Option<u32> { None }
/// # }
/// # struct Empty;
/// # impl Walk for Empty {
/// #     type Buffer = u32;
/// #     type Blocked = ();
/// #     type Single<'u> = Never;
/// #     type Chain<'u> = Never;
/// #     fn next_unit(&mut self) -> Option<Unit<Never, Never>> { None }
/// # }
/// # enum Never {}
/// # impl oer_soc_espressif_family_radio_ieee80211_receive_keeper::Single for Never {
/// #     type Buffer = u32; type Blocked = (); type Exchange = Never;
/// #     fn frame_len(&self) -> oer_soc_espressif_family_radio_ieee80211_receive_keeper::FrameBytes { match *self {} }
/// #     fn exchange(self) -> Result<Never, ((), Self)> { match self {} }
/// # }
/// # impl oer_soc_espressif_family_radio_ieee80211_receive_keeper::Exchange for Never {
/// #     type Buffer = u32;
/// #     fn rebind(self, _: u32) -> u32 { match self {} }
/// # }
/// # impl oer_soc_espressif_family_radio_ieee80211_receive_keeper::Chain for Never {
/// #     type Blocked = (); type Fit<const L: usize> = Never;
/// #     fn fit<const L: usize>(self) -> Result<Never, (oer_soc_espressif_family_radio_ieee80211_receive_keeper::FitRefused<()>, Self)> { match self {} }
/// #     fn discard(self) -> Result<(), ((), Self)> { match self {} }
/// # }
/// # impl<const L: usize> oer_soc_espressif_family_radio_ieee80211_receive_keeper::Fit<L> for Never {
/// #     fn join(self, _: &mut [u8; L]) -> oer_soc_espressif_family_radio_ieee80211_receive_keeper::UnitBytes { match self {} }
/// # }
/// let mut down = AffineSpscQueue::<Down<'_, u32, 1_500>, 4>::new();
/// let mut places = AffineSpscQueue::<Place<'_, 1_500>, 2>::new();
/// let mut ends = Ends::<'_, '_, Nowhere, 1_500, 1_600, 4, 2> {
///     down: down.split().0,
///     spares: &Nowhere,
///     places: places.split().1,
/// };
/// // A place of 1 500 bytes for units of 1 600: refused.
/// let _ = ends.serve(&mut Empty);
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
    /// Long places up.
    pub places: AffineSpscReceiver<'q, Place<'p, L>, PLACES>,
}

/// Why a service stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop<K> {
    /// The walk offered nothing more.
    Walked,
    /// The down queue was full; the next unit, if any, was not asked.
    DownFull,
    /// A single unit was left: no spare.
    NoSpare,
    /// A chain was left: no long place.
    NoPlace,
    /// A unit was left: the walk's reason.
    Blocked(K),
}

/// A service's report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Served<K> {
    /// Single units rebound and sent down.
    pub rebound: u32,
    /// Chains joined and sent down.
    pub joined: u32,
    /// Chains longer than a place, discarded.
    pub longer: u32,
    /// Why it stopped.
    pub stop: Stop<K>,
}

/// What became of one unit.
enum Entry<K> {
    Rebound,
    Joined,
    Longer,
    Stopped(Stop<K>),
}

impl<S: Spares, const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>
    Ends<'_, '_, S, L, LONGEST, DOWN, PLACES>
{
    /// One service of `walk`: its units, in its order, until one is left or
    /// the walk offers nothing more.
    pub fn serve<W: Walk<Buffer = S::Buffer>>(&mut self, walk: &mut W) -> Served<W::Blocked> {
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
    fn entry<W: Walk<Buffer = S::Buffer>>(&mut self, walk: &mut W) -> Entry<W::Blocked> {
        let Ok(permit) = self.down.try_reserve() else {
            return Entry::Stopped(Stop::DownFull);
        };
        let Some(unit) = walk.next_unit() else {
            return Entry::Stopped(Stop::Walked);
        };
        match unit {
            Unit::Single(single) => {
                let len = single.frame_len();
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
            Unit::Chain(chain) => match chain.fit::<L>() {
                Ok(fit) => {
                    let Ok(place) = self.places.try_receive() else {
                        return Entry::Stopped(Stop::NoPlace);
                    };
                    let len = fit.join(place);
                    permit.send(Down::Joined { place, len });
                    Entry::Joined
                }
                Err((FitRefused::Longer, chain)) => match chain.discard() {
                    Ok(()) => Entry::Longer,
                    Err((blocked, _left)) => Entry::Stopped(Stop::Blocked(blocked)),
                },
                Err((FitRefused::Blocked(blocked), _left)) => {
                    Entry::Stopped(Stop::Blocked(blocked))
                }
            },
        }
    }
}
