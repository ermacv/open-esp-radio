//! Simultaneous Authentication of Equals (SAE) over group 19 (NIST P-256).
//!
//! WPA3-Personal authenticates both peers with a password and derives the PMK
//! from an elliptic-curve Diffie-Hellman exchange bound to it. Each peer sends
//! an SAE Commit (a scalar and an element) and an SAE Confirm (an HMAC over
//! both commits). The password element (PWE) comes either from the looping
//! hunting-and-pecking derivation or from the hash-to-element (H2E)
//! derivation through a password token (PT).
//!
//! The station follows the vendor supplicant: it offers only group 19, and it
//! uses H2E when the access point advertises it in its RSNXE, hunting and
//! pecking otherwise (`sae_pwe_h2e` defaults to both).
//!
//! SOURCE(esp32s31): ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/src/common/sae.c` and `dragonfly.c`,
//! `components/wpa_supplicant/esp_supplicant/src/esp_wpa3.c`; the pinned
//! `libnet80211.a[ieee80211_ioctl.o]::map_wifi_config_sae_pwe_to_supp`;
//! IEEE Std 802.11-2024 12.4 and Annex J.10.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::sae::{
    SAE_CONFIRM_LEN, SAE_ELEMENT_LEN, SAE_PRIME_LEN, SaeBodyError, SaeCommitValues, SaeConfirm,
    SaeGroup,
};
use oer_protocols_ieee80211_wire::security::{Pmkid, rsn::RSN_PMKID_LEN};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::Pmk;
use crate::kdf::kdf_sha256;
use crate::mac::sha256 as hmac_sha256;

pub mod anti_clogging;
pub mod computation;
mod numbers;
pub mod responder;
pub mod station;
pub mod token;
#[cfg(test)]
pub(crate) mod whole;

use oer_portable_crypto_contracts_engine::{curve, engines::Engines};

/// Octets of the KCK and of the PMK of group 19.
pub const SAE_KEY_LEN: usize = 32;

/// The minimum hunting-and-pecking iterations of an ECC group.
const MINIMUM_PWE_ITERATIONS: u8 = 40;
/// The vendor gives up hunting and pecking after this many iterations.
const MAXIMUM_PWE_ITERATIONS: u8 = 200;

/// Why the peer or the password ends an exchange.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeError {
    /// Hunting and pecking found no password element.
    NoPasswordElement,
    /// A commit message of another group.
    UnsupportedGroup(SaeGroup),
    /// A commit or confirm body of the wrong length.
    Malformed,
    /// A peer scalar outside 1 < scalar < r.
    InvalidScalar,
    /// A peer element not on the curve.
    InvalidElement,
    /// The peer sent the station's own Commit back.
    Reflection,
    /// The scalar or the element of the peer's Commit is the station's own, and the other is
    /// not.
    HalfReflected,
    /// The peer's element makes the shared secret the point at infinity.
    InfiniteSecret,
    /// The peer's confirm does not verify.
    ConfirmMismatch,
}

/// Why the body of a peer's frame was not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeUnread {
    Refused(SaeError),
    /// The hash engine stopped: neither peer's fault, and nothing is known of the body.
    EngineStopped,
}

impl From<SaeError> for SaeUnread {
    fn from(error: SaeError) -> Self {
        Self::Refused(error)
    }
}

/// What a peer's Commit has of our own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Likeness {
    /// Neither value: it is another's.
    Another,
    /// One of the two: nobody who chose both has it, so the exchange fails.
    Half,
    /// Both: it is our own, which came back.
    Same,
}

/// What `peer` has of `own`, the Commit that was sent (IEEE Std 802.11-2024, 12.4.5.4).
fn likeness(peer: &SaeCommitValues, own: &SaeCommitValues) -> Likeness {
    match (peer.scalar == own.scalar, peer.element == own.element) {
        (false, false) => Likeness::Another,
        (true, true) => Likeness::Same,
        (true, false) | (false, true) => Likeness::Half,
    }
}

impl From<SaeBodyError> for SaeError {
    fn from(error: SaeBodyError) -> Self {
        match error {
            SaeBodyError::Malformed => Self::Malformed,
            SaeBodyError::UnsupportedGroup(group) => Self::UnsupportedGroup(group),
        }
    }
}

/// The longest SAE password: the vendor station profile's password field
/// holds 63 octets.
pub const SAE_PASSWORD_MAX_LEN: usize = 63;

/// One SAE password, retained for the password element every attempt
/// derives and cleared on drop. It cannot be formatted.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaePassword {
    bytes: heapless::Vec<u8, SAE_PASSWORD_MAX_LEN, u8>,
}

impl SaePassword {
    /// A password of 1 to 63 octets.
    pub fn new(password: &[u8]) -> Option<Self> {
        if password.is_empty() || password.len() > SAE_PASSWORD_MAX_LEN {
            return None;
        }
        Some(Self {
            bytes: heapless::Vec::from_slice(password).ok()?,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// A second zeroizing owner of the same password.
    pub fn duplicate(&self) -> Self {
        Self {
            bytes: self.bytes.clone(),
        }
    }

    /// Whether `other` is the same password. Of two of one length every octet is compared, in constant time.
    pub fn is(&self, other: &Self) -> bool {
        self.as_bytes().ct_eq(other.as_bytes()).into()
    }
}

impl core::fmt::Debug for SaePassword {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaePassword(<redacted>)")
    }
}

/// The most octets of a password identifier. Its element holds 254 (IEEE Std 802.11-2024, 9.4.2.1); the bound is the
/// vendor's, whose station has a place of 32 for one.
///
/// SOURCE: ESP-IDF b30ad8bac20b2d768f14438f5ccce8fe98412223
/// `components/esp_wifi/include/esp_wifi_types_generic.h` (`SAE_H2E_IDENTIFIER_LEN`).
pub const SAE_PASSWORD_IDENTIFIER_MAX_LEN: usize = 32;

/// Why octets are no identifier of a password that a station can name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaePasswordIdentifierError {
    /// There is no octet: a password without an identifier has none.
    Empty,
    /// It has so many octets, more than [`SAE_PASSWORD_IDENTIFIER_MAX_LEN`].
    TooLong(usize),
}

/// The identifier of a password, by which an access point with several finds it (IEEE Std 802.11-2024,
/// 12.4.3): of 1 to 32 octets, UTF-8 by the profile UsernameCasePreserved of RFC 8265, which is the application's to apply.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaePasswordIdentifier(heapless::Vec<u8, SAE_PASSWORD_IDENTIFIER_MAX_LEN, u8>);

impl SaePasswordIdentifier {
    /// # Errors
    ///
    /// Why it is none.
    pub fn new(identifier: &[u8]) -> Result<Self, SaePasswordIdentifierError> {
        if identifier.is_empty() {
            return Err(SaePasswordIdentifierError::Empty);
        }
        heapless::Vec::from_slice(identifier)
            .map(Self)
            .map_err(|_| SaePasswordIdentifierError::TooLong(identifier.len()))
    }

    /// A second owner of the same identifier.
    pub fn duplicate(&self) -> Self {
        Self(self.0.clone())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// The larger address first, then the smaller.
fn max_min(first: Eui48, second: Eui48) -> [u8; 12] {
    const {
        if 12 != 2 * Eui48::LEN {
            panic!("SAE address context geometry");
        }
    }
    let (high, low) = if first > second {
        (first, second)
    } else {
        (second, first)
    };
    let mut addresses = [0; 12];
    for (target, source) in addresses
        .iter_mut()
        .zip(high.octets().iter().chain(low.as_octets()))
    {
        *target = *source;
    }
    addresses
}

/// The key confirmation key of SAE (IEEE Std 802.11-2024, 12.4.5.4): the
/// key of the Confirm field alone.
#[derive(Zeroize, ZeroizeOnDrop)]
struct SaeKck([u8; SAE_KEY_LEN]);

/// The salt of the keyseed, as the block HMAC takes it: 32 zeros and a block
/// of them are one key.
struct KeyseedSalt([u8; 64]);

impl KeyseedSalt {
    /// The salt of an exchange in which one peer names the groups that were
    /// rejected before this one, the octets of its Rejected Groups element.
    /// With none, and under hunting and pecking, which names none, zeros.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.4.5.4 (the salt is the concatenation
    /// of the rejected groups lists, or zeros without them); ESP-IDF
    /// `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
    /// `components/wpa_supplicant/src/common/sae.c` (`sae_derive_keys`).
    ///
    /// # Errors
    ///
    /// The engine stopped as a list longer than a block was hashed.
    fn of_rejected<E: Engines>(groups: &[u8], engines: &mut E) -> Result<Self, E::Stop> {
        crate::mac::sha256_key(groups, engines.hash()).map(Self)
    }

    const fn duplicate(&self) -> Self {
        Self(self.0)
    }
}

/// The keys an accepted commit exchange derives.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaeKeys {
    kck: SaeKck,
    pmk: Pmk,
    #[zeroize(skip)]
    own: SaeCommitValues,
    #[zeroize(skip)]
    peer: SaeCommitValues,
}

impl SaeKeys {
    /// The keys of the shared secret `k`, an x coordinate. `salt` is the
    /// keyseed's: zeros, or the groups a peer rejected under H2E.
    fn derive<E: Engines>(
        salt: &KeyseedSalt,
        k: &[u8; SAE_PRIME_LEN],
        (own_scalar, peer_scalar): (&curve::Scalar, &curve::Scalar),
        (own, peer): (SaeCommitValues, SaeCommitValues),
        engines: &mut E,
    ) -> Result<Self, E::Stop> {
        let mut keyseed = hmac_sha256(&salt.0, &[k], engines.hash())?;
        let context = own_scalar.sum(peer_scalar);
        const {
            if !(2 * SAE_KEY_LEN == 64 && RSN_PMKID_LEN <= SAE_PRIME_LEN) {
                panic!("SAE derived key geometry");
            }
        }
        let mut keys = [[0_u8; SAE_KEY_LEN]; 2];
        let expanded = kdf_sha256(
            &keyseed,
            b"SAE KCK and PMK",
            &context,
            &mut keys,
            engines.hash(),
        );
        keyseed.zeroize();
        expanded?;
        let [kck, pmk] = &keys;
        let derived = Self {
            kck: SaeKck(*kck),
            pmk: Pmk::copy_from(pmk),
            own,
            peer,
        };
        keys.zeroize();
        Ok(derived)
    }

    #[cfg(test)]
    pub(crate) const fn kck(&self) -> &[u8; SAE_KEY_LEN] {
        &self.kck.0
    }
    pub const fn pmk(&self) -> &Pmk {
        &self.pmk
    }
    /// The first octets of the sum of both scalars, which lie here in the Commits.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.4.5.4.
    pub fn pmkid(&self) -> Pmkid {
        let [low @ .., _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _] =
            curve::sum_of_numbers(&self.own.scalar, &self.peer.scalar);
        Pmkid::from_octets(low)
    }

    fn confirm<E: Engines>(
        &self,
        send_confirm: u16,
        first: &SaeCommitValues,
        second: &SaeCommitValues,
        engines: &mut E,
    ) -> Result<[u8; 32], E::Stop> {
        hmac_sha256(
            &self.kck.0,
            &[
                &oer_protocols_ieee80211_wire::sae::SaeField::of(send_confirm).to_bytes(),
                &first.scalar,
                &first.element,
                &second.scalar,
                &second.element,
            ],
            engines.hash(),
        )
    }

    /// This station's confirm body.
    ///
    /// # Errors
    ///
    /// The engine stopped: there is none.
    pub fn own_confirm<E: Engines>(
        &self,
        send_confirm: u16,
        engines: &mut E,
    ) -> Result<[u8; SAE_CONFIRM_LEN], E::Stop> {
        Ok(SaeConfirm {
            send_confirm,
            confirm: &self.confirm(send_confirm, &self.own, &self.peer, engines)?,
        }
        .encode())
    }

    /// Verify the peer's confirm body and return its send-confirm.
    ///
    /// # Errors
    ///
    /// It is none, or does not verify, or the engine stopped and it is not known.
    pub fn verify_peer_confirm<E: Engines>(
        &self,
        body: &[u8],
        engines: &mut E,
    ) -> Result<u16, SaeUnread> {
        let SaeConfirm {
            send_confirm,
            confirm,
        } = SaeConfirm::parse(body).map_err(SaeError::from)?;
        let expected = self
            .confirm(send_confirm, &self.peer, &self.own, engines)
            .map_err(|_| SaeUnread::EngineStopped)?;
        if bool::from(expected.ct_eq(confirm)) {
            Ok(send_confirm)
        } else {
            Err(SaeError::ConfirmMismatch.into())
        }
    }
}

#[cfg(test)]
mod tests;

impl core::fmt::Debug for SaeKeys {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaeKeys(<redacted>)")
    }
}
