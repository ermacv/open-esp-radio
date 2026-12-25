//! What a network reads of a received unit that it was lent: its MSDUs, each where it lies.
//!
//! Nothing is written into a unit. The engine read it whole and says where its MSDUs are; the
//! network takes them one after another, in any of its turns.

use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::data::{AmsduSubframes, MsduParts};

use crate::engine::Peer;

/// Octets of a unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Span {
    at: u16,
    length: u16,
}

impl Span {
    /// `length` octets from `at`; `None` past what a unit has.
    pub(crate) fn new(at: usize, length: usize) -> Option<Self> {
        Some(Self {
            at: u16::try_from(at).ok()?,
            length: u16::try_from(length).ok()?,
        })
    }

    /// Those of `unit`.
    fn of(self, unit: &[u8]) -> Option<&[u8]> {
        let begins = usize::from(self.at);
        unit.get(begins..begins.saturating_add(usize::from(self.length)))
    }
}

/// Where the MSDUs of a unit lie, which was read whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Msdus {
    /// One, by itself.
    One {
        destination: Eui48,
        source: Eui48,
        ether_type: EtherType,
        payload: Span,
    },
    /// An A-MSDU's. Each is found by the length of the one before it.
    Aggregate {
        subframes: Span,
        /// How many of them are the network's, one at least.
        count: u16,
        /// The interface that sent some of them itself, to a group: those are not its network's.
        returned: Option<Eui48>,
    },
}

impl Msdus {
    /// How many the network gets.
    pub(crate) const fn count(&self) -> u16 {
        match self {
            Self::One { .. } => 1,
            Self::Aggregate { count, .. } => *count,
        }
    }

    /// The MSDU of `unit` at `next`, and the one behind it.
    fn at<'u>(&self, unit: &'u [u8], next: NextMsdu) -> Option<(MsduParts<'u>, NextMsdu)> {
        match *self {
            Self::One {
                destination,
                source,
                ether_type,
                payload,
            } => {
                let payload = payload.of(unit).filter(|_| next == NextMsdu::FIRST)?;
                let msdu = MsduParts {
                    destination,
                    source,
                    ether_type,
                    payload,
                };
                Some((msdu, NextMsdu::BEHIND))
            }
            Self::Aggregate {
                subframes,
                returned,
                ..
            } => {
                let all = subframes.of(unit)?;
                let mut left = AmsduSubframes::within(all.get(usize::from(next.0)..)?);
                loop {
                    let msdu = left.next()?.ok()?;
                    let group = IndividualAddress::new(msdu.destination).is_none();
                    if group && returned == Some(msdu.source) {
                        continue;
                    }
                    let taken = all.len().saturating_sub(left.rest().len());
                    return Some((msdu, NextMsdu(u16::try_from(taken).ok()?)));
                }
            }
        }
    }

    /// Each of them, of `unit`.
    pub(crate) fn each<'u>(self, unit: &'u [u8]) -> impl Iterator<Item = MsduParts<'u>> {
        let mut next = NextMsdu::FIRST;
        core::iter::from_fn(move || {
            let (msdu, behind) = self.at(unit, next)?;
            next = behind;
            Some(msdu)
        })
    }

    /// The payload of the one that lies by itself.
    pub(crate) const fn alone(&self) -> Option<Span> {
        match self {
            Self::One { payload, .. } => Some(*payload),
            Self::Aggregate { .. } => None,
        }
    }
}

impl Span {
    /// Where it begins.
    pub(crate) const fn begins(self) -> u16 {
        self.at
    }

    /// How long it is.
    pub(crate) const fn length(self) -> u16 {
        self.length
    }
}

/// Which MSDU of a unit is read next ([`LentData::msdu`]): a value that the network keeps between
/// its turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NextMsdu(u16);

impl NextMsdu {
    /// The first.
    pub const FIRST: Self = Self(0);
    /// None: behind one that lies by itself.
    const BEHIND: Self = Self(u16::MAX);
}

/// A received unit on loan to the network of a peer: one MSDU, or an A-MSDU that the engine read
/// whole. It counts against the port's staging places until it is dropped, which brings it home; so
/// an A-MSDU holds one of them until its last MSDU is read.
#[derive(Debug)]
pub struct LentData<L, const PEERS: usize> {
    from: Peer<PEERS>,
    msdus: Msdus,
    unit: L,
}

impl<L: AsRef<[u8]>, const PEERS: usize> LentData<L, PEERS> {
    pub(crate) const fn new(from: Peer<PEERS>, msdus: Msdus, unit: L) -> Self {
        Self { from, msdus, unit }
    }

    /// Whom it is from.
    pub const fn peer(&self) -> Peer<PEERS> {
        self.from
    }

    /// The MSDU at `next`, and which is read behind it; `None` behind the last.
    ///
    /// A `next` is of one unit: with another's the answer is `None`, or octets that are no frame of
    /// anybody's.
    pub fn msdu(&self, next: NextMsdu) -> Option<(MsduParts<'_>, NextMsdu)> {
        self.msdus.at(self.unit.as_ref(), next)
    }

    /// Each MSDU, in the order of the unit.
    pub fn msdus(&self) -> impl Iterator<Item = MsduParts<'_>> {
        self.msdus.each(self.unit.as_ref())
    }

    /// The payload, when it is one MSDU, and the unit.
    pub(crate) const fn unit_mut(&mut self) -> (Option<Span>, &mut L) {
        (self.msdus.alone(), &mut self.unit)
    }

    /// The unit, and where its MSDUs lie.
    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (L, Msdus) {
        (self.unit, self.msdus)
    }

    /// The unit, to let go.
    pub(crate) fn into_unit(self) -> L {
        self.unit
    }
}

#[cfg(test)]
mod tests;
