//! The link's transmit numbers: its sequence spaces. The data plane draws a
//! data MPDU's from them, and the link's holder a station frame's. The
//! packet numbers a protected MPDU draws are the pairwise key's, and lie in its
//! place.

use oer_protocols_ieee80211_core_upper_mac::ccmp::{
    CcmpPacketNumberStep, CcmpTxPacketNumber, CcmpTxPacketNumberError,
};
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber};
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
    /// The numbers of the key installed as `serial`, `step` apart: it protected nothing yet.
    pub const fn of_new_key(serial: KeySerial, step: CcmpPacketNumberStep) -> Self {
        Self {
            serial,
            packets: CcmpTxPacketNumber::of_new_key(step),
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

/// The space a station frame's Sequence Number comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkSpace {
    /// The station's own space: its management frames, its non-QoS data
    /// and EAPOL, and every data MPDU of a non-QoS BSS.
    Station,
    /// A TID's space of a QoS BSS, which the data of that TID shares.
    Tid(WmmUserPriority),
}

/// The link's transmit numbers: the station's own sequence space and each
/// TID's space on a QoS BSS. The pairwise key whose packet numbers a
/// protected MPDU draws is not here: it lives with the port's key it
/// belongs to.
pub struct TxNumbers {
    station: SequenceCounter,
    tids: Option<[SequenceCounter; 8]>,
}

impl TxNumbers {
    pub const fn new(station: SequenceCounter, tids: Option<[SequenceCounter; 8]>) -> Self {
        Self { station, tids }
    }

    /// `tid`'s counter goes back to `next`: the numbers after it named no
    /// frame that was transmitted.
    pub(crate) fn rewind(&mut self, tid: WmmUserPriority, next: SequenceNumber) {
        *self.counter(tid) = SequenceCounter::new(next);
    }

    /// Whether the link is a QoS BSS's: a sequence space per TID.
    pub const fn qos(&self) -> bool {
        self.tids.is_some()
    }

    /// The next Sequence Number of data of `tid`: its TID's on a QoS BSS,
    /// the station's own otherwise.
    pub fn next(&self, tid: WmmUserPriority) -> SequenceNumber {
        match &self.tids {
            Some(tids) => tid.select(tids).peek(),
            None => self.station.peek(),
        }
    }

    /// The counter data of `tid` takes its numbers from.
    pub(crate) fn counter(&mut self, tid: WmmUserPriority) -> &mut SequenceCounter {
        match &mut self.tids {
            Some(tids) => tid.select_mut(tids),
            None => &mut self.station,
        }
    }

    /// Take the next number of the link's own space: a management frame's.
    pub(crate) fn station(&mut self) -> SequenceNumber {
        self.station.take()
    }

    /// Take the next Sequence Number of `space`; `None` for a TID of a
    /// non-QoS BSS.
    pub fn take(&mut self, space: LinkSpace) -> Option<SequenceNumber> {
        match (space, &mut self.tids) {
            (LinkSpace::Station, _) => Some(self.station.take()),
            (LinkSpace::Tid(tid), Some(tids)) => Some(tid.select_mut(tids).take()),
            (LinkSpace::Tid(_), None) => None,
        }
    }

    /// The numbers' state, for the engine's search: each space's next.
    #[cfg(test)]
    pub(crate) fn state_key(&self) -> [u16; 9] {
        let mut next = [self.station.peek().get(); 9];
        if let Some(tids) = &self.tids {
            for (slot, tid) in next.iter_mut().skip(1).zip(tids) {
                *slot = tid.peek().get();
            }
        }
        next
    }

    /// The link's sequence spaces, taken apart.
    pub fn into_parts(self) -> (SequenceCounter, Option<[SequenceCounter; 8]>) {
        (self.station, self.tids)
    }
}
