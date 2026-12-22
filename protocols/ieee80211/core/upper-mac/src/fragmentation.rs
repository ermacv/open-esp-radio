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
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_values_time::{Duration, Instant};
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
    /// Every context holds an MSDU that waits for its reader.
    NoContext,
}

/// The name of a whole MSDU, which lies in its context until its reader
/// gives the name back ([`Fragments::free`]).
#[derive(Debug, Eq, PartialEq)]
#[must_use = "a whole MSDU holds its context until it is freed"]
pub struct WholeMsdu(u8);

/// What a fragment made of its MSDU.
#[derive(Debug, Eq, PartialEq)]
pub enum Joined {
    /// More of it is to come.
    Begun,
    /// It is whole, an Ethernet frame of this EtherType.
    Whole(WholeMsdu, EtherType),
}

/// What a context holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Held {
    Nothing,
    Begun(Begun),
    /// An Ethernet frame of `length` octets, from `transmitter`.
    Whole {
        transmitter: Eui48,
        length: u16,
    },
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
    end: u16,
    since: Instant,
}

/// The memory of one MSDU.
pub struct FragmentContext {
    held: Held,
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
            held: Held::Nothing,
            bytes: [0; CAPACITY],
        }
    }

    /// Write `part` behind `end` octets: the new end.
    fn write(&mut self, end: usize, part: &[u8]) -> Result<u16, FragmentRefused> {
        let to = end
            .checked_add(part.len())
            .ok_or(FragmentRefused::TooLong)?;
        let target = self
            .bytes
            .get_mut(end..to)
            .ok_or(FragmentRefused::TooLong)?;
        oer_portable_values_bounded::copy(target, part);
        u16::try_from(to).map_err(|_| FragmentRefused::TooLong)
    }

    /// The MSDU `begun` has its last fragment, up to `end`: the Ethernet
    /// frame it becomes where it lies, by its EtherType.
    fn finish(&mut self, begun: &Begun, end: u16) -> Result<EtherType, FragmentRefused> {
        let (front, _) = self
            .bytes
            .split_first_chunk_mut::<FRONT>()
            .ok_or(FragmentRefused::NoEtherType)?;
        let [.., l0, l1, l2, l3, l4, l5, l6, l7] = *front;
        let ether_type = rfc1042_ether_type([l0, l1, l2, l3, l4, l5, l6, l7])
            .filter(|_| usize::from(end) >= FRONT)
            .ok_or(FragmentRefused::NoEtherType)?;
        let addresses = begun
            .destination
            .octets()
            .into_iter()
            .chain(begun.source.octets());
        for (target, octet) in front.iter_mut().zip(addresses) {
            *target = octet;
        }
        self.held = Held::Whole {
            transmitter: begun.lane.transmitter,
            length: end,
        };
        Ok(ether_type)
    }
}

/// The MSDUs in fragments of one receiver.
pub struct Fragments<'m> {
    contexts: &'m mut [FragmentContext],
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
        Self {
            contexts,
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
    ) -> Result<Joined, FragmentRefused> {
        let first = fragment.sequence.fragment() == 0;
        let within = self.whole_within;
        // What the lane began, else, for a new MSDU, a free context, else the
        // one that began first; none that waits for its reader.
        let found = self
            .contexts
            .iter_mut()
            .zip(0_u8..)
            .filter_map(|(context, index)| {
                let rank = match &context.held {
                    Held::Begun(begun) if begun.lane == fragment.lane => (0, Instant::EPOCH),
                    Held::Nothing if first => (1, Instant::EPOCH),
                    Held::Begun(begun) if first => (2, begun.since),
                    Held::Nothing | Held::Begun(_) | Held::Whole { .. } => return None,
                };
                Some((rank, context, index))
            })
            .min_by_key(|(rank, ..)| *rank);
        let (context, index) = match found {
            Some((_, context, index)) => (context, index),
            None if first => return Err(FragmentRefused::NoContext),
            None => return Err(FragmentRefused::Orphan),
        };
        // Given up until the fragment is written.
        let begun = match core::mem::replace(&mut context.held, Held::Nothing) {
            _ if first => Begun::first(fragment, now),
            Held::Begun(begun) if !begun.late(now, within) => begun.next(fragment)?,
            Held::Nothing | Held::Begun(_) | Held::Whole { .. } => {
                return Err(FragmentRefused::Orphan);
            }
        };
        let end = context.write(usize::from(begun.end), fragment.part)?;
        match fragment.more {
            MoreFragments::Follow => {
                context.held = Held::Begun(Begun { end, ..begun });
                Ok(Joined::Begun)
            }
            MoreFragments::Last => {
                let ether_type = context.finish(&begun, end)?;
                Ok(Joined::Whole(WholeMsdu(index), ether_type))
            }
        }
    }

    /// The Ethernet frame of `msdu` and its transmitter.
    ///
    /// `None` does not happen: a name is made for a context that holds a
    /// whole MSDU, which only its return changes. The `Option` is the
    /// table's read, which safe Rust gives a failure path.
    pub fn frame(&self, msdu: &WholeMsdu) -> Option<(Eui48, &[u8])> {
        let context = self.contexts.get(usize::from(msdu.0))?;
        match context.held {
            Held::Whole {
                transmitter,
                length,
            } => Some((transmitter, context.bytes.get(..usize::from(length))?)),
            Held::Nothing | Held::Begun(_) => None,
        }
    }

    /// The reader has done with `msdu`: its context is free.
    pub fn free(&mut self, WholeMsdu(index): WholeMsdu) {
        if let Some(context) = self.contexts.get_mut(usize::from(index)) {
            context.held = Held::Nothing;
        }
    }

    /// Give up what `transmitter` began: its link ended, or its key is
    /// removed. A whole MSDU stays its reader's.
    pub fn forget(&mut self, transmitter: Eui48) {
        for context in &mut *self.contexts {
            if matches!(&context.held, Held::Begun(begun) if begun.lane.transmitter == transmitter)
            {
                context.held = Held::Nothing;
            }
        }
    }
}

impl Begun {
    /// An MSDU whose first fragment is `fragment`, not yet written.
    fn first(fragment: &Fragment<'_>, now: Instant) -> Self {
        Self {
            lane: fragment.lane,
            destination: fragment.destination,
            source: fragment.source,
            msdu: SequenceNumber::from_sequence_control(fragment.sequence),
            last: 0,
            number: fragment.number,
            end: START,
            since: now,
        }
    }

    /// Whether it took longer than `within` until `now`.
    fn late(&self, now: Instant, within: Duration) -> bool {
        now.checked_duration_since(self.since)
            .is_some_and(|taken| taken >= within)
    }

    /// The same MSDU with `fragment` for its last.
    fn next(self, fragment: &Fragment<'_>) -> Result<Self, FragmentRefused> {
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
            ..self
        })
    }
}

#[cfg(test)]
mod tests;
