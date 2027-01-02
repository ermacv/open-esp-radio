//! The EAPOL-Key messages that are sent: what each says, and its octets and its MIC in the place
//! that it goes from.

use super::{Akm, Kck, KeyInformation, RSN_GTK_LEN, RSN_MIC_LEN};
use crate::AkmKeys;
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_protocols_ieee80211_wire::eapol::{
    EapolEncodeError, EapolKeyFields, EapolKeyFixedFields, EapolLength, EapolProtocolVersion,
    Nonce, ReplayCounter, set_key_mic,
};

/// The Key Length field these EAPOL-Key frames carry: `RSN_GTK_LEN`
/// octets (IEEE Std 802.11-2024, 12.7.2).
const GTK_KEY_LENGTH: EapolLength = EapolLength::of(16);
const _: () = {
    if GTK_KEY_LENGTH.value() as usize != RSN_GTK_LEN {
        panic!("the Key Length field names the GTK's length");
    }
};

/// The Protocol Version of an access point's frames: the vendor's.
///
/// DEPARTURE: IEEE Std 802.1X-2020, 11.3.1, has a sender write 3. Both roles write
/// what the vendor's do, which are hostapd's and wpa_supplicant's defaults too: they
/// know of peers that drop a frame of a newer version. A receiver of any version
/// reads both (11.5). The owner's word, 2026-12-26.
/// SOURCE: ESP-IDF v6.1, components/wpa_supplicant,
/// src/common/eapol_common.h:28 (`EAPOL_VERSION`), written by
/// src/ap/wpa_auth.c:1247 from esp_supplicant/src/esp_hostap.c:164.
const ACCESS_POINT_VERSION: EapolProtocolVersion = EapolProtocolVersion::V2004;
/// The Protocol Version of a station's frames: the vendor's, a departure as
/// [`ACCESS_POINT_VERSION`] is.
///
/// SOURCE: ESP-IDF v6.1, components/wpa_supplicant,
/// src/rsn_supp/wpa_i.h:15 (`DEFAULT_EAPOL_VERSION`), written by
/// esp_supplicant/src/esp_wpas_glue.c:35.
const STATION_VERSION: EapolProtocolVersion = EapolProtocolVersion::V2001;

/// The Secure bit of a Message 2: its Message 1's.
///
/// SOURCE: IEEE Std 802.11-2024, 12.7.6.3 (Message 2 repeats Message 1's) and
/// 12.7.2, field b), 7) (it is set once the first key exchange is complete, so
/// an authenticator that renews a key may set it in Message 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecureBit {
    Clear,
    Set,
}

impl SecureBit {
    /// The bit of `information`.
    pub const fn of(information: KeyInformation) -> Self {
        if information.secure() {
            Self::Set
        } else {
            Self::Clear
        }
    }
}

/// A Message 1. An SAE association's names its PMK by the PMKID KDE `key_data`.
pub(crate) fn message1(
    akm: Akm,
    replay_counter: ReplayCounter,
    authenticator_nonce: Nonce,
    key_data: &[u8],
) -> EapolKeyFields<'_> {
    EapolKeyFields {
        fixed: EapolKeyFixedFields {
            protocol_version: ACCESS_POINT_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_pairwise(true)
                .with_ack(true),
            key_length: GTK_KEY_LENGTH,
            replay_counter,
            nonce: authenticator_nonce,
            key_rsc: [0; 8],
        },
        key_data,
    }
}

/// A Message 2 that repeats the association's `security_ies`.
pub(crate) fn message2(
    akm: Akm,
    replay_counter: ReplayCounter,
    supplicant_nonce: Nonce,
    secure: SecureBit,
    security_ies: &[u8],
) -> EapolKeyFields<'_> {
    EapolKeyFields {
        fixed: EapolKeyFixedFields {
            protocol_version: STATION_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_pairwise(true)
                .with_mic(true)
                .with_secure(secure == SecureBit::Set),
            key_length: EapolLength::ZERO,
            replay_counter,
            nonce: supplicant_nonce,
            key_rsc: [0; 8],
        },
        key_data: security_ies,
    }
}

/// A Message 3 with the wrapped `key_data`.
pub(crate) fn message3(
    akm: Akm,
    replay_counter: ReplayCounter,
    authenticator_nonce: Nonce,
    key_rsc: [u8; 8],
    key_data: &[u8],
) -> EapolKeyFields<'_> {
    EapolKeyFields {
        fixed: EapolKeyFixedFields {
            protocol_version: ACCESS_POINT_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_pairwise(true)
                .with_install(true)
                .with_ack(true)
                .with_mic(true)
                .with_secure(true)
                .with_encrypted_key_data(true),
            key_length: GTK_KEY_LENGTH,
            replay_counter,
            nonce: authenticator_nonce,
            key_rsc,
        },
        key_data,
    }
}

/// A Message 4.
pub(crate) fn message4(akm: Akm, replay_counter: ReplayCounter) -> EapolKeyFields<'static> {
    let mut message = group_message2(akm, replay_counter);
    message.fixed.key_information = message.fixed.key_information.with_pairwise(true);
    message
}

/// A Group Message 1 with the wrapped `key_data` (IEEE Std 802.11-2024, 12.7.7.2).
pub(crate) fn group_message1(
    akm: Akm,
    replay_counter: ReplayCounter,
    key_rsc: [u8; 8],
    key_data: &[u8],
) -> EapolKeyFields<'_> {
    EapolKeyFields {
        fixed: EapolKeyFixedFields {
            protocol_version: ACCESS_POINT_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_ack(true)
                .with_mic(true)
                .with_secure(true)
                .with_encrypted_key_data(true),
            key_length: EapolLength::ZERO,
            replay_counter,
            nonce: Nonce::ZERO,
            key_rsc,
        },
        key_data,
    }
}

/// A Group Message 2.
pub(crate) fn group_message2(akm: Akm, replay_counter: ReplayCounter) -> EapolKeyFields<'static> {
    EapolKeyFields {
        fixed: EapolKeyFixedFields {
            protocol_version: STATION_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_mic(true)
                .with_secure(true),
            key_length: EapolLength::ZERO,
            replay_counter,
            nonce: Nonce::ZERO,
            key_rsc: [0; 8],
        },
        key_data: &[],
    }
}

/// Why a message was not written; what the place holds then is no message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnUnwritten<S> {
    /// The place has no room for it, or its key data fits no message.
    Encode(EapolEncodeError),
    /// The engine of its MIC stopped.
    Engine(S),
}

impl<S> From<EapolEncodeError> for RsnUnwritten<S> {
    fn from(error: EapolEncodeError) -> Self {
        Self::Encode(error)
    }
}

/// A message that is signed as it is written: what it says, and the key that signs it, which stays
/// where it is.
pub struct RsnSigned<'k> {
    pub(crate) fields: EapolKeyFields<'k>,
    pub(crate) akm: Akm,
    pub(crate) kck: &'k Kck,
}

impl RsnSigned<'_> {
    /// Write the message into the front of `place` and sign it there, on the engine of its
    /// suite: the message.
    ///
    /// # Errors
    ///
    /// The place has no room for it, or the engine refused.
    pub fn write<'p, E: Engines>(
        &self,
        place: &'p mut [u8],
        engines: &mut E,
    ) -> Result<&'p mut [u8], RsnUnwritten<E::Stop>> {
        let packet = self.fields.encode(place)?;
        sign(packet, self.akm, self.kck, engines).map_err(RsnUnwritten::Engine)?;
        Ok(packet)
    }
}

/// Sign `packet`, whose Key MIC is zero, under `kck` of the suite `akm`.
pub(super) fn sign<E: Engines>(
    packet: &mut [u8],
    akm: Akm,
    kck: &Kck,
    engines: &mut E,
) -> Result<(), E::Stop> {
    let mic: [u8; RSN_MIC_LEN] = akm.mic(kck, engines, [&*packet])?;
    set_key_mic(packet, &mic);
    Ok(())
}

#[cfg(test)]
mod tests;
