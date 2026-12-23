//! MSDUs received in fragments, put together above the port (IEEE Std
//! 802.11-2020, 10.5).
//!
//! The hardware gives each fragment as an MPDU of its own, decrypted by
//! itself, and checks nothing across them. An MSDU is delivered only if all
//! its fragments are of one transmitter and one lane, of one Sequence
//! Number, in order from the first to the last, all protected or none, and,
//! when protected, with packet numbers that follow each other (12.5.3.4.4);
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
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::data::{LLC_SNAP_HEADER_LEN, rfc1042_ether_type};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};

use crate::packet_number::advance;

/// The most contexts an owner's memory has.
pub const CONTEXTS: usize = 8;

/// The fewest contexts the standard asks of a station. A composition may
/// give fewer, none too: that is its departure.
///
/// SOURCE: IEEE Std 802.11, MSDU and MMPDU defragmentation (10.5 in the 2020
/// edition), "A STA shall support the concurrent reception of fragments of
/// at least three MSDUs or MMPDUs", as the working group quotes it (TGm
/// reflector, CID 3392, 2015-01-14).
pub const LEAST_CONTEXTS: usize = 3;

/// Octets of an Ethernet frame's two addresses.
const ADDRESSES: usize = 12;
/// Where an MSDU's first octet lies in a context: its LLC/SNAP header then
/// ends with the EtherType right behind the room of the two addresses, so
/// the whole MSDU becomes an Ethernet frame where it lies.
const START: u16 = 6;
/// Where the EtherType ends, and the payload begins.
const FRONT: usize = START as usize + LLC_SNAP_HEADER_LEN;
const _: () = if FRONT != ADDRESSES + 2 {
    panic!("the EtherType of the LLC/SNAP header is the Ethernet frame's")
};
/// The longest Ethernet payload.
const PAYLOAD: usize = 1500;
/// Octets of a context: an Ethernet frame of the longest payload.
const CAPACITY: usize = ADDRESSES + 2 + PAYLOAD;

/// The sequence of MSDUs a fragment belongs to: a transmitter's of one TID,
/// or its frames without one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lane {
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

/// A whole MSDU, an Ethernet frame: its context, lent out until its reader
/// gives it back ([`Fragments::free`]).
#[must_use = "a whole MSDU holds its context until it is freed"]
pub struct WholeMsdu<'m>(&'m mut FragmentContext);

impl WholeMsdu<'_> {
    /// The station that sent it.
    pub const fn transmitter(&self) -> Eui48 {
        self.0.msdu.lane.transmitter
    }

    /// The Ethernet frame.
    pub fn frame(&self) -> &[u8] {
        self.0.msdu.end.prefix(&self.0.bytes)
    }

    /// The number of its context among its owner's, which no other MSDU has
    /// while this one is out.
    pub const fn number(&self) -> Index<CONTEXTS> {
        self.0.number
    }
}

/// Written out: the frame's octets are a peer's data.
impl core::fmt::Debug for WholeMsdu<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("WholeMsdu").field(&self.0.number).finish()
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
    /// It is whole, an Ethernet frame of this EtherType.
    Whole(WholeMsdu<'m>, EtherType),
}

/// Whether a context that is not out has an MSDU begun.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ContextIs {
    Free,
    Begun,
}

/// An MSDU's fragments so far.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Begun {
    lane: Lane,
    destination: Eui48,
    source: Eui48,
    msdu: SequenceNumber,
    /// The number of the last fragment.
    last: u8,
    /// The last one's packet number.
    number: Option<CcmpPacketNumber>,
    /// Octets of the context filled, from its beginning.
    end: Length<CAPACITY>,
    since: Instant,
}

/// The memory of one MSDU.
pub struct FragmentContext {
    /// Its number among its owner's contexts, given with its memory.
    number: Index<CONTEXTS>,
    is: ContextIs,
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
            number: Index::FIRST,
            is: ContextIs::Free,
            msdu: Begun::VACANT,
            bytes: [0; CAPACITY],
        }
    }

    /// How far it is from being the context of `fragment`, the least first;
    /// `None`: it cannot be. What the lane began comes first, else, for a new
    /// MSDU, a free context, else the one that began first.
    fn rank(&self, fragment: &Fragment<'_>) -> Option<(u8, Instant)> {
        let first = fragment.first();
        match self.is {
            ContextIs::Begun if self.msdu.lane == fragment.lane => Some((0, Instant::EPOCH)),
            ContextIs::Free if first => Some((1, Instant::EPOCH)),
            ContextIs::Begun if first => Some((2, self.msdu.since)),
            ContextIs::Free | ContextIs::Begun => None,
        }
    }

    /// Join `fragment` to what this context has of its MSDU, given up when it
    /// took longer than `within`: the EtherType when that was its last.
    ///
    /// # Errors
    ///
    /// It was not joined, and the context is free.
    fn join(
        &mut self,
        fragment: &Fragment<'_>,
        now: Instant,
        within: Duration,
    ) -> Result<Option<EtherType>, FragmentRefused> {
        // Given up until the fragment is written.
        let had = core::mem::replace(&mut self.is, ContextIs::Free);
        let begun = if fragment.first() {
            Begun::first(fragment, now)
        } else if had == ContextIs::Begun && !self.msdu.late(now, within) {
            self.msdu.next(fragment)?
        } else {
            return Err(FragmentRefused::Orphan);
        };
        let end = self.write(begun.end, fragment.part)?;
        self.msdu = Begun { end, ..begun };
        match fragment.more {
            MoreFragments::Follow => {
                self.is = ContextIs::Begun;
                Ok(None)
            }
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

    /// The MSDU has its last fragment: the Ethernet frame it becomes where it
    /// lies, by its EtherType.
    fn finish(&mut self) -> Result<EtherType, FragmentRefused> {
        let (front, _) = self
            .bytes
            .split_first_chunk_mut::<FRONT>()
            .ok_or(FragmentRefused::NoEtherType)?;
        let [.., l0, l1, l2, l3, l4, l5, l6, l7] = *front;
        let ether_type = rfc1042_ether_type([l0, l1, l2, l3, l4, l5, l6, l7])
            .filter(|_| self.msdu.end.get() >= FRONT)
            .ok_or(FragmentRefused::NoEtherType)?;
        let addresses = self
            .msdu
            .destination
            .octets()
            .into_iter()
            .chain(self.msdu.source.octets());
        for (target, octet) in front.iter_mut().zip(addresses) {
            *target = octet;
        }
        Ok(ether_type)
    }
}

/// Where a context of a receiver is.
enum Shelf<'m> {
    /// With the receiver: free, or an MSDU begun in it.
    Here(&'m mut FragmentContext),
    /// Out, a whole MSDU with its reader; or never given, the composition having
    /// fewer than [`CONTEXTS`].
    Away,
}

/// The MSDUs in fragments of one receiver.
pub struct Fragments<'m> {
    /// Each context at its number.
    contexts: [Shelf<'m>; CONTEXTS],
    /// How long an MSDU may take from its first fragment to its last.
    whole_within: Duration,
}

impl<'m> Fragments<'m> {
    /// Over the memory of `contexts`, of which none may be: then no MSDU in
    /// fragments is taken. Each is given up `whole_within` after its first
    /// fragment came.
    pub fn new<const N: usize>(
        contexts: &'m mut [FragmentContext; N],
        whole_within: Duration,
    ) -> Self {
        const {
            if N > CONTEXTS {
                panic!("a receiver has at most CONTEXTS contexts");
            }
        };
        let mut shelves = [const { Shelf::Away }; CONTEXTS];
        for ((shelf, number), context) in shelves.iter_mut().zip(Index::every()).zip(contexts) {
            context.number = number;
            context.is = ContextIs::Free;
            *shelf = Shelf::Here(context);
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
            .filter_map(|(shelf, number)| match shelf {
                Shelf::Here(context) => Some((context.rank(fragment)?, number)),
                Shelf::Away => None,
            })
            .min_by_key(|(rank, _)| *rank);
        let shelf = found
            .map(|(_, number)| core::mem::replace(number.slot(&mut self.contexts), Shelf::Away));
        let context = match shelf {
            Some(Shelf::Here(context)) => context,
            Some(Shelf::Away) | None if fragment.first() => return Err(FragmentRefused::NoContext),
            Some(Shelf::Away) | None => return Err(FragmentRefused::Orphan),
        };
        let joined = context.join(fragment, now, self.whole_within);
        let whole = WholeMsdu(context);
        match joined {
            Ok(Some(ether_type)) => Ok(Joined::Whole(whole, ether_type)),
            Ok(None) => {
                self.shelve(whole);
                Ok(Joined::Begun)
            }
            Err(refused) => {
                self.shelve(whole);
                Err(refused)
            }
        }
    }

    /// Put a context back at its number, whose shelf is empty while it is out.
    fn shelve(&mut self, WholeMsdu(context): WholeMsdu<'m>) {
        let number = context.number;
        *number.slot(&mut self.contexts) = Shelf::Here(context);
    }

    /// The reader has done with `msdu`: its context is free.
    pub fn free(&mut self, msdu: WholeMsdu<'m>) {
        // A context is out only once it was given up or made whole
        // ([`FragmentContext::join`]): it comes back free.
        self.shelve(msdu);
    }

    /// Give up what `transmitter` began: its link ended, or its key is
    /// removed. A whole MSDU stays its reader's.
    pub fn forget(&mut self, transmitter: Eui48) {
        for shelf in &mut self.contexts {
            if let Shelf::Here(context) = shelf
                && context.msdu.lane.transmitter == transmitter
            {
                context.is = ContextIs::Free;
            }
        }
    }
}

impl Fragment<'_> {
    /// Whether it begins its MSDU.
    fn first(&self) -> bool {
        self.sequence.fragment() == 0
    }
}

impl Begun {
    /// What stands in a context where no MSDU was begun yet, which nothing reads:
    /// a begun one is read of a context that is [`ContextIs::Begun`], or whole.
    const VACANT: Self = Self {
        lane: Lane {
            transmitter: Eui48::ZERO,
            tid: None,
        },
        destination: Eui48::ZERO,
        source: Eui48::ZERO,
        msdu: SequenceNumber::ZERO,
        last: 0,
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
            last: 0,
            number: fragment.number,
            end: Length::constant::<{ START as usize }>(),
            since: now,
        }
    }

    /// Whether it took longer than `within` until `now`.
    fn late(&self, now: Instant, within: Duration) -> bool {
        now.checked_duration_since(self.since)
            .is_some_and(|taken| taken >= within)
    }

    /// The same MSDU with `fragment` for its last.
    fn next(&self, fragment: &Fragment<'_>) -> Result<Self, FragmentRefused> {
        let follows = match (self.number, fragment.number) {
            (None, None) => true,
            (Some(last), Some(number)) => advance(last, 1) == Ok(number),
            // One was protected and the other was not.
            (Some(_), None) | (None, Some(_)) => false,
        };
        if !follows
            || SequenceNumber::from_sequence_control(fragment.sequence) != self.msdu
            || self.last.checked_add(1) != Some(fragment.sequence.fragment())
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
