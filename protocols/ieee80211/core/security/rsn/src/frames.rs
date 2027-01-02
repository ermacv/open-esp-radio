//! Fixed WPA2-CCMP EAPOL frame construction and GTK key-data parsing.

use oer_protocols_ieee80211_wire::eapol::{KdeDataType, KeyInformation};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{Akm, Kck, RSN_MIC_LEN};

pub const RSN_ASSOC_SECURITY_IES_CAPACITY: usize = 128;
pub const RSN_GTK_LEN: usize = 16;
/// BIP-CMAC-128 key length.
pub const RSN_IGTK_LEN: usize = 16;
/// IGTK packet number length.
pub const RSN_IPN_LEN: usize = 6;
pub const RSN_PLAIN_KEY_DATA_CAPACITY: usize = 128;
#[cfg(any(test, feature = "test-support"))]
pub const RSN_TX_EAPOL_CAPACITY: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnFrameError {
    CapacityExceeded,
    InvalidRsnIe,
    InvalidRsnxe,
    InvalidKeyId,
    MalformedKeyData,
    UnsupportedKeyData,
    DuplicateRsnIe,
    DuplicateRsnxe,
    DuplicateGtk,
    DuplicateIgtk,
    DuplicateBigtk,
    MissingRsnIe,
    MissingRsnxe,
    UnexpectedRsnxe,
    MissingGtk,
    /// Management frame protection is negotiated but no IGTK KDE came.
    MissingIgtk,
    /// An IGTK KDE came although management frame protection is not
    /// negotiated.
    UnexpectedIgtk,
    RsnIeMismatch,
    RsnxeMismatch,
    /// An element that overrides the RSN element or the RSNXE came, and the beacon had none.
    UnexpectedOverride,
    /// The elements of an access point with RSN overriding are not those of its beacon.
    OverriddenMismatch,
    /// The network's name was agreed on for Message 3, which has none.
    MissingName,
    DuplicateName,
    /// It is another network's than the station asked for.
    NameMismatch,
}

mod key_data;
mod security_ies;
mod transmit;
#[cfg(any(test, feature = "test-support"))]
mod tx_frame;

pub(crate) use key_data::is_named;
pub use key_data::{
    Igtk, KeyDataUnread, RsnBigtk, RsnGroupKeys, RsnGtk, RsnIgtk, RsnIntegrityKey, RsnPlainKeyData,
    parse_group_gtk_key_data, parse_gtk_key_data,
};
pub use security_ies::OwnedAssociationSecurityIes;
pub use transmit::{RsnSigned, RsnUnwritten, SecureBit};
pub(crate) use transmit::{group_message1, group_message2, message1, message2, message3, message4};
#[cfg(any(test, feature = "test-support"))]
pub use tx_frame::RsnTxFrame;

#[cfg(test)]
pub(crate) mod captured_m3;
#[cfg(test)]
mod tests;
