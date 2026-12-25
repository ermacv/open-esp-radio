#![no_std]
use oer_portable_crypto_contracts_engine::{
    Aes128Key,
    curve::{FieldElement, Scalar},
};
use oer_protocols_host_link_line::LineValue;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{
    Kck, Kek, Pmk, PmkDerivation, Ptk,
    frames::{Igtk, RsnGtk, RsnIgtk, RsnPlainKeyData},
    sae::{SaeKeys, SaePassword, anti_clogging::SaeTokenKey},
};
use oer_protocols_network_core::Secret;

fn value<T: LineValue>() {}

pub fn values() {
    value::<u32>();
    #[cfg(ui_reject)]
    value::<Aes128Key>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Scalar>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<FieldElement>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Ccmp128Key>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Pmk>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<PmkDerivation>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Ptk>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Kck>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Kek>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<RsnGtk>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Igtk>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<RsnIgtk>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<RsnPlainKeyData>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<SaePassword>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<SaeKeys>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<SaeTokenKey>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<Secret>(); // ui-error: E0277
    // A secret's octets, taken out of its type, are no value either.
    #[cfg(ui_reject)]
    value::<[u8; 16]>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<&[u8]>(); // ui-error: E0277
    #[cfg(ui_reject)]
    value::<&str>(); // ui-error: E0277
}
