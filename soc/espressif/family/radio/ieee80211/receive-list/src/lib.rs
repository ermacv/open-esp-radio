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

#[cfg(test)]
extern crate std;

use core::marker::PhantomData;

use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{
    FitRefused, FrameBytes, Unit, UnitBytes,
};

use oer_portable_values_bounded::Index;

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

/// Where one of the walker's two cursor words, `LAST` and `NEXT`, points in a
/// list of `N`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pointer<const N: usize> {
    /// Zero, which is no descriptor's. `NEXT`: the walker stands at `LAST`, its
    /// one way on `LAST`'s link. `LAST`: none since the MAC's reset
    /// (`HW_RST_WIFIMAC_AFTER_STOP_20261119`).
    Zero,
    /// A descriptor of the list.
    At(Index<N>),
    /// An address outside the list.
    Elsewhere(Stray),
}

/// A cursor word that names no descriptor of the list, as the register held
/// it: the low bits of an address, for the diagnostic record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stray(u32);

impl Stray {
    /// The word as the port read it.
    #[must_use]
    pub const fn new(low: u32) -> Self {
        Self(low)
    }

    /// The address's low bits.
    #[must_use]
    pub const fn low(self) -> u32 {
        self.0
    }
}

/// The walker's cursor, read once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor<const N: usize> {
    /// The last descriptor it completed.
    pub last: Pointer<N>,
    /// Where it goes on.
    pub next: Pointer<N>,
}

/// A rung doorbell, after its named settle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rung {
    /// The walker took it.
    Accepted,
    /// Still pending past the settle.
    Pending,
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
    /// past the buffer; or a unit longer than the walker's list, which ends
    /// at the tail with nothing held: the walker wrote a descriptor no link
    /// gave it. Its control word (at `LAST` for the second).
    Length {
        /// The control word as the walker left it.
        word: C,
    },
    /// The doorbell still pending past its settle: what was re-armed is
    /// linked, and the walker did not take it.
    DoorbellPending,
    /// `LAST` names no descriptor of the list where it must: what the walker
    /// completed cannot be told, and the receiver would be deaf without a word.
    Last(LastLost),
    /// `NEXT` names an address outside the list: the walker's next write goes
    /// where it points, to memory the list does not own.
    Next(Stray),
}

/// What a `LAST` that must name a descriptor of the list held. The register
/// holds the last descriptor the walker accepted
/// (`WIFI_MAC.RX_LAST_DESCRIPTOR`), and it keeps naming one across a stop and a
/// go of the MAC and across an exhausted ring
/// (`HW_RX_LAST_KEEPS_NAMING_20261224`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LastLost {
    /// Zero, after a service had read `LAST` at a descriptor of this
    /// publication. Until then a zero `LAST` is the walker's own
    /// (`HW_RST_WIFIMAC_AFTER_STOP_20261119`).
    Zero,
    /// An address outside the list.
    Elsewhere(Stray),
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

    /// The walker's cursor: `LAST`, then `NEXT`, two reads.
    fn cursor(&mut self) -> Cursor<N>;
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
    /// A chain's unit's bytes from its first octet, its header's included: its
    /// `count` descriptors, `last` its last's.
    fn chain_len(&self, count: usize, last: Self::Last) -> usize;
    /// The unit's buffer out, `spare` armed in its descriptor with a zero
    /// link: the unit's buffer, CPU-held, its span the frame.
    fn rebind(&mut self, unit: Exchangeable<N, Self::Single>, spare: Self::Buffer) -> Self::Buffer;
    /// A chain's unit copied into `into` from its first octet, its header's
    /// included, in order: the count copied.
    fn copy_chain(&self, unit: &Completed<N>, last: Self::Last, into: &mut [u8]) -> usize;
    /// The unit's descriptors re-armed with their own buffers; its last
    /// descriptor's link zero and, for a chain, the one before it zero too
    /// (it becomes the tail); the links between the others the walker's own
    /// path.
    fn rearm(&mut self, unit: Rearmable<N>);
    /// Descriptor `at`'s link set to `to`.
    fn link(&mut self, at: Index<N>, to: Index<N>);
    /// The doorbell rung and waited for within its settle.
    fn ring(&mut self) -> Rung;
    /// The doorbell rung, and waited for within its settle until it is taken
    /// and the walker's `NEXT` left zero.
    fn ring_until_left(&mut self) -> Left<N>;
}

/// [`Port::ring_until_left`]'s answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Left<const N: usize> {
    /// Taken, and `NEXT` left zero: the cursor read then.
    Moved(Cursor<N>),
    /// Taken, and `NEXT` stayed zero.
    Stayed,
    /// Still pending past the settle.
    Pending,
}

impl<const N: usize> Cursor<N> {
    /// What blocks a rebind or a re-arm in place at `at`, if anything.
    fn blocks(&self, at: Index<N>) -> Option<RebindBlocked> {
        match (self.next, self.last) {
            (Pointer::At(next), _) if next == at => Some(RebindBlocked::AtNext),
            (Pointer::Zero, Pointer::At(last)) if last == at => {
                Some(RebindBlocked::NothingArmedAhead)
            }
            _ => None,
        }
    }
}

/// The geometry of a list's buffers.
pub trait Geometry {
    /// The bytes a descriptor's buffer holds, its floor included.
    const BUFFER_BYTES: usize;
}

/// The cold publication's list for a geometry and the longest unit, made at
/// monomorphization.
struct Publication<G, const N: usize, const LONGEST: usize>(PhantomData<G>);

impl<G: Geometry, const N: usize, const LONGEST: usize> Publication<G, N, LONGEST> {
    const LIST: ReceiveList<N> = {
        let (Ok(start), Ok(tail)) = (Index::new(0), Index::new(N.wrapping_sub(2))) else {
            panic!("a receive list has three descriptors at least")
        };
        if N < 3 {
            panic!("a receive list has three descriptors at least")
        }
        match N.wrapping_sub(2).checked_mul(G::BUFFER_BYTES) {
            Some(holds) if holds >= LONGEST => {}
            _ => panic!("the list holds the longest unit in its descriptors but the tail"),
        }
        ReceiveList {
            start,
            tail,
            walker: Walker::Fresh,
        }
    };
}

/// The order's state between services: the oldest descriptor not consumed,
/// the tail (the descriptor whose link is zero), and what the walker has shown
/// since the publication.
///
/// A doorbell the walker did not take and a cursor outside the list are the
/// list's anomaly until the list is published anew: every walk after it offers
/// nothing, and its end answers the anomaly. So a walk let go without its end, whose
/// destructor rang and was not answered, leaves what it saw to the next walk's
/// end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveList<const N: usize> {
    start: Index<N>,
    tail: Index<N>,
    walker: Walker,
}

/// What the walker has shown since the list's publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Walker {
    /// No service has read `LAST` at a descriptor: zero there is its own.
    Fresh,
    /// `LAST` has named a descriptor of the list.
    Walks,
    /// It did what it must not, the first thing seen.
    Failed(Failed),
}

/// What the list keeps of a walker that did what it must not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failed {
    /// It did not take a doorbell.
    Doorbell,
    /// It lost `LAST`.
    Last(LastLost),
    /// Its `NEXT` left the list.
    Next(Stray),
}

impl Walker {
    /// The anomaly the walker stands in, if any.
    const fn anomaly<C>(self) -> Option<Anomaly<C>> {
        match self {
            Self::Fresh | Self::Walks => None,
            Self::Failed(Failed::Doorbell) => Some(Anomaly::DoorbellPending),
            Self::Failed(Failed::Last(lost)) => Some(Anomaly::Last(lost)),
            Self::Failed(Failed::Next(stray)) => Some(Anomaly::Next(stray)),
        }
    }
}

impl<const N: usize> ReceiveList<N> {
    /// The order of a list as its cold publication leaves it: every
    /// descriptor but the last armed in ring order and linked, the first one
    /// the walker's start (`HW_RX_BASE_HEAD_20261122`), the one before the
    /// last the tail, its link zero; the last armed and linked by none, held
    /// by the order.
    ///
    /// The list is sized for the longest unit the image admits, `LONGEST`
    /// bytes from its first octet, its header's included: one chain over the walker's list but its tail holds it,
    /// `(N − 2) × G::BUFFER_BYTES ≥ LONGEST`, checked at
    /// monomorphization. It sizes the ring for what the image admits and
    /// proves nothing about the air: a peer may send a longer frame. One
    /// longer than what is armed ahead of it is not stored
    /// (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`).
    ///
    /// ```
    /// # use oer_soc_espressif_family_radio_ieee80211_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BUFFER_BYTES: usize = 256;
    /// }
    /// // 14 × 256 = 3 584 bytes for a unit of 1 664.
    /// let _list = ReceiveList::<16>::published::<Ring, 1_664>();
    /// ```
    ///
    /// A unit longer than the ring holds is refused:
    ///
    /// ```compile_fail,E0080
    /// # use oer_soc_espressif_family_radio_ieee80211_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BUFFER_BYTES: usize = 256;
    /// }
    /// let _list = ReceiveList::<16>::published::<Ring, 3_585>();
    /// ```
    ///
    /// A list has three descriptors at least:
    ///
    /// ```compile_fail,E0080
    /// # use oer_soc_espressif_family_radio_ieee80211_receive_list::*;
    /// struct Ring;
    /// impl Geometry for Ring {
    ///     const BUFFER_BYTES: usize = 256;
    /// }
    /// let _two = ReceiveList::<2>::published::<Ring, 0>();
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
        let cursor = port.cursor();
        let at_last = if cursor.next == Pointer::Zero {
            AtLast::Withheld
        } else {
            AtLast::Given
        };
        let remaining = self
            .last(cursor)
            .map_or(0, |last| self.completed(last, at_last));
        let anomaly = self.walker.anomaly();
        Walk {
            list: self,
            port,
            cursor,
            remaining,
            yielded: 0,
            rearmed: 0,
            appended: 0,
            rung: 0,
            at_last,
            anomaly,
        }
    }

    /// The descriptor `LAST` names, or none: it has named none yet, or the
    /// walker stands in an anomaly, which the list keeps.
    fn last(&mut self, cursor: Cursor<N>) -> Option<Index<N>> {
        let failed = match (self.walker, cursor.last, cursor.next) {
            (Walker::Failed(_), _, _) => return None,
            (_, Pointer::Elsewhere(stray), _) => Failed::Last(LastLost::Elsewhere(stray)),
            (Walker::Walks, Pointer::Zero, _) => Failed::Last(LastLost::Zero),
            (_, _, Pointer::Elsewhere(stray)) => Failed::Next(stray),
            (Walker::Fresh, Pointer::Zero, _) => return None,
            (_, Pointer::At(last), _) => {
                self.walker = Walker::Walks;
                return Some(last);
            }
        };
        self.walker = Walker::Failed(failed);
        None
    }

    /// Descriptors completed from `start` to `LAST` inclusive.
    ///
    /// `LAST` one before `start` is none completed, or the whole list: the
    /// second only where the walker is exhausted (`NEXT` zero) and no descriptor
    /// is held. With one held the walker's list has `N − 1`, so `N` completed is
    /// no state of it: the two words are of two moments. A chain over that whole
    /// list ended between the reads, and its completion pends the next service,
    /// which reads them of one.
    fn completed(&self, last: Index<N>, at_last: AtLast) -> usize {
        let holding = self.start == self.tail.advance(2);
        let distance = self.start.distance_to(last).saturating_add(1);
        match (distance == N, at_last, holding) {
            (true, AtLast::Given, _) | (true, AtLast::Withheld, true) => 0,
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
    /// Descriptors linked behind the tail since the service began.
    appended: usize,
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
}

/// A chain inside the limits of a join into a place of `L` bytes
/// ([`ChainUnit::fit`]).
pub struct ChainFit<'v, 'w, const N: usize, P: Port<N>, const L: usize> {
    walk: &'v mut Walk<'w, N, P>,
    unit: Completed<N>,
    last: P::Last,
}

impl<const N: usize, P: Port<N>, const L: usize> ChainFit<'_, '_, N, P, L> {
    /// Its unit joined into `place` from its first octet by one copy, then its
    /// buffers re-armed in place and linked behind the tail: the unit's bytes,
    /// its header's included.
    pub fn join(self, place: &mut [u8; L]) -> usize {
        let copied = self.walk.port.copy_chain(&self.unit, self.last, place);
        self.walk.port.rearm(Rearmable { unit: self.unit });
        self.walk.linked(self.unit);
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
            if self.list.tail == last {
                // LAST is the tail: nothing is linked behind it, and the
                // held descriptor is appended, linked by none until now
                // (`HW_RX_EXHAUSTED_TAIL_APPEND_EXIT_20261119`). It is held
                // exactly when `start` is two past the tail; a unit at LAST
                // with none held has been appended for already, and its walk
                // rang.
                let held = self.list.tail.advance(1);
                if head != self.list.tail.advance(2) {
                    // Nothing held: the held descriptor was appended for the
                    // unit at LAST, so a unit from `start` ending at the
                    // tail is longer than the walker's list. The walker
                    // wrote what no link gave it.
                    self.anomaly = Some(Anomaly::Length {
                        word: self.port.control(last),
                    });
                    return None;
                }
                self.port.link(self.list.tail, held);
                self.list.tail = held;
                self.appended = self.appended.saturating_add(1);
            }
            self.rung = self.appended;
            match self.port.ring_until_left() {
                Left::Moved(cursor) => {
                    self.cursor = cursor;
                    self.at_last = AtLast::Given;
                    if self.list.last(cursor).is_none() {
                        self.anomaly = self.list.walker.anomaly();
                        return None;
                    }
                }
                Left::Stayed => return None,
                Left::Pending => {
                    self.list.walker = Walker::Failed(Failed::Doorbell);
                    self.anomaly = self.list.walker.anomaly();
                    return None;
                }
            }
        }
        self.offer(head, last, count)
    }

    /// The unit from `head` to `last`, of `count` descriptors, offered by its
    /// last word's length.
    fn offer(
        &mut self,
        head: Index<N>,
        last: Index<N>,
        count: usize,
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
    /// The walker's [`Anomaly`]: the doorbell not taken, `LAST` lost, or the
    /// length at which the walk stopped. What was re-armed is linked and, but
    /// for the doorbell not taken, rung. Of two the first seen is answered: it
    /// is the cause.
    pub fn end(mut self) -> Result<(), Anomaly<P::Control>> {
        self.close();
        // The walk's own came first: the doorbell for what it re-armed came after.
        match self.anomaly.or(self.list.walker.anomaly()) {
            Some(anomaly) => Err(anomaly),
            None => Ok(()),
        }
    }

    /// The port, for the tests to change its behaviour mid-walk.
    #[cfg(test)]
    pub(crate) fn port_for_tests(&mut self) -> &mut P {
        self.port
    }

    /// The doorbell for what was re-armed since the walk last rang it, and
    /// once more when the walker settled with `NEXT` zero and `LAST` short of
    /// the tail; after it nothing is left to ring. A doorbell not taken and a
    /// `LAST` lost are kept by the list, for this walk's end or, when the walk
    /// is let go, the next one's.
    fn close(&mut self) {
        if self.appended == self.rung {
            return;
        }
        self.rung = self.appended;
        let mut rung = self.port.ring();
        if rung == Rung::Accepted {
            let cursor = self.port.cursor();
            let last = self.list.last(cursor);
            if cursor.next == Pointer::Zero && last.is_some_and(|last| last != self.list.tail) {
                rung = self.port.ring();
            }
        }
        if rung == Rung::Pending {
            self.list.walker = Walker::Failed(Failed::Doorbell);
        }
    }

    /// The consumed `unit` (`first..last`, re-armed in place) given back to
    /// the walker's list: everything from `tail + 1` to `last − 1` linked
    /// behind the tail in ring order, the held descriptor first when there
    /// is one; `last` is then held. The tail's link is written last: it
    /// publishes what lies behind it.
    fn linked(&mut self, unit: Completed<N>) {
        let tail = self.list.tail;
        let held = tail.advance(1);
        let holding = self.list.start == tail.advance(2);
        let appended = match (holding, unit.count) {
            (true, 1) => {
                self.port.link(tail, held);
                1
            }
            (true, count) => {
                self.port.link(held, unit.first);
                self.port.link(tail, held);
                count
            }
            (false, 1) => 0,
            (false, count) => {
                self.port.link(tail, unit.first);
                count.saturating_sub(1)
            }
        };
        self.list.tail = unit.last.retreat();
        self.list.start = unit.last.advance(1);
        self.rearmed = self.rearmed.saturating_add(unit.count);
        self.appended = self.appended.saturating_add(appended);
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

    /// The unit's bytes from its first octet: what the walker wrote, its
    /// header's included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.walk.port.chain_len(self.unit.count, self.last)
    }

    /// Whether the unit has no byte.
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
    /// shorter than the unit, or the unit may not be re-armed in place now.
    pub fn fit<const L: usize>(self) -> Result<ChainFit<'v, 'w, N, P, L>, (CopyRefused, Self)> {
        let needed = self.len();
        if L < needed {
            return Err((CopyRefused::Short { needed }, self));
        }
        if let Some(blocked) = self.walk.cursor.blocks(self.unit.last) {
            return Err((CopyRefused::Blocked(blocked), self));
        }
        Ok(ChainFit {
            walk: self.walk,
            unit: self.unit,
            last: self.last,
        })
    }

    /// Its buffers re-armed in place and linked behind the tail, its bytes not
    /// read: for a caller with no place for it.
    ///
    /// # Errors
    ///
    /// [`RebindBlocked`] with the unit, unchanged.
    pub fn discard(self) -> Result<(), (RebindBlocked, Self)> {
        if let Some(blocked) = self.walk.cursor.blocks(self.unit.last) {
            return Err((blocked, self));
        }
        self.walk.port.rearm(Rearmable { unit: self.unit });
        self.walk.linked(self.unit);
        Ok(())
    }
}

impl<'w, const N: usize, P: Port<N>> oer_soc_espressif_family_radio_ieee80211_receive_keeper::Walk
    for Walk<'w, N, P>
{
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

impl<'v, 'w, const N: usize, P: Port<N>>
    oer_soc_espressif_family_radio_ieee80211_receive_keeper::Single for SingleUnit<'v, 'w, N, P>
{
    type Buffer = P::Buffer;
    type Blocked = RebindBlocked;
    type Exchange = Exchange<'v, 'w, N, P>;

    fn frame_len(&self) -> FrameBytes {
        FrameBytes::new(self.len())
    }

    fn exchange(self) -> Result<Exchange<'v, 'w, N, P>, (RebindBlocked, Self)> {
        SingleUnit::exchange(self)
    }
}

impl<const N: usize, P: Port<N>> oer_soc_espressif_family_radio_ieee80211_receive_keeper::Exchange
    for Exchange<'_, '_, N, P>
{
    type Buffer = P::Buffer;

    fn rebind(self, spare: P::Buffer) -> P::Buffer {
        Exchange::rebind(self, spare)
    }
}

impl<'v, 'w, const N: usize, P: Port<N>>
    oer_soc_espressif_family_radio_ieee80211_receive_keeper::Chain for ChainUnit<'v, 'w, N, P>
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

impl<const N: usize, P: Port<N>, const L: usize>
    oer_soc_espressif_family_radio_ieee80211_receive_keeper::Fit<L> for ChainFit<'_, '_, N, P, L>
{
    fn join(self, place: &mut [u8; L]) -> UnitBytes {
        UnitBytes::new(ChainFit::join(self, place))
    }
}
