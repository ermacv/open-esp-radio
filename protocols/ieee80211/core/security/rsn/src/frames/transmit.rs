//! Bounded EAPOL transmission and typed handshake action encoding.

use super::{
    Akm, EapolKeyFrame, Kck, KeyInformation, OwnedAssociationSecurityIes, OwnedRsnIe, Ptk,
    RSN_GTK_LEN, RSN_MIC_LEN, RSN_TX_EAPOL_CAPACITY, RsnFrameError, RsnInterface,
    RsnKeyConfirmationKey,
};
use crate::{AkmKeys, authenticator::RsnApSuite};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::eapol::{
    EapolEncodeError, EapolKeyBuffer, EapolKeyFields, EapolKeyFixedFields, EapolProtocolVersion,
    PMKID_KDE_LEN, pmkid_kde,
};

/// The Key Length field these EAPOL-Key frames carry: `RSN_GTK_LEN`
/// octets (IEEE Std 802.11-2020, 12.7.2).
const GTK_KEY_LENGTH: u16 = 16;
const _: () = {
    if GTK_KEY_LENGTH as usize != RSN_GTK_LEN {
        panic!("the Key Length field names the GTK's length");
    }
};

/// The Protocol Version of an access point's frames: the vendor's.
///
/// A departure from IEEE Std 802.1X-2020, 11.3.1, which has a sender write 3.
/// A receiver of any version reads both (11.5).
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
/// SOURCE: IEEE Std 802.11-2020, 12.7.6.3 (Message 2 repeats Message 1's) and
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RsnTxFrame<const N: usize = RSN_TX_EAPOL_CAPACITY> {
    interface: RsnInterface,
    peer: Eui48,
    packet: EapolKeyBuffer<N>,
}

impl<const N: usize> RsnTxFrame<N> {
    pub fn message1(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
    ) -> Result<Self, RsnFrameError> {
        Self::build(
            RsnInterface::AccessPoint,
            peer,
            ACCESS_POINT_VERSION,
            KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_pairwise(true)
                .with_ack(true),
            GTK_KEY_LENGTH,
            replay_counter,
            authenticator_nonce,
            [0; 8],
            &[],
        )
    }

    /// Message 1 of a nonce the caller proved nonzero. An SAE association's
    /// names its PMK by the PMKID KDE. It cannot refuse: its room in `N` is
    /// checked when `N` is chosen.
    pub(crate) fn authenticator_message1(
        suite: RsnApSuite,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
    ) -> Self {
        let fields = EapolKeyFixedFields {
            protocol_version: ACCESS_POINT_VERSION,
            key_information: KeyInformation::EMPTY
                .with_descriptor_version(suite.akm().key_descriptor_version())
                .with_pairwise(true)
                .with_ack(true),
            key_length: GTK_KEY_LENGTH,
            replay_counter,
            nonce: authenticator_nonce,
            key_rsc: [0; 8],
        };
        Self {
            interface: RsnInterface::AccessPoint,
            peer,
            packet: match suite {
                RsnApSuite::Psk => EapolKeyBuffer::encode_without_key_data(&fields),
                // SOURCE: ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
                // `components/wpa_supplicant/src/ap/wpa_auth.c`
                // (`SM_STATE(WPA_PTK, PTKSTART)`: the PMKID KDE of an SAE
                // association, and none of a PSK's).
                RsnApSuite::Sae(pmkid) => EapolKeyBuffer::encode_with_bounded_key_data(
                    &fields,
                    &pmkid_kde(&pmkid),
                    Length::constant::<PMKID_KDE_LEN>(),
                ),
            },
        }
    }

    pub fn message2<const R: usize>(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        supplicant_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
        rsn_ie: &OwnedRsnIe<R>,
    ) -> Result<Self, RsnFrameError> {
        let security_ies = OwnedAssociationSecurityIes::<R>::try_copy(rsn_ie, &[])?;
        Ok(Self::message2_with_security_ies(
            akm,
            peer,
            replay_counter,
            supplicant_nonce,
            SecureBit::Clear,
            &security_ies,
        ))
    }

    /// Message 2 echoing the association's security IEs, its Secure bit
    /// `secure`. It cannot refuse:
    /// the IEs' bound is their type, and their room in `N` is checked when
    /// `N` and `R` are chosen.
    pub fn message2_with_security_ies<const R: usize>(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        supplicant_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
        secure: SecureBit,
        security_ies: &OwnedAssociationSecurityIes<R>,
    ) -> Self {
        let (bytes, length) = security_ies.bounded();
        Self::station(
            EapolKeyBuffer::encode_with_bounded_key_data(
                &EapolKeyFixedFields {
                    protocol_version: STATION_VERSION,
                    key_information: KeyInformation::EMPTY
                        .with_descriptor_version(akm.key_descriptor_version())
                        .with_pairwise(true)
                        .with_mic(true)
                        .with_secure(secure == SecureBit::Set),
                    key_length: 0,
                    replay_counter,
                    nonce: supplicant_nonce,
                    key_rsc: [0; 8],
                },
                bytes,
                length,
            ),
            peer,
        )
    }

    pub fn message3(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        authenticator_nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
        key_rsc: [u8; 8],
        encrypted_key_data: &[u8],
    ) -> Result<Self, RsnFrameError> {
        if encrypted_key_data.is_empty() {
            return Err(RsnFrameError::EmptyKeyData);
        }
        Self::build(
            RsnInterface::AccessPoint,
            peer,
            ACCESS_POINT_VERSION,
            KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_pairwise(true)
                .with_install(true)
                .with_ack(true)
                .with_mic(true)
                .with_secure(true)
                .with_encrypted_key_data(true),
            GTK_KEY_LENGTH,
            replay_counter,
            authenticator_nonce,
            key_rsc,
            encrypted_key_data,
        )
    }

    /// Message 4. It cannot refuse: it carries no Key Data.
    pub fn message4(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
    ) -> Self {
        Self::station(
            EapolKeyBuffer::encode_without_key_data(&EapolKeyFixedFields {
                protocol_version: STATION_VERSION,
                key_information: KeyInformation::EMPTY
                    .with_descriptor_version(akm.key_descriptor_version())
                    .with_pairwise(true)
                    .with_mic(true)
                    .with_secure(true),
                key_length: 0,
                replay_counter,
                nonce: oer_protocols_ieee80211_wire::eapol::Nonce::ZERO,
                key_rsc: [0; 8],
            }),
            peer,
        )
    }

    /// The station's response to one connected-state Group Message 1. It
    /// cannot refuse: it carries no Key Data.
    pub fn group_message2(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
    ) -> Self {
        Self::station(
            EapolKeyBuffer::encode_without_key_data(&EapolKeyFixedFields {
                protocol_version: STATION_VERSION,
                key_information: KeyInformation::EMPTY
                    .with_descriptor_version(akm.key_descriptor_version())
                    .with_mic(true)
                    .with_secure(true),
                key_length: 0,
                replay_counter,
                nonce: oer_protocols_ieee80211_wire::eapol::Nonce::ZERO,
                key_rsc: [0; 8],
            }),
            peer,
        )
    }

    /// A station's frame of `packet` to `peer`.
    const fn station(packet: EapolKeyBuffer<N>, peer: Eui48) -> Self {
        Self {
            interface: RsnInterface::Station,
            peer,
            packet,
        }
    }

    /// Build an authenticator Group Message 1 for protocol tests and the
    /// future AP authenticator. The caller supplies RFC3394-wrapped GTK data.
    pub fn group_message1(
        akm: Akm,
        peer: Eui48,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        key_rsc: [u8; 8],
        encrypted_key_data: &[u8],
    ) -> Result<Self, RsnFrameError> {
        if encrypted_key_data.is_empty() {
            return Err(RsnFrameError::EmptyKeyData);
        }
        Self::build(
            RsnInterface::AccessPoint,
            peer,
            ACCESS_POINT_VERSION,
            KeyInformation::EMPTY
                .with_descriptor_version(akm.key_descriptor_version())
                .with_ack(true)
                .with_mic(true)
                .with_secure(true)
                .with_encrypted_key_data(true),
            GTK_KEY_LENGTH,
            replay_counter,
            oer_protocols_ieee80211_wire::eapol::Nonce::ZERO,
            key_rsc,
            encrypted_key_data,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )]
    fn build(
        interface: RsnInterface,
        peer: Eui48,
        protocol_version: EapolProtocolVersion,
        key_info: KeyInformation,
        key_length: u16,
        replay_counter: oer_protocols_ieee80211_wire::eapol::ReplayCounter,
        nonce: oer_protocols_ieee80211_wire::eapol::Nonce,
        key_rsc: [u8; 8],
        key_data: &[u8],
    ) -> Result<Self, RsnFrameError> {
        if key_info.pairwise() && key_info.ack() && nonce.is_zero() {
            return Err(RsnFrameError::ZeroNonce);
        }
        let packet = EapolKeyBuffer::encode(&EapolKeyFields {
            fixed: EapolKeyFixedFields {
                protocol_version,
                key_information: key_info,
                key_length,
                replay_counter,
                nonce,
                key_rsc,
            },
            key_data,
        })
        .map_err(|error| match error {
            EapolEncodeError::KeyDataTooLong | EapolEncodeError::BufferTooSmall { .. } => {
                RsnFrameError::CapacityExceeded
            }
        })?;
        Ok(Self {
            interface,
            peer,
            packet,
        })
    }

    pub const fn interface(&self) -> RsnInterface {
        self.interface
    }

    pub const fn peer(&self) -> Eui48 {
        self.peer
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.packet.as_bytes()
    }

    /// The place of the packet and its length there.
    pub const fn bounded(&self) -> (&[u8; N], Length<N>) {
        self.packet.bounded()
    }

    pub fn key_frame(
        &self,
    ) -> Result<EapolKeyFrame<'_>, oer_protocols_ieee80211_wire::eapol::EapolParseError> {
        EapolKeyFrame::parse(self.as_bytes())
    }

    /// Authenticate a supplicant or authenticator action with the pairwise
    /// KCK. The builder always initializes the MIC field to zero; clearing it
    /// here as well makes repeated authentication deterministic.
    /// An AES-CMAC suite runs on `engine`; its refusal is the error.
    pub fn authenticate<E: Aes128Engine>(
        mut self,
        ptk: &Ptk,
        engine: &mut E,
    ) -> Result<Self, E::Stop> {
        self.authenticate_with_kck(ptk.akm(), ptk.kck(), engine)?;
        Ok(self)
    }

    pub(crate) fn authenticate_with_confirmation_key<E: Aes128Engine>(
        mut self,
        key: &RsnKeyConfirmationKey,
        engine: &mut E,
    ) -> Result<Self, E::Stop> {
        self.authenticate_with_kck(key.akm(), key.kck(), engine)?;
        Ok(self)
    }

    fn authenticate_with_kck<E: Aes128Engine>(
        &mut self,
        akm: Akm,
        kck: &Kck,
        engine: &mut E,
    ) -> Result<(), E::Stop> {
        self.set_mic(&[0; RSN_MIC_LEN]);
        let mic = akm.mic(kck, engine, [self.as_bytes()])?;
        self.set_mic(&mic);
        Ok(())
    }

    fn set_mic(&mut self, mic: &[u8; RSN_MIC_LEN]) {
        self.packet.set_mic(mic);
    }
}

#[cfg(test)]
mod tests;
