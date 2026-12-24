//! The keys that a handshake agreed: whose each is, its kind and its material, which is zeroed
//! as it is dropped. Where a key lies in the hardware is the port's.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;

use crate::{Ptk, RsnInterface, frames::RsnGtk};
use oer_protocols_ieee80211_wire::eapol::GtkTx;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnKeyKind {
    Pairwise,
    /// A group key and its GTK KDE's Tx bit.
    Group {
        key_id: GroupKeyId,
        tx: GtkTx,
    },
}

/// One key installation request with all key material owned by the request.
pub struct RsnKeyInstall {
    interface: RsnInterface,
    peer: Eui48,
    kind: RsnKeyKind,
    receive_sequence: [u8; 8],
    key: Ccmp128Key,
}

impl RsnKeyInstall {
    pub fn pairwise(
        interface: RsnInterface,
        peer: Eui48,
        receive_sequence: [u8; 8],
        ptk: &Ptk,
    ) -> Self {
        Self {
            interface,
            peer,
            kind: RsnKeyKind::Pairwise,
            receive_sequence,
            key: ptk.install_key(),
        }
    }

    pub fn group(interface: RsnInterface, gtk: &RsnGtk, receive_sequence: [u8; 8]) -> Self {
        Self {
            interface,
            peer: Eui48::BROADCAST,
            kind: RsnKeyKind::Group {
                key_id: gtk.key_id(),
                tx: gtk.tx(),
            },
            receive_sequence,
            key: gtk.install_key(),
        }
    }

    pub const fn interface(&self) -> RsnInterface {
        self.interface
    }

    pub const fn peer(&self) -> Eui48 {
        self.peer
    }

    pub const fn kind(&self) -> RsnKeyKind {
        self.kind
    }

    pub const fn receive_sequence(&self) -> &[u8; 8] {
        &self.receive_sequence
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
