//! MSDUs received in fragments, put together above the port (IEEE Std
//! 802.11-2024, 10.5).
//!
//! The hardware gives each fragment as an MPDU of its own, decrypted by
//! itself, and checks nothing across them. An MSDU is delivered only if all
//! its fragments are of one transmitter and one lane, of one Sequence
//! Number, in order from the first to the last, all protected or none, and,
//! when protected, with packet numbers that follow each other (12.5.2.4.4);
//! else nothing of it is.
//!
//! That they are of one key and one installation of it is their owner's:
//! it calls [`Fragments::forget`] at a link's end and at the removal of the
//! peer's key, so that a context never holds a fragment of an earlier one.
//! The owner checks each fragment's integrity, its packet number against the
//! key's own and whether it is a retry, before it is joined.
//!
//! A context is the memory of one MSDU. The composition gives as many as it
//! wants; a new MSDU takes a free one, else the one whose MSDU began first.
//! A transmitter sends the MSDUs of a lane one after the other, so a first
//! fragment ends what its lane began before.
//!
//! A whole MSDU is its context, lent out ([`WholeMsdu`]): the contexts have it
//! while it is free or being filled, its reader while it is whole. So its frame
//! is read from the name and no table is asked, and its return finds its own
//! shelf empty.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length, bits::U8};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::data::{LLC_SNAP_HEADER_LEN, MsduParts, rfc1042_ether_type};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};

use crate::packet_number::advance;

/// The most contexts an owner's memory has.
pub const CONTEXTS: usize = 8;

/// The fewest contexts of a receiver, as many as the standard asks of a station.
///
/// SOURCE: IEEE Std 802.11-2024, 10.5 (MSDU, A-MSDU, and MMPDU
/// defragmentation): the fragments of three at least, all at once.
pub const LEAST_CONTEXTS: usize = 3;

/// The LLC/SNAP header of an MSDU: behind it, and its EtherType, the payload begins.
const FRONT: usize = LLC_SNAP_HEADER_LEN;
/// The longest Ethernet payload.
const PAYLOAD: usize = 1500;
/// Octets of a context: an MSDU of the longest payload.
const CAPACITY: usize = FRONT + PAYLOAD;

/// The sequence of MSDUs a fragment belongs to: a transmitter's to one
/// receiver, of one TID, or its frames without one. The receiver is one of our
/// own addresses, of which a radio has one an interface: a device may be the peer of
/// two of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lane {
    pub receiver: Eui48,
    pub transmitter: Eui48,
    pub tid: Option<Tid>,
}

/// The More Fragments subfield.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoreFragments {
    /// Another fragment of the MSDU follows.
    Follow,
    /// This is the last.
    Last,
}

/// One fragment of an MSDU, checked by itself.
#[derive(Clone, Copy, Debug)]
pub struct Fragment<'f> {
    pub lane: Lane,
    pub destination: Eui48,
    pub source: Eui48,
    /// The MSDU's number and the fragment's.
    pub sequence: SequenceControl,
    pub more: MoreFragments,
    /// Its packet number; `None` for an unprotected one.
    pub number: Option<CcmpPacketNumber>,
    /// Its part of the MSDU.
    pub part: &'f [u8],
}

/// Why a fragment was not joined. What its lane had begun is given up, but
/// for a refusal that names no MSDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FragmentRefused {
    /// The MSDU it goes on with is not there: its first fragment was never
    /// taken, or it was given up.
    Orphan,
    /// It does not follow the last one: another number, another MSDU, other
    /// addresses, or the packet number is not the next.
    DoesNotFollow,
    /// The MSDU is longer than an Ethernet frame holds.
    TooLong,
    /// The MSDU begins with no RFC 1042 header.
    NoEtherType,
    /// Every context is out, a whole MSDU with its reader.
    NoContext,
}

/// A whole MSDU: its context, lent out until its reader gives it back
/// ([`Fragments::free`]), and its EtherType.
#[must_use = "a whole MSDU holds its context until it is freed"]
pub struct WholeMsdu<'m>(&'m mut FragmentContext, EtherType);

impl WholeMsdu<'_> {
    /// The lane it came in.
    pub const fn lane(&self) -> Lane {
        self.0.msdu.lane
    }

    /// The MSDU.
    pub fn msdu(&self) -> MsduParts<'_> {
        let Begun {
            destination,
            source,
            end,
            ..
        } = self.0.msdu;
        MsduParts {
            destination,
            source,
            ether_type: self.1,
            // It is as long as its front at least ([`FragmentContext::finish`]).
            payload: end.prefix(&self.0.bytes).get(FRONT..).unwrap_or(&[]),
        }
    }

    /// The number of its context among its owner's, which no other MSDU has
    /// while this one is out.
    pub const fn number(&self) -> Index<CONTEXTS> {
        self.0.shelf
    }
}

/// Written out: the frame's octets are a peer's data.
impl core::fmt::Debug for WholeMsdu<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("WholeMsdu").field(&self.0.shelf).finish()
    }
}

/// Two names are never of one context: they are equal by its number, for a test.
#[cfg(test)]
impl PartialEq for WholeMsdu<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.number() == other.number()
    }
}

/// What a fragment made of its MSDU.
#[derive(Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub enum Joined<'m> {
    /// More of it is to come.
    Begun,
    /// It is whole.
    Whole(WholeMsdu<'m>),
}

/// An MSDU's fragments so far.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Begun {
    lane: Lane,
    destination: Eui48,
    source: Eui48,
    msdu: SequenceNumber,
    /// The number of the last fragment.
    last: U8<4>,
    /// The last one's packet number.
    number: Option<CcmpPacketNumber>,
    /// Octets of the context filled, from its beginning.
    end: Length<CAPACITY>,
    since: Instant,
}

/// The memory of one MSDU.
pub struct FragmentContext {
    /// Its number among its owner's contexts, given with its memory.
    shelf: Index<CONTEXTS>,
    /// The MSDU begun in it last, or [`Begun::VACANT`]: a begun one's fragments
    /// so far, a whole one's transmitter and length.
    msdu: Begun,
    bytes: [u8; CAPACITY],
}

impl Default for FragmentContext {
    fn default() -> Self {
        Self::new()
    }
}

impl FragmentContext {
    /// One that holds nothing, built where it lies.
    pub const fn new() -> Self {
        Self {
            shelf: Index::FIRST,
            msdu: Begun::VACANT,
            bytes: [0; CAPACITY],
        }
    }

    /// Join `fragment` to `msdu`, its MSDU with it: the EtherType when that was
    /// its last.
    fn join(
        &mut self,
        msdu: Begun,
        fragment: &Fragment<'_>,
    ) -> Result<Option<EtherType>, FragmentRefused> {
        let end = self.write(msdu.end, fragment.part)?;
        self.msdu = Begun { end, ..msdu };
        match fragment.more {
            MoreFragments::Follow => Ok(None),
            MoreFragments::Last => self.finish().map(Some),
        }
    }

    /// Write `part` behind `end` octets: the new end.
    fn write(
        &mut self,
        end: Length<CAPACITY>,
        part: &[u8],
    ) -> Result<Length<CAPACITY>, FragmentRefused> {
        let to = end
            .get()
            .checked_add(part.len())
            .and_then(|to| Length::new(to).ok())
            .ok_or(FragmentRefused::TooLong)?;
        let target = self
            .bytes
            .get_mut(end.get()..to.get())
            .ok_or(FragmentRefused::TooLong)?;
        oer_portable_values_bounded::copy(target, part);
        Ok(to)
    }

    /// The MSDU has its last fragment: its EtherType, when it is as long as its front.
    fn finish(&self) -> Result<EtherType, FragmentRefused> {
        let (front, _) = self
            .bytes
            .split_first_chunk::<FRONT>()
            .ok_or(FragmentRefused::NoEtherType)?;
        rfc1042_ether_type(*front)
            .filter(|_| self.msdu.end.get() >= FRONT)
            .ok_or(FragmentRefused::NoEtherType)
    }
}

/// How far a context is from being that of a fragment, the nearest first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Nearness {
    /// The fragment's lane began an MSDU in it.
    ItsLanes,
    /// It is free, for a new MSDU.
    Free,
    /// Another lane began an MSDU in it at this moment, which gives way to a new one: the
    /// one that began first does.
    GivesWay(Instant),
}

/// Where a context of a receiver is, and whether an MSDU is begun in it.
enum Shelf<'m> {
    /// Here, for a new MSDU.
    Free(&'m mut FragmentContext),
    /// Here, with the fragments of an MSDU so far.
    Begun(&'m mut FragmentContext),
    /// Out, a whole MSDU with its reader; or never given, the composition having
    /// fewer than [`CONTEXTS`].
    Away,
}

impl Shelf<'_> {
    /// How near its context is to being that of `fragment`; `None`: it cannot be.
    fn nearness(&self, fragment: &Fragment<'_>) -> Option<Nearness> {
        let first = fragment.first();
        match self {
            Self::Begun(context) if context.msdu.lane == fragment.lane => Some(Nearness::ItsLanes),
            Self::Free(_) if first => Some(Nearness::Free),
            Self::Begun(context) if first => Some(Nearness::GivesWay(context.msdu.since)),
            Self::Free(_) | Self::Begun(_) | Self::Away => None,
        }
    }
}

/// The MSDUs in fragments of one receiver.
pub struct Fragments<'m> {
    /// Each context at its number.
    contexts: [Shelf<'m>; CONTEXTS],
    /// How long an MSDU may take from its first fragment to its last.
    whole_within: Duration,
}

impl<'m> Fragments<'m> {
    /// Over the memory of `contexts`, [`LEAST_CONTEXTS`] at least. Each MSDU is given up
    /// `whole_within` after its first fragment came.
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_time_values::Duration;
    /// use oer_protocols_ieee80211_core_upper_mac::fragmentation::{FragmentContext, Fragments};
    /// fn two(contexts: &mut [FragmentContext; 2]) -> Fragments<'_> {
    ///     Fragments::new(contexts, Duration::from_millis(500))
    /// }
    /// // Instantiated, so its check runs.
    /// let _: fn(&mut [FragmentContext; 2]) -> Fragments<'_> = two;
    /// ```
    pub fn new<const N: usize>(
        contexts: &'m mut [FragmentContext; N],
        whole_within: Duration,
    ) -> Self {
        const {
            if N > CONTEXTS {
                panic!("a receiver has at most CONTEXTS contexts");
            }
            if N < LEAST_CONTEXTS {
                panic!("a receiver has LEAST_CONTEXTS contexts at least");
            }
        };
        let mut shelves = [const { Shelf::Away }; CONTEXTS];
        for ((shelf, number), context) in shelves.iter_mut().zip(Index::every()).zip(contexts) {
            context.shelf = number;
            *shelf = Shelf::Free(context);
        }
        Self {
            contexts: shelves,
            whole_within,
        }
    }

    /// Join `fragment` at `now`.
    ///
    /// # Errors
    ///
    /// It was not joined, and what its lane had begun is given up.
    pub fn join(
        &mut self,
        fragment: &Fragment<'_>,
        now: Instant,
    ) -> Result<Joined<'m>, FragmentRefused> {
        let found = self
            .contexts
            .iter()
            .zip(Index::<CONTEXTS>::every())
            .filter_map(|(shelf, number)| Some((shelf.nearness(fragment)?, number)))
            .min_by_key(|(nearness, _)| *nearness);
        // Its shelf is empty until the context comes back.
        let shelf = found
            .map(|(_, number)| core::mem::replace(number.slot(&mut self.contexts), Shelf::Away));
        let (context, msdu) = match shelf {
            Some(Shelf::Free(context) | Shelf::Begun(context)) if fragment.first() => {
                (context, Ok(Begun::first(fragment, now)))
            }
            Some(Shelf::Begun(context)) => {
                let msdu = context.msdu.next(fragment, now, self.whole_within);
                (context, msdu)
            }
            Some(Shelf::Free(context)) => (context, Err(FragmentRefused::Orphan)),
            Some(Shelf::Away) | None if fragment.first() => return Err(FragmentRefused::NoContext),
            Some(Shelf::Away) | None => return Err(FragmentRefused::Orphan),
        };
        match msdu.and_then(|msdu| context.join(msdu, fragment)) {
            Ok(Some(ether_type)) => Ok(Joined::Whole(WholeMsdu(context, ether_type))),
            Ok(None) => {
                let shelf = context.shelf;
                *shelf.slot(&mut self.contexts) = Shelf::Begun(context);
                Ok(Joined::Begun)
            }
            Err(refused) => {
                self.shelve(context);
                Err(refused)
            }
        }
    }

    /// The reader has done with `msdu`: its context is free again, on its own
    /// shelf, which is empty while it is out.
    pub fn free(&mut self, WholeMsdu(context, _): WholeMsdu<'m>) {
        self.shelve(context);
    }

    fn shelve(&mut self, context: &'m mut FragmentContext) {
        let shelf = context.shelf;
        *shelf.slot(&mut self.contexts) = Shelf::Free(context);
    }

    /// Give up what `transmitter` began to send to `receiver`: its link ended, or
    /// its key is removed. A whole MSDU stays its reader's.
    pub fn forget(&mut self, receiver: Eui48, transmitter: Eui48) {
        for shelf in &mut self.contexts {
            *shelf = match core::mem::replace(shelf, Shelf::Away) {
                Shelf::Begun(context)
                    if (context.msdu.lane.receiver, context.msdu.lane.transmitter)
                        == (receiver, transmitter) =>
                {
                    Shelf::Free(context)
                }
                other => other,
            };
        }
    }
}

impl Fragment<'_> {
    /// Whether it begins its MSDU.
    fn first(&self) -> bool {
        self.sequence.fragment() == U8::ZERO
    }
}

impl Begun {
    /// What stands in a context where no MSDU was begun yet, which nothing reads:
    /// a begun one is read of a context on a [`Shelf::Begun`], or whole.
    const VACANT: Self = Self {
        lane: Lane {
            receiver: Eui48::ZERO,
            transmitter: Eui48::ZERO,
            tid: None,
        },
        destination: Eui48::ZERO,
        source: Eui48::ZERO,
        msdu: SequenceNumber::ZERO,
        last: U8::ZERO,
        number: None,
        end: Length::ZERO,
        since: Instant::EPOCH,
    };

    /// An MSDU whose first fragment is `fragment`, not yet written.
    fn first(fragment: &Fragment<'_>, now: Instant) -> Self {
        Self {
            lane: fragment.lane,
            destination: fragment.destination,
            source: fragment.source,
            msdu: SequenceNumber::from_sequence_control(fragment.sequence),
            last: U8::ZERO,
            number: fragment.number,
            end: Length::ZERO,
            since: now,
        }
    }

    /// Whether it took longer than `within` until `now`.
    fn late(&self, now: Instant, within: Duration) -> bool {
        now.checked_duration_since(self.since)
            .is_some_and(|taken| taken >= within)
    }

    /// The same MSDU with `fragment` for its last, at `now`.
    fn next(
        &self,
        fragment: &Fragment<'_>,
        now: Instant,
        within: Duration,
    ) -> Result<Self, FragmentRefused> {
        if self.late(now, within) {
            return Err(FragmentRefused::Orphan);
        }
        let follows = match (self.number, fragment.number) {
            (None, None) => true,
            (Some(last), Some(number)) => advance(last, 1) == Ok(number),
            // One was protected and the other was not.
            (Some(_), None) | (None, Some(_)) => false,
        };
        if !follows
            || SequenceNumber::from_sequence_control(fragment.sequence) != self.msdu
            || self.last.get().checked_add(1) != Some(fragment.sequence.fragment().get())
            || (fragment.destination, fragment.source) != (self.destination, self.source)
        {
            return Err(FragmentRefused::DoesNotFollow);
        }
        Ok(Self {
            last: fragment.sequence.fragment(),
            number: fragment.number,
            ..*self
        })
    }
}

#[cfg(test)]
mod tests;
