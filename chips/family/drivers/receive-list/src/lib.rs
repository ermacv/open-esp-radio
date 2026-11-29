//! The order of a receive list that ends at a zero link.
//!
//! The walker of such a list writes the descriptors it is given by their
//! links, in ring order, and stops at a link that is zero. This crate decides
//! everything about that order and nothing about what is done with a frame:
//! which units the walker completed since the last service, whether a unit is
//! one descriptor or a chain, when the unit at the walker's `LAST` may be
//! given, the tail that re-armed descriptors are linked behind, when the
//! doorbell is rung, and which lengths the walker must not write. It reads and
//! writes the hardware only through a [`Port`] of the chip HAL's atoms.
//!
//! The order's state between services is two positions ([`ReceiveList`]):
//! the oldest descriptor not consumed, and the tail. A service is a
//! [`Walk`]: it reads the walker's cursor once, offers the completed units in
//! order ([`Walk::next_unit`]), and ends by ringing the doorbell for what was
//! re-armed ([`Walk::end`]). A unit is consumed by an exchange for a spare, a
//! copy, or a join; a unit let go stays completed, and the walk offers nothing
//! after it.
//!
//! An exchange's limits are a value: the unit answers whether its buffer may
//! leave ([`SingleUnit::exchange`]), changing nothing, with the proof the
//! HAL's atom takes, or with the value that names what blocks it.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation
    )
)]

#[cfg(test)]
extern crate std;

mod index;

use core::marker::PhantomData;

use oer_portable_receive_keeper::{FitRefused, Unit};

pub use index::Index;

#[cfg(test)]
mod model;
#[cfg(test)]
mod tests;

/// What a descriptor's control word says, as the walker left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Word {
    /// Not completed: armed, or a chain's continuation (which reads as armed).
    Armed,
    /// Completed, with the walker's `LENGTH`.
    Done {
        /// The bytes the walker wrote in this descriptor's buffer.
        length: u16,
    },
}

/// Where the walker's `NEXT` points.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next<const N: usize> {
    /// `NEXT` zero: the walker stands at `LAST`, its one way on `LAST`'s link.
    Zero,
    /// A descriptor of the list.
    At(Index<N>),
    /// An address outside the list.
    Elsewhere,
}

/// The walker's cursor, read once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor<const N: usize> {
    /// The last descriptor it completed, `None` outside the list.
    pub last: Option<Index<N>>,
    /// Where it goes on.
    pub next: Next<N>,
}

/// A rung doorbell, after its named settle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rung {
    /// The walker took it.
    Accepted,
    /// Still pending past the settle.
    Pending,
}

/// A cursor as the port reads it, before it is placed in a list of `N`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Raw {
    /// `LAST`'s position, if it is a descriptor of the list.
    pub last: Option<usize>,
    /// `NEXT`: zero, a descriptor's position, or an address outside.
    pub next: RawNext,
}

/// [`Raw`]'s `NEXT`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawNext {
    /// Zero.
    Zero,
    /// A descriptor's position.
    At(usize),
    /// Another address.
    Elsewhere,
}

/// Why a unit's buffer may not leave for a spare, or the unit not be re-armed
/// in place: the limits of `HW_RX_REBIND_BEFORE_LAST_20261118` and
/// `HW_RX_REBIND_AT_LAST_20261118`, as this service's cursor shows them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RebindBlocked {
    /// The unit is the descriptor `NEXT` names.
    AtNext,
    /// The unit is at `LAST` with `NEXT` zero: no armed descriptor is ahead of
    /// the walker, and `LAST`'s link is its one way on.
    NothingArmedAhead,
}

/// Why a chain does not fit a place; the unit is given back unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyRefused {
    /// The place is shorter than the unit's bytes.
    Short {
        /// The unit's bytes.
        needed: usize,
    },
    /// The unit may not be re-armed in place now.
    Blocked(RebindBlocked),
}

/// What the walker did that it must not; the walk offers nothing after it.
/// The order's caller raises the one indication and keeps the observed word
/// in the diagnostic record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Anomaly<C> {
    /// A completed descriptor's `LENGTH` the walker must not write: a single
    /// unit's outside the floor and the buffer, a chain's last one zero or
    /// past the buffer. Its control word.
    Length {
        /// The control word as the walker left it.
        word: C,
    },
    /// The doorbell still pending past its settle: what was re-armed is
    /// linked, and the walker did not take it.
    DoorbellPending,
}

/// A completed unit's place in the list, made only by the order from a
/// cursor read of the service it belongs to: its descriptors lie from
/// [`Self::first`] to [`Self::last`], at or before that service's `LAST`, and
/// none of them is re-armed before the order consumes the unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Completed<const N: usize> {
    first: Index<N>,
    last: Index<N>,
    count: usize,
}

impl<const N: usize> Completed<N> {
    /// Its first descriptor.
    #[must_use]
    pub const fn first(&self) -> Index<N> {
        self.first
    }

    /// Its last descriptor.
    #[must_use]
    pub const fn last(&self) -> Index<N> {
        self.last
    }

    /// Its descriptors' count.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }
}

/// A single unit inside the limits of a rebind, made only by
/// [`SingleUnit::exchange`]: the HAL's rebind atom takes it by value, so a
/// rebind outside the limits is not a call that can be written, and one proof
/// serves one rebind of one moment of one service.
#[derive(Debug, Eq, PartialEq)]
pub struct Exchangeable<const N: usize, F> {
    unit: Completed<N>,
    frame: F,
}

impl<const N: usize, F: Copy> Exchangeable<N, F> {
    /// The unit's place.
    #[must_use]
    pub const fn unit(&self) -> Completed<N> {
        self.unit
    }

    /// The unit's frame, as the port made it from the walker's `LENGTH`.
    #[must_use]
    pub const fn frame(&self) -> F {
        self.frame
    }
}

/// The one completed unit that spans the whole list, made only by the order
/// from one cursor read of a service: `NEXT` zero, `LAST` the tail, and the
/// unit from `start` ending at `LAST` with as many descriptors as the list.
/// Nothing can be linked behind the tail and the walker stores nothing more,
/// so the HAL's republication atom takes it by value: the list published
/// anew in place (`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`,
/// `HW_RX_REPUBLISHED_RESTARTS_20261129`).
#[derive(Debug, Eq, PartialEq)]
pub struct WholeList<const N: usize> {
    unit: Completed<N>,
}

impl<const N: usize> WholeList<N> {
    /// The unit.
    #[must_use]
    pub const fn unit(&self) -> &Completed<N> {
        &self.unit
    }
}

/// How far a chain reaches.
#[derive(Debug, Eq, PartialEq)]
enum Reach<const N: usize> {
    /// Part of the list: consumed by its re-arm behind the tail.
    Part,
    /// The whole list: consumed by the list's republication.
    WholeList(WholeList<N>),
}

/// A completed unit inside the limits of a re-arm in place, made only by the
/// order after its join or discard: the HAL's re-arm atom takes it by
/// value, once.
#[derive(Debug, Eq, PartialEq)]
pub struct Rearmable<const N: usize> {
    unit: Completed<N>,
}

impl<const N: usize> Rearmable<N> {
    /// The unit's place.
    #[must_use]
    pub const fn unit(&self) -> Completed<N> {
        self.unit
    }
}

/// The chip HAL's atoms of a receive list of `N` descriptors.
///
/// Every atom does what it says and answers at once, but the doorbell's two,
/// which wait their named settle. An atom given its proof cannot refuse.
pub trait Port<const N: usize> {
    /// A buffer's handle.
    type Buffer;
    /// A descriptor's control word, for the diagnostic record.
    type Control: Copy;
    /// A single unit's frame: its bytes above the floor, checked.
    type Single: Copy;
    /// A chain's last buffer's bytes, checked.
    type Last: Copy;

    /// The walker's cursor.
    fn cursor(&mut self) -> Raw;
    /// The descriptor's control word, as completed or not.
    fn word(&self, at: Index<N>) -> Word;
    /// The descriptor's control word, raw.
    fn control(&self, at: Index<N>) -> Self::Control;
    /// A single unit's frame from its `LENGTH`, or `None` when the walker
    /// must not write that length.
    fn single(&self, length: u16) -> Option<Self::Single>;
    /// A single unit's frame's bytes.
    fn single_len(&self, frame: Self::Single) -> usize;
    /// A chain's last buffer's bytes from its `LENGTH`, or `None` when the
    /// walker must not write that length.
    fn chain_last(&self, length: u16) -> Option<Self::Last>;
    /// A chain's frame's bytes: its `count` descriptors, `last` its last's.
    fn chain_len(&self, count: usize, last: Self::Last) -> usize;
    /// The unit's buffer out, `spare` armed in its descriptor with a zero
    /// link: the unit's buffer, CPU-held, its span the frame.
    fn rebind(&mut self, unit: Exchangeable<N, Self::Single>, spare: Self::Buffer) -> Self::Buffer;
    /// A chain's frame copied into `into`, in order: the count copied.
    fn copy_chain(&self, unit: &Completed<N>, last: Self::Last, into: &mut [u8]) -> usize;
    /// The unit's descriptors re-armed with their own buffers; its last link
    /// zero, the links between them the walker's own path.
    fn rearm(&mut self, unit: Rearmable<N>);
    /// The tail's link set to `first`.
    fn link(&mut self, tail: Index<N>, first: Index<N>);
    /// The doorbell rung and waited for within its settle.
    fn ring(&mut self) -> Rung;
    /// The doorbell rung, and waited for within its settle until it is taken
    /// and the walker's `NEXT` left zero.
    fn ring_until_left(&mut self) -> LeftRaw;
    /// The list published anew in place: every descriptor re-armed with its
    /// own buffer and linked as a cold publication links them, the walker's
    /// start written to the head, the doorbell rung within its settle. No
    /// buffer leaves the list.
    fn republish(&mut self, list: WholeList<N>) -> Rung;
}

/// [`Port::ring_until_left`]'s answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeftRaw {
    /// Taken, and `NEXT` left zero: the cursor read then.
    Moved(Raw),
    /// Taken, and `NEXT` stayed zero.
    Stayed,
    /// Still pending past the settle.
    Pending,
}

impl<const N: usize> Cursor<N> {
    /// The raw cursor placed in a list of `N`.
    #[must_use]
    pub fn placed(raw: Raw) -> Self {
        Self {
            last: raw.last.and_then(Index::checked),
            next: match raw.next {
                RawNext::Zero => Next::Zero,
                RawNext::At(at) => Index::checked(at).map_or(Next::Elsewhere, Next::At),
                RawNext::Elsewhere => Next::Elsewhere,
            },
        }
    }

    /// What blocks a rebind or a re-arm in place at `at`, if anything.
    fn blocks(&self, at: Index<N>) -> Option<RebindBlocked> {
        match (self.next, self.last) {
            (Next::At(next), _) if next == at => Some(RebindBlocked::AtNext),
            (Next::Zero, Some(last)) if last == at => Some(RebindBlocked::NothingArmedAhead),
            _ => None,
        }
    }
}

/// The geometry of a list's buffers.
pub trait Geometry {
    /// The bytes a descriptor's buffer holds above its floor.
    const BYTES_ABOVE_FLOOR: usize;
}

/// The cold publication's list for a geometry and the longest unit, made at
/// monomorphization.
struct Publication<G, const N: usize, const LONGEST: usize>(PhantomData<G>);

impl<G: Geometry, const N: usize, const LONGEST: usize> Publication<G, N, LONGEST> {
    const LIST: ReceiveList<N> = {
        let (Some(start), Some(tail)) = (Index::checked(0), Index::checked(N.wrapping_sub(1)))
        else {
            panic!("a receive list has two descriptors at least")
        };
        if N < 2 {
            panic!("a receive list has two descriptors at least")
        }
        match N.wrapping_sub(1).checked_mul(G::BYTES_ABOVE_FLOOR) {
            Some(holds) if holds >= LONGEST => {}
            _ => panic!("the ring holds the longest unit in its descriptors but the tail"),
        }
        ReceiveList {
            start,
            tail,
            last_ring: Rung::Accepted,
        }
    };
}

/// The order's state between services: the oldest descriptor not consumed,
/// the tail (the descriptor whose link is zero), and how the walker answered
/// the last doorbell.
///
/// A doorbell the walker did not take is the list's anomaly until the list is
/// published anew: every walk after it offers nothing, and its end answers
/// [`Anomaly::DoorbellPending`]. So a walk let go without its end, whose
/// destructor rang and was not answered, leaves what it saw to the next
/// walk's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveList<const N: usize> {
    start: Index<N>,
    tail: Index<N>,
    last_ring: Rung,
}

impl<const N: usize> ReceiveList<N> {
    /// The order of a list as its cold publication leaves it: every
    /// descriptor armed in ring order, the first one the walker's start
    /// (`HW_RX_BASE_HEAD_20261122`), the last one's link zero.
    ///
    /// The list is sized for the longest unit the image admits, `LONGEST`
    /// bytes: one chain over every descriptor but the tail holds it,
    /// `(N − 1) × G::BYTES_ABOVE_FLOOR ≥ LONGEST`, checked at
    /// monomorphization. It sizes the ring for what the image admits and
    /// proves nothing about the air: a peer may send a longer frame. One
    /// longer than what is armed ahead of it is not stored
    /// (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`); one that spans the whole
    /// list is offered and its consumption publishes the list anew
    /// ([`WholeList`]).
    ///
    /// ```
    /// # use oer_chips_family_drivers_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BYTES_ABOVE_FLOOR: usize = 192;
    /// }
    /// // 15 × 192 = 2 880 bytes for a unit of 1 600.
    /// let _list = ReceiveList::<16>::published::<Ring, 1_600>();
    /// ```
    ///
    /// A unit longer than the ring holds is refused:
    ///
    /// ```compile_fail,E0080
    /// # use oer_chips_family_drivers_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BYTES_ABOVE_FLOOR: usize = 192;
    /// }
    /// let _list = ReceiveList::<16>::published::<Ring, 2_881>();
    /// ```
    ///
    /// A list has two descriptors at least:
    ///
    /// ```compile_fail,E0080
    /// # use oer_chips_family_drivers_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BYTES_ABOVE_FLOOR: usize = 192;
    /// }
    /// let _one = ReceiveList::<1>::published::<Ring, 0>();
    /// ```
    #[must_use]
    pub const fn published<G: Geometry, const LONGEST: usize>() -> Self {
        Publication::<G, N, LONGEST>::LIST
    }

    /// The oldest descriptor not consumed.
    #[must_use]
    pub const fn start(&self) -> Index<N> {
        self.start
    }

    /// The tail.
    #[must_use]
    pub const fn tail(&self) -> Index<N> {
        self.tail
    }

    /// A service over `port`: the cursor read once.
    pub fn walk<'w, P: Port<N>>(&'w mut self, port: &'w mut P) -> Walk<'w, N, P> {
        let cursor = Cursor::placed(port.cursor());
        let at_last = if cursor.next == Next::Zero {
            AtLast::Withheld
        } else {
            AtLast::Given
        };
        let (remaining, anomaly) = match self.last_ring {
            Rung::Accepted => (self.completed(cursor.last, at_last), None),
            Rung::Pending => (0, Some(Anomaly::DoorbellPending)),
        };
        Walk {
            list: self,
            port,
            cursor,
            remaining,
            yielded: 0,
            rearmed: 0,
            rung: 0,
            at_last,
            anomaly,
        }
    }

    /// Descriptors completed from `start` to `LAST` inclusive. `LAST` one
    /// before `start` is none completed, or the whole list when the walker
    /// is exhausted (`NEXT` zero): with the tail written no armed descriptor
    /// is left.
    fn completed(&self, last: Option<Index<N>>, at_last: AtLast) -> usize {
        let Some(last) = last else {
            return 0;
        };
        let distance = self.start.distance_to(last).saturating_add(1);
        match (distance == N, at_last) {
            (true, AtLast::Given) => 0,
            _ => distance,
        }
    }
}

/// The unit at the `LAST` read at a service's start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AtLast {
    /// Given as any other: this service read `NEXT` off zero.
    Given,
    /// This service read `NEXT` zero: given only after a cursor read of this
    /// service showed `NEXT` off zero (`HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).
    Withheld,
}

/// One service of the list: the units the walker completed, in order, up to
/// the `LAST` read at its start.
///
/// A walk is a guard: let go without [`Walk::end`], its destructor rings the
/// doorbell for what it re-armed and did not ring, within the doorbell's
/// settles, so what was linked is never left unrung. `end` is the call that
/// answers.
#[must_use = "a walk ends with the doorbell for what it re-armed"]
pub struct Walk<'w, const N: usize, P: Port<N>> {
    list: &'w mut ReceiveList<N>,
    port: &'w mut P,
    cursor: Cursor<N>,
    /// Completed descriptors from `start` not yet offered.
    remaining: usize,
    /// Descriptors offered since the service began.
    yielded: usize,
    /// Descriptors re-armed since the service began.
    rearmed: usize,
    /// Descriptors re-armed when the walk last rang the doorbell itself.
    rung: usize,
    at_last: AtLast,
    /// What the walker did that it must not; the walk offers nothing after.
    anomaly: Option<Anomaly<P::Control>>,
}

/// A completed unit offered by a walk.
pub enum Offered<'v, 'w, const N: usize, P: Port<N>> {
    /// One descriptor.
    Single(SingleUnit<'v, 'w, N, P>),
    /// Several, which are joined by a copy.
    Chain(ChainUnit<'v, 'w, N, P>),
}

/// A completed unit of one descriptor. Let go, it stays completed in the list
/// and the walk offers nothing after it.
pub struct SingleUnit<'v, 'w, const N: usize, P: Port<N>> {
    walk: &'v mut Walk<'w, N, P>,
    unit: Completed<N>,
    frame: P::Single,
}

/// A single unit that may leave for a spare ([`SingleUnit::exchange`]).
pub struct Exchange<'v, 'w, const N: usize, P: Port<N>> {
    walk: &'v mut Walk<'w, N, P>,
    exchangeable: Exchangeable<N, P::Single>,
}

/// A completed unit of several descriptors. Let go, it stays completed in the
/// list and the walk offers nothing after it.
pub struct ChainUnit<'v, 'w, const N: usize, P: Port<N>> {
    walk: &'v mut Walk<'w, N, P>,
    unit: Completed<N>,
    last: P::Last,
    reach: Reach<N>,
}

/// A chain inside the limits of a join into a place of `L` bytes
/// ([`ChainUnit::fit`]).
pub struct ChainFit<'v, 'w, const N: usize, P: Port<N>, const L: usize> {
    walk: &'v mut Walk<'w, N, P>,
    unit: Completed<N>,
    last: P::Last,
    reach: Reach<N>,
}

impl<const N: usize, P: Port<N>, const L: usize> ChainFit<'_, '_, N, P, L> {
    /// Its frame joined into `place` by one copy, then its buffers re-armed
    /// in place and linked behind the tail, or, for the unit that spans the
    /// whole list, the list published anew: the frame's bytes.
    pub fn join(self, place: &mut [u8; L]) -> usize {
        let copied = self.walk.port.copy_chain(&self.unit, self.last, place);
        self.walk.consumed(self.unit, self.reach);
        copied
    }
}

impl<'w, const N: usize, P: Port<N>> Walk<'w, N, P> {
    /// The next completed unit, or `None`: none is left up to `LAST`, the
    /// unit at `LAST` waits for the walker to leave it, a unit before was let
    /// go and stays, or the walk stopped at an [`Anomaly`].
    pub fn next_unit(&mut self) -> Option<Offered<'_, 'w, N, P>> {
        if self.anomaly.is_some() || self.yielded != self.rearmed {
            return None;
        }
        let head = self.list.start;
        let offset = (0..self.remaining)
            .find(|offset| matches!(self.port.word(head.advance(*offset)), Word::Done { .. }))?;
        let count = offset.saturating_add(1);
        let last = head.advance(offset);
        if self.at_last == AtLast::Withheld && count == self.remaining {
            // The unit at LAST, NEXT read zero: LAST's link is the walker's
            // one way on, and re-arming LAST as the tail would erase it. With
            // LAST still the tail nothing is linked behind it, and the unit
            // waits; otherwise the doorbell sends the walker on at LAST's
            // link (`HW_RX_REBIND_AT_LAST_20261118`: an armed descriptor
            // ahead of the walker).
            if self.list.tail == last && count != N {
                return None;
            }
            if count == N && self.list.tail == last {
                // The one unit spans the whole list, its last descriptor the
                // tail: nothing can be linked behind it, and the walker stores
                // nothing more (`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`). It
                // is offered as it is; its consumption republishes the list.
                return self.offer(
                    head,
                    last,
                    count,
                    Reach::WholeList(WholeList {
                        unit: Completed {
                            first: head,
                            last,
                            count,
                        },
                    }),
                );
            }
            self.rung = self.rearmed;
            match self.port.ring_until_left() {
                LeftRaw::Moved(raw) => {
                    self.cursor = Cursor::placed(raw);
                    self.at_last = AtLast::Given;
                }
                LeftRaw::Stayed => return None,
                LeftRaw::Pending => {
                    self.list.last_ring = Rung::Pending;
                    self.anomaly = Some(Anomaly::DoorbellPending);
                    return None;
                }
            }
        }
        self.offer(head, last, count, Reach::Part)
    }

    /// The unit from `head` to `last`, of `count` descriptors, offered by its
    /// last word's length.
    fn offer(
        &mut self,
        head: Index<N>,
        last: Index<N>,
        count: usize,
        reach: Reach<N>,
    ) -> Option<Offered<'_, 'w, N, P>> {
        let Word::Done { length } = self.port.word(last) else {
            return None;
        };
        let unit = Completed {
            first: head,
            last,
            count,
        };
        let offered = if count == 1 {
            match self.port.single(length) {
                Some(frame) => Offer::Single(frame),
                None => Offer::Wrong,
            }
        } else {
            match self.port.chain_last(length) {
                Some(bytes) => Offer::Chain(bytes),
                None => Offer::Wrong,
            }
        };
        self.yielded = self.yielded.saturating_add(count);
        self.remaining = self.remaining.saturating_sub(count);
        match offered {
            Offer::Single(frame) => Some(Offered::Single(SingleUnit {
                walk: self,
                unit,
                frame,
            })),
            Offer::Chain(last) => Some(Offered::Chain(ChainUnit {
                walk: self,
                unit,
                last,
                reach,
            })),
            Offer::Wrong => {
                self.anomaly = Some(Anomaly::Length {
                    word: self.port.control(last),
                });
                None
            }
        }
    }

    /// The service's end: the doorbell rung if anything was re-armed since
    /// the walk last rang it, and once more when the walker settled with
    /// `NEXT` zero and `LAST` short of the tail
    /// (`HW_RX_EXHAUSTED_TAIL_APPEND_EXIT_20261119`,
    /// `HW_RX_STALL_UNDER_LOAD_EXIT_20261119`).
    ///
    /// # Errors
    ///
    /// The walker's [`Anomaly`]: the doorbell not taken, or the length at
    /// which the walk stopped. What was re-armed is linked and, but for the
    /// first anomaly, rung.
    pub fn end(mut self) -> Result<(), Anomaly<P::Control>> {
        self.close();
        match (self.list.last_ring, self.anomaly) {
            (Rung::Pending, _) => Err(Anomaly::DoorbellPending),
            (Rung::Accepted, Some(anomaly)) => Err(anomaly),
            (Rung::Accepted, None) => Ok(()),
        }
    }

    /// The port, for the tests to change its behaviour mid-walk.
    #[cfg(test)]
    pub(crate) fn port_for_tests(&mut self) -> &mut P {
        self.port
    }

    /// The doorbell for what was re-armed since the walk last rang it, and
    /// once more when the walker settled with `NEXT` zero and `LAST` short of
    /// the tail; after it nothing is left to ring. A doorbell not taken is
    /// kept by the list, for this walk's end or, when the walk is let go, the
    /// next one's.
    fn close(&mut self) {
        if self.ring_for_rearmed() == Rung::Pending {
            self.list.last_ring = Rung::Pending;
        }
    }

    /// The doorbells of [`Walk::close`], before the list keeps their answer.
    fn ring_for_rearmed(&mut self) -> Rung {
        if self.rearmed == self.rung {
            return Rung::Accepted;
        }
        self.rung = self.rearmed;
        match self.port.ring() {
            Rung::Pending => Rung::Pending,
            Rung::Accepted => {
                let cursor = Cursor::<N>::placed(self.port.cursor());
                if cursor.next == Next::Zero && cursor.last != Some(self.list.tail) {
                    self.port.ring()
                } else {
                    Rung::Accepted
                }
            }
        }
    }

    /// A chain consumed: re-armed in place and linked behind the tail, or, for
    /// the unit that spans the whole list, the list published anew. After the
    /// republication the list is as its cold publication leaves it, the
    /// doorbell's answer is kept as every other is, and the walk offers
    /// nothing more: the cursor it read is the old list's.
    fn consumed(&mut self, unit: Completed<N>, reach: Reach<N>) {
        match reach {
            Reach::Part => {
                self.port.rearm(Rearmable { unit });
                self.linked(unit);
            }
            Reach::WholeList(list) => {
                let rung = self.port.republish(list);
                if let (Some(start), Some(tail)) =
                    (Index::checked(0), Index::checked(N.wrapping_sub(1)))
                {
                    self.list.start = start;
                    self.list.tail = tail;
                }
                self.rearmed = self.rearmed.saturating_add(unit.count);
                self.rung = self.rearmed;
                self.remaining = 0;
                if rung == Rung::Pending {
                    self.list.last_ring = Rung::Pending;
                    self.anomaly = Some(Anomaly::DoorbellPending);
                }
            }
        }
    }

    /// Link the re-armed `unit` behind the tail: the old tail's link names
    /// its first descriptor, and its last is the tail.
    fn linked(&mut self, unit: Completed<N>) {
        self.port.link(self.list.tail, unit.first);
        self.list.tail = unit.last;
        self.list.start = unit.last.advance(1);
        self.rearmed = self.rearmed.saturating_add(unit.count);
    }
}

impl<const N: usize, P: Port<N>> Drop for Walk<'_, N, P> {
    /// The last resort of a walk let go without its end: the doorbell for
    /// what it re-armed and did not ring. A doorbell not taken is kept by the
    /// list, and the next walk's end answers it.
    fn drop(&mut self) {
        self.close();
    }
}

/// What a walk found at a completed descriptor.
enum Offer<S, L> {
    Single(S),
    Chain(L),
    Wrong,
}

impl<'v, 'w, const N: usize, P: Port<N>> SingleUnit<'v, 'w, N, P> {
    /// The frame's bytes above the floor.
    #[must_use]
    pub fn len(&self) -> usize {
        self.walk.port.single_len(self.frame)
    }

    /// Whether the frame has no byte above the floor.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether its buffer may leave for a spare: the proof of the rebind, or
    /// what blocks it with the unit back. Nothing changes while it answers.
    ///
    /// # Errors
    ///
    /// [`RebindBlocked`] with the unit, unchanged.
    pub fn exchange(self) -> Result<Exchange<'v, 'w, N, P>, (RebindBlocked, Self)> {
        match self.walk.cursor.blocks(self.unit.first) {
            Some(blocked) => Err((blocked, self)),
            None => Ok(Exchange {
                walk: self.walk,
                exchangeable: Exchangeable {
                    unit: self.unit,
                    frame: self.frame,
                },
            }),
        }
    }
}

impl<'v, 'w, const N: usize, P: Port<N>> Exchange<'v, 'w, N, P> {
    /// The unit's buffer out for `spare`, linked behind the tail: the unit's
    /// buffer, CPU-held.
    pub fn rebind(self, spare: P::Buffer) -> P::Buffer {
        let unit = self.exchangeable.unit;
        let buffer = self.walk.port.rebind(self.exchangeable, spare);
        self.walk.linked(unit);
        buffer
    }
}

impl<'v, 'w, const N: usize, P: Port<N>> ChainUnit<'v, 'w, N, P> {
    /// Its descriptors' count, its last one's included.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.unit.count
    }

    /// The frame's bytes: what the walker wrote, less the first buffer's
    /// header.
    #[must_use]
    pub fn len(&self) -> usize {
        self.walk.port.chain_len(self.unit.count, self.last)
    }

    /// Whether the frame has no byte.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The control word of each of its descriptors but the last, in order,
    /// as the walker left it: an observation for the diagnostic record; the
    /// order decides nothing by it.
    pub fn continuations(&self) -> impl Iterator<Item = P::Control> + '_ {
        (0..self.unit.count.saturating_sub(1))
            .map(|offset| self.walk.port.control(self.unit.first.advance(offset)))
    }

    /// Whether it may be joined into a place of `L` bytes: the proof, whose
    /// join cannot refuse, or what refuses with the unit back. Nothing changes
    /// while it answers.
    ///
    /// # Errors
    ///
    /// [`CopyRefused`] with the unit, unchanged: a place of `L` bytes is
    /// shorter than the frame, or the unit may not be re-armed in place now.
    pub fn fit<const L: usize>(self) -> Result<ChainFit<'v, 'w, N, P, L>, (CopyRefused, Self)> {
        let needed = self.len();
        if L < needed {
            return Err((CopyRefused::Short { needed }, self));
        }
        if let (Reach::Part, Some(blocked)) = (&self.reach, self.walk.cursor.blocks(self.unit.last))
        {
            return Err((CopyRefused::Blocked(blocked), self));
        }
        Ok(ChainFit {
            walk: self.walk,
            unit: self.unit,
            last: self.last,
            reach: self.reach,
        })
    }

    /// Its buffers re-armed in place and linked behind the tail, its bytes not
    /// read: for a caller with no place for it.
    ///
    /// # Errors
    ///
    /// [`RebindBlocked`] with the unit, unchanged.
    pub fn discard(self) -> Result<(), (RebindBlocked, Self)> {
        if let (Reach::Part, Some(blocked)) = (&self.reach, self.walk.cursor.blocks(self.unit.last))
        {
            return Err((blocked, self));
        }
        self.walk.consumed(self.unit, self.reach);
        Ok(())
    }
}

impl<'w, const N: usize, P: Port<N>> oer_portable_receive_keeper::Walk for Walk<'w, N, P> {
    type Buffer = P::Buffer;
    type Blocked = RebindBlocked;
    type Single<'u>
        = SingleUnit<'u, 'w, N, P>
    where
        Self: 'u;
    type Chain<'u>
        = ChainUnit<'u, 'w, N, P>
    where
        Self: 'u;

    fn next_unit(&mut self) -> Option<Unit<SingleUnit<'_, 'w, N, P>, ChainUnit<'_, 'w, N, P>>> {
        Walk::next_unit(self).map(|offered| match offered {
            Offered::Single(single) => Unit::Single(single),
            Offered::Chain(chain) => Unit::Chain(chain),
        })
    }
}

impl<'v, 'w, const N: usize, P: Port<N>> oer_portable_receive_keeper::Single
    for SingleUnit<'v, 'w, N, P>
{
    type Buffer = P::Buffer;
    type Blocked = RebindBlocked;
    type Exchange = Exchange<'v, 'w, N, P>;

    fn frame_len(&self) -> usize {
        self.len()
    }

    fn exchange(self) -> Result<Exchange<'v, 'w, N, P>, (RebindBlocked, Self)> {
        SingleUnit::exchange(self)
    }
}

impl<const N: usize, P: Port<N>> oer_portable_receive_keeper::Exchange for Exchange<'_, '_, N, P> {
    type Buffer = P::Buffer;

    fn rebind(self, spare: P::Buffer) -> P::Buffer {
        Exchange::rebind(self, spare)
    }
}

impl<'v, 'w, const N: usize, P: Port<N>> oer_portable_receive_keeper::Chain
    for ChainUnit<'v, 'w, N, P>
{
    type Blocked = RebindBlocked;
    type Fit<const L: usize> = ChainFit<'v, 'w, N, P, L>;

    fn fit<const L: usize>(
        self,
    ) -> Result<ChainFit<'v, 'w, N, P, L>, (FitRefused<RebindBlocked>, Self)> {
        ChainUnit::fit::<L>(self).map_err(|(refused, chain)| {
            let refused = match refused {
                CopyRefused::Short { .. } => FitRefused::Longer,
                CopyRefused::Blocked(blocked) => FitRefused::Blocked(blocked),
            };
            (refused, chain)
        })
    }

    fn discard(self) -> Result<(), (RebindBlocked, Self)> {
        ChainUnit::discard(self)
    }
}

impl<const N: usize, P: Port<N>, const L: usize> oer_portable_receive_keeper::Fit<L>
    for ChainFit<'_, '_, N, P, L>
{
    fn join(self, place: &mut [u8; L]) -> usize {
        ChainFit::join(self, place)
    }
}
