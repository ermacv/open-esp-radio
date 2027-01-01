//! Transmit numbers: a link's sequence spaces, and a key's packet numbers, which lie in the
//! key's place.

use oer_protocols_ieee80211_core_upper_mac::ccmp::{CcmpTxPacketNumber, CcmpTxPacketNumberError};
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// Which installation of a place's key it is: each is given the next, and the record of a
/// frame carries the one whose packet number it has, so that a frame of a key that was
/// replaced is told from those of the key installed. It wraps: two installations 256 apart are
/// one, and a frame that waited through an installation was given a number of it, or is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeySerial(u8);

impl KeySerial {
    /// The serial before the first installation of a place.
    pub const BEFORE_ANY: Self = Self(0);

    /// The serial of the next installation.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// The transmit side of an installed key: which installation it is, and its packet numbers,
/// which begin and end with it.
pub struct KeyNumbers {
    serial: KeySerial,
    packets: CcmpTxPacketNumber,
}

/// A packet number that a frame drew.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Drawn {
    /// The CCMP header that carries it.
    pub(crate) ccmp: CcmpHeader,
    /// Whose it is.
    pub(crate) under: KeySerial,
}

impl KeyNumbers {
    /// The numbers of the key installed as `serial`: it protected nothing yet.
    pub const fn of_new_key(serial: KeySerial) -> Self {
        Self {
            serial,
            packets: CcmpTxPacketNumber::of_new_key(),
        }
    }

    /// Which installation it is.
    pub const fn serial(&self) -> KeySerial {
        self.serial
    }

    /// The last number drawn; zero before the first.
    pub(crate) const fn last(&self) -> CcmpPacketNumber {
        self.packets.last()
    }

    /// Draw the next number, for a frame whose key ID is `key_id`.
    ///
    /// # Errors
    ///
    /// The key's numbers are used up.
    pub(crate) fn draw(&mut self, key_id: CcmpKeyId) -> Result<Drawn, CcmpTxPacketNumberError> {
        let number = self.packets.allocate()?;
        Ok(Drawn {
            ccmp: CcmpHeader::new(number, key_id),
            under: self.serial,
        })
    }

    /// Every number is spent, for a test of what goes then.
    #[cfg(test)]
    pub(crate) const fn exhaust(&mut self) {
        self.packets.exhaust();
    }
}

/// Where the data of a link takes its Sequence Numbers from (IEEE Std 802.11-2024, 10.3.2.14.2).
/// The interface's own space ([`SequenceCounter`] of the plane) numbers all that is not QoS Data
/// to one receiver.
pub(crate) enum LinkNumbers {
    /// The interface's own space: the link has no QoS.
    Interface,
    /// A space a TID of the link.
    Tids(TidNumbers),
}

/// The spaces of a link that numbers each TID, and the TID of it that is held for its number: a link of one
/// space has none to hold.
pub(crate) struct TidNumbers {
    spaces: [SequenceCounter; 8],
    pub(crate) hold: Hold,
}

impl TidNumbers {
    /// The next number of `tid`.
    #[optimize(speed)] pub(crate) fn next(&self, tid: WmmUserPriority) -> SequenceNumber {
        tid.select(&self.spaces).peek()
    }
}

/// Whether a TID's intake is held for a number the controller names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hold {
    Nothing,
    /// The TID was named: its number is named once the port's places hold
    /// nothing of it, so nothing of it is below the number.
    Draining(WmmUserPriority),
    /// Its number is named: it waits for the agreement's start on it, or
    /// for the controller's release.
    Named(WmmUserPriority, SequenceNumber),
}

impl Hold {
    /// The TID whose intake waits.
    #[optimize(speed)] pub(crate) const fn tid(self) -> Option<WmmUserPriority> {
        match self {
            Self::Nothing => None,
            Self::Draining(tid) | Self::Named(tid, _) => Some(tid),
        }
    }
}

impl LinkNumbers {
    /// Of a link whose peer is of `qos`, each TID's space from `first`.
    pub(crate) const fn new(qos: PeerQos, first: SequenceNumber) -> Self {
        match qos {
            PeerQos::Qos => Self::Tids(TidNumbers {
                spaces: [SequenceCounter::new(first); 8],
                hold: Hold::Nothing,
            }),
            PeerQos::NonQos => Self::Interface,
        }
    }

    /// The next number of `tid`'s space, when the link has one.
    pub(crate) fn next(&self, tid: WmmUserPriority) -> Option<SequenceNumber> {
        self.tids().map(|tids| tids.next(tid))
    }

    /// The spaces of the TIDs, when the link has them.
    pub(crate) const fn tids(&self) -> Option<&TidNumbers> {
        match self {
            Self::Tids(tids) => Some(tids),
            Self::Interface => None,
        }
    }

    /// The same, lent.
    pub(crate) const fn tids_mut(&mut self) -> Option<&mut TidNumbers> {
        match self {
            Self::Tids(tids) => Some(tids),
            Self::Interface => None,
        }
    }

    /// The hold of the link's TID.
    #[optimize(speed)] pub(crate) const fn hold(&self) -> Hold {
        match self {
            Self::Tids(tids) => tids.hold,
            Self::Interface => Hold::Nothing,
        }
    }

    /// The hold ends: what waited goes on.
    pub(crate) const fn unhold(&mut self) {
        if let Self::Tids(tids) = self {
            tids.hold = Hold::Nothing;
        }
    }

    /// The counter that data of `tid` takes its numbers from: its TID's, or the interface's
    /// `own`.
    #[optimize(speed)] pub(crate) fn counter<'a>(
        &'a mut self,
        tid: WmmUserPriority,
        own: &'a mut SequenceCounter,
    ) -> &'a mut SequenceCounter {
        match self {
            Self::Tids(tids) => tid.select_mut(&mut tids.spaces),
            Self::Interface => own,
        }
    }

    /// Each TID's next number and the hold, for the engine's search.
    #[cfg(test)]
    pub(crate) fn state_key(&self) -> Option<([u16; 8], Hold)> {
        match self {
            Self::Tids(tids) => Some((tids.spaces.map(|tid| tid.peek().get()), tids.hold)),
            Self::Interface => None,
        }
    }
}
