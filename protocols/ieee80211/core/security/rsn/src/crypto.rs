//! Zeroizing RSN master/transient keys, PSK derivation and commitments.

use crate::AkmKeys;
use oer_portable_crypto_contracts_engine::{Aes128Key, engines::Engines};
use oer_portable_crypto_modes::hmac::HmacVerifyError;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::{
    eapol::KeyDataElements, element::ElementId, security::overriding::RsnVariant,
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::Akm;
use crate::sae::SaePassword;

mod pbkdf2;
pub use pbkdf2::{PmkDerivation, PmkProgress, RoundsATurn};

oer_portable_values_wire::bitfield! {
    /// The binding's length of the association security IEs: a 64-bit
    /// big-endian count of octets, as this crate's binding defines it.
    struct BindingLength[8] (big) {
        value, with_value: {u64} = 0..64;
    }
}

pub const PSK_PASSPHRASE_MIN_LEN: usize = 8;
pub const PSK_PASSPHRASE_MAX_LEN: usize = 63;
pub const PSK_SSID_MAX_LEN: usize = 32;
pub const PSK_PBKDF2_ITERATIONS: u32 = 4096;
pub const RSN_PTK_LEN: usize = 48;
pub const RSN_KCK_LEN: usize = 16;
pub const RSN_KEK_LEN: usize = 16;

const RSN_ASSOCIATION_SECURITY_BINDING_LABEL: &[u8] = b"open-esp-radio AP association security IEs";

/// A network's name, of 1 to 32 octets: what its secrets are derived for.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct NetworkName(heapless::Vec<u8, PSK_SSID_MAX_LEN, u8>);

impl NetworkName {
    /// `None` where it has no octet or more than the 32 of an SSID.
    pub fn new(ssid: &[u8]) -> Option<Self> {
        if ssid.is_empty() {
            return None;
        }
        heapless::Vec::from_slice(ssid).ok().map(Self)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A password that a pre-shared key is derived of too: one of 8 to 63 octets.
#[derive(Debug, Zeroize, ZeroizeOnDrop)]
pub struct Passphrase(SaePassword);

impl Passphrase {
    /// `None` where its length is none of the mapping's.
    ///
    /// SOURCE: IEEE Std 802.11-2024, J.4: a pass-phrase is of 8 to 63 characters.
    pub fn new(password: &[u8]) -> Option<Self> {
        if !(PSK_PASSPHRASE_MIN_LEN..=PSK_PASSPHRASE_MAX_LEN).contains(&password.len()) {
            return None;
        }
        SaePassword::new(password).map(Self)
    }

    /// The same as SAE's.
    pub const fn password(&self) -> &SaePassword {
        &self.0
    }
}

/// Canonical addresses and nonces used by the WPA2 PRF-384.
#[derive(Clone, Copy)]
pub struct PtkContext {
    pub authenticator_address: Eui48,
    pub supplicant_address: Eui48,
    pub authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
    pub supplicant_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
}

/// Pairwise master key. The bytes cannot be formatted and are cleared on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Pmk([u8; 32]);

/// PMK-authenticated commitment to the exact Association RSN IE plus RSNXE.
///
/// An authenticator stores this bounded value per peer instead of retaining a
/// second copy of the complete management-frame elements. It can later bind
/// Message 2 Key Data to the exact Association bytes without exposing the PMK
/// or expanding the fixed AP peer table by the IE capacity for every client.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct AssociationSecurityBinding([u8; 16]);

impl AssociationSecurityBinding {
    /// Whether Message 2's `key_data` carries the association's RSN element,
    /// RSNXE and RSN Selection element, each octet of them, and none that it had not. They may come in any order (IEEE Std 802.11-2024, 12.7.6.1).
    /// What else a station puts there
    /// is passed over, as whoever reads Key Data ignores what it does not understand
    /// (IEEE Std 802.11-2024, 12.7.2).
    ///
    /// # Errors
    ///
    /// The engine stopped: it is not known.
    pub fn matches<E: Engines>(
        &self,
        pmk: &Pmk,
        key_data: &[u8],
        engines: &mut E,
    ) -> Result<bool, E::Stop> {
        if KeyDataElements::new(key_data).any(|element| element.is_err()) {
            return Ok(false);
        }
        let length = security_ies(key_data).fold(0_u64, |octets, element| {
            octets.saturating_add(element.len() as u64)
        });
        let length = BindingLength::from_bytes([0; 8])
            .with_value(length)
            .to_bytes();
        let elements = bound(&length, security_ies(key_data));
        match crate::mac::sha1_is(&pmk.0, elements, &self.0, engines.hash()) {
            Ok(()) => Ok(true),
            Err(HmacVerifyError::InvalidCode) => Ok(false),
            Err(HmacVerifyError::Engine(stop)) => Err(stop),
        }
    }
}

/// Every RSN element of `key_data`, then every RSNXE and then every RSN Selection element, the order in which the association's
/// are bound ([`Pmk::bind_association_security_ies`]).
fn security_ies(key_data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let of = |wanted: ElementId| {
        KeyDataElements::new(key_data)
            .filter_map(Result::ok)
            .filter(move |element| {
                element
                    .first()
                    .is_some_and(|id| ElementId::new(*id) == wanted)
            })
    };
    let selection = KeyDataElements::new(key_data)
        .filter_map(Result::ok)
        .filter(|element| RsnVariant::is_selection(element));
    of(ElementId::RSN)
        .chain(of(ElementId::RSNX))
        .chain(selection)
}

impl Pmk {
    /// Import an already-derived 256-bit PSK.
    ///
    /// This avoids retaining a passphrase in applications which provision raw
    /// key material. The owned bytes receive the same zeroize-on-drop policy
    /// as a locally derived key.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A second owner of the same key, for a PMKSA cache that outlives the
    /// association which derived it.
    pub fn duplicate(&self) -> Self {
        Self(self.0)
    }

    /// Whether `other` is the same key, compared in constant time.
    pub fn is(&self, other: &Self) -> bool {
        self.0.ct_eq(&other.0).into()
    }

    /// Copy borrowed material straight into its zeroizing owner.
    pub(crate) const fn copy_from(bytes: &[u8; 32]) -> Self {
        Self(*bytes)
    }

    /// The key, for the suite's PRF expanding it.
    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Derive the pairwise transient key with the association's suite.
    ///
    /// # Errors
    ///
    /// The engine stopped: there is no key.
    pub fn derive_ptk<E: Engines>(
        &self,
        akm: Akm,
        context: PtkContext,
        engines: &mut E,
    ) -> Result<Ptk, E::Stop> {
        const {
            if !(RSN_PTK_LEN == core::mem::size_of::<[[u8; 16]; 3]>()
                && RSN_PTK_LEN == RSN_KCK_LEN + RSN_KEK_LEN + 16
                && core::mem::size_of::<[u8; 76]>()
                    == 2 * (Eui48::LEN + core::mem::size_of::<[u8; 32]>()))
            {
                panic!("PTK expansion geometry");
            }
        }
        let mut canonical = [0; 76];
        let (first_address, second_address) = ordered(
            context.authenticator_address.as_octets(),
            context.supplicant_address.as_octets(),
        );

        let (first_nonce, second_nonce) = ordered(
            context.authenticator_nonce.octets(),
            context.supplicant_nonce.octets(),
        );
        for (target, source) in canonical.iter_mut().zip(
            first_address
                .iter()
                .chain(second_address)
                .chain(first_nonce)
                .chain(second_nonce),
        ) {
            *target = *source;
        }
        // Split the expansion into the KCK, KEK and TK owners, then erase
        // the temporary expansion and canonical context before returning.
        let mut expanded = [[0; 16]; 3];
        let derived = akm.expand_ptk(self, &canonical, &mut expanded, engines);
        canonical.zeroize();
        derived?;
        let [kck, kek, temporal_key] = &expanded;
        let ptk = Ptk {
            akm,
            kck: Kck(Aes128Key::copy_from(kck)),
            kek: Kek(Aes128Key::copy_from(kek)),
            temporal_key: Ccmp128Key::new(temporal_key),
        };
        expanded.zeroize();
        Ok(ptk)
    }

    /// The commitment to an association's `association_security_ies`: its RSN element and,
    /// behind it, its RSNXE, if it has one.
    ///
    /// # Errors
    ///
    /// The engine stopped: there is none.
    pub fn bind_association_security_ies<E: Engines>(
        &self,
        association_security_ies: &[u8],
        engines: &mut E,
    ) -> Result<AssociationSecurityBinding, E::Stop> {
        // `usize` is at most 64 bits on every target: the widening is lossless.
        let length = association_security_ies.len() as u64;
        let length = BindingLength::from_bytes([0; 8])
            .with_value(length)
            .to_bytes();
        let mut binding = AssociationSecurityBinding([0; 16]);
        crate::mac::sha1(
            &self.0,
            bound(&length, core::iter::once(association_security_ies)),
            &mut binding.0,
            engines.hash(),
        )?;
        Ok(binding)
    }
}

/// What the commitment's code is of: the `length` in octets of the association's security elements,
/// and the elements.
fn bound<'e>(
    length: &'e [u8; 8],
    association_security_ies: impl Iterator<Item = &'e [u8]>,
) -> impl Iterator<Item = &'e [u8]> {
    [RSN_ASSOCIATION_SECURITY_BINDING_LABEL, length]
        .into_iter()
        .chain(association_security_ies)
}

/// Pairwise transient key material (KCK | KEK | TK) of one suite, cleared on
/// drop. The suite that derived it also selects its EAPOL-Key MIC.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Ptk {
    #[zeroize(skip)]
    akm: Akm,
    kck: Kck,
    kek: Kek,
    temporal_key: Ccmp128Key,
}

/// The EAPOL-Key confirmation key (KCK, IEEE Std 802.11-2024, 12.7.1.3):
/// the key of the EAPOL-Key MIC alone, an HMAC or AES-CMAC key by its
/// suite.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Kck(Aes128Key);

impl Kck {
    /// A KCK of the given octets, for a test.
    #[cfg(test)]
    pub(crate) const fn copy_from(bytes: &[u8; RSN_KCK_LEN]) -> Self {
        Self(Aes128Key::copy_from(bytes))
    }

    /// Lend the key's octets, for an HMAC suite and for a test.
    pub const fn as_bytes(&self) -> &[u8; RSN_KCK_LEN] {
        self.0.as_bytes()
    }

    /// Lend the key to an AES-128 engine, for an AES-CMAC suite.
    pub(crate) const fn aes_key(&self) -> &Aes128Key {
        &self.0
    }

    /// A second zeroizing owner of the same key.
    const fn second_owner(&self) -> Self {
        Self(Aes128Key::copy_from(self.0.as_bytes()))
    }
}

/// The EAPOL-Key encryption key (KEK, IEEE Std 802.11-2024, 12.7.1.3): the
/// key that wraps and unwraps the Key Data alone.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Kek(Aes128Key);

impl Kek {
    /// Lend the key's octets, for a test's key wrap.
    pub const fn as_bytes(&self) -> &[u8; RSN_KEK_LEN] {
        self.0.as_bytes()
    }

    /// Lend the key to an AES-128 engine, for a key wrap or unwrap.
    pub(crate) const fn aes_key(&self) -> &Aes128Key {
        &self.0
    }

    /// A second zeroizing owner of the same key.
    const fn second_owner(&self) -> Self {
        Self(Aes128Key::copy_from(self.0.as_bytes()))
    }
}

/// Connected-state EAPOL authentication authority derived from one PTK.
///
/// The temporal key goes to who installs it with the handshake's last message, never to this value.
/// Keeping the KCK in its own zeroizing owner lets the connected supplicant
/// authenticate retransmitted Message 3 without retaining a software copy of
/// the installed CCMP key.
#[derive(Zeroize, ZeroizeOnDrop)]
pub(crate) struct RsnKeyConfirmationKey {
    #[zeroize(skip)]
    akm: Akm,
    kck: Kck,
}

impl Ptk {
    pub const fn akm(&self) -> Akm {
        self.akm
    }

    pub const fn kck(&self) -> &Kck {
        &self.kck
    }
    pub const fn kek(&self) -> &Kek {
        &self.kek
    }
    /// The temporal key, lent for software CCMP.
    pub const fn temporal_key(&self) -> &Ccmp128Key {
        &self.temporal_key
    }

    /// A second owner of the temporal key, for its installation.
    pub const fn install_key(&self) -> Ccmp128Key {
        Ccmp128Key::new(self.temporal_key.as_bytes())
    }

    /// The connected state's KCK and KEK (the KEK retained only for an
    /// authenticated Group Message 1), without the installed temporal key,
    /// which goes with this value.
    pub(crate) const fn connected_keys(&self) -> (RsnKeyConfirmationKey, Kek) {
        (
            RsnKeyConfirmationKey {
                akm: self.akm,
                kck: self.kck.second_owner(),
            },
            self.kek.second_owner(),
        )
    }
}

impl RsnKeyConfirmationKey {
    pub(crate) const fn akm(&self) -> Akm {
        self.akm
    }

    pub(crate) const fn kck(&self) -> &Kck {
        &self.kck
    }
}

fn ordered<'a, const N: usize>(
    left: &'a [u8; N],
    right: &'a [u8; N],
) -> (&'a [u8; N], &'a [u8; N]) {
    if left <= right {
        (left, right)
    } else {
        (right, left)
    }
}

#[cfg(test)]
mod tests;
