//! The keys that a handshake agreed: whose each is, its kind and its material, which is zeroed
//! as it is dropped. Where a key lies in the hardware is the port's.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, CcmpReceiveSequenceError, GroupKeyId};

use crate::{Ptk, frames::RsnGtk};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnKeyKind {
    Pairwise,
    /// The group key of this ID.
    Group(GroupKeyId),
}

/// The packet number that a Key RSC says, or that it says none.
pub type KeyRsc = Result<CcmpPacketNumber, CcmpReceiveSequenceError>;

/// One key installation request with all key material owned by the request.
pub struct RsnKeyInstall {
    peer: Eui48,
    kind: RsnKeyKind,
    received: KeyRsc,
    key: Ccmp128Key,
}

impl RsnKeyInstall {
    /// The pairwise key of `ptk`, under which nothing was received.
    pub fn pairwise(peer: Eui48, ptk: &Ptk) -> Self {
        Self {
            peer,
            kind: RsnKeyKind::Pairwise,
            received: Ok(CcmpPacketNumber::ZERO),
            key: ptk.install_key(),
        }
    }

    /// The group key `gtk`, whose message says the Key RSC `received`.
    pub fn group(gtk: &RsnGtk, received: KeyRsc) -> Self {
        Self {
            peer: Eui48::BROADCAST,
            kind: RsnKeyKind::Group(gtk.key_id()),
            received,
            key: gtk.install_key(),
        }
    }

    pub const fn peer(&self) -> Eui48 {
        self.peer
    }

    pub const fn kind(&self) -> RsnKeyKind {
        self.kind
    }

    /// Above which packet number frames are received under it.
    pub const fn received(&self) -> KeyRsc {
        self.received
    }

    pub const fn key(&self) -> &Ccmp128Key {
        &self.key
    }

    /// Move installation material into the port after its metadata has been
    /// checked. No array is extracted or copied at the RSN/lower-MAC boundary.
    pub fn into_key(self) -> Ccmp128Key {
        self.key
    }
}
