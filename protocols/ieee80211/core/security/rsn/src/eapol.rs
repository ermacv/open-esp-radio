//! Validated RSN EAPOL-Key packets, over the octets they lie in, and MIC verification.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::AkmKeys;
use crate::keys::KeyRsc;
use crate::{Akm, Kck, Ptk, RsnKeyConfirmationKey};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::eapol::{
    EapolKey, EapolLength, EapolParseError, KeyDataElements, KeyInformation,
};
use oer_protocols_ieee80211_wire::element::ElementId;

/// Why an EAPOL-Key frame's MIC did not verify.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MicFailure<S> {
    /// The MIC is not the frame's under the key: a peer's frame to refuse.
    Mismatch,
    /// The AES engine stopped.
    Engine(S),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EapolKeyMessage {
    PairwiseMessage1,
    PairwiseMessage2,
    PairwiseMessage3,
    PairwiseMessage4,
    GroupMessage1,
    GroupMessage2,
    Other,
}

impl EapolKeyMessage {
    /// The message whose Key Information is `information` and whose Key Data are `key_data`.
    ///
    /// Of the two that a station answers with, the second has its RSN element and the fourth has not.
    /// The Secure bit tells them apart in a first handshake alone: in one that renews the key it is set
    /// in both, and some stations leave it clear there (IEEE Std 802.11-2024, 12.7.2, b) 7) and its
    /// notes 4 and 5). Without it no message is the fourth.
    pub fn of(information: KeyInformation, key_data: &[u8]) -> Self {
        if information.error() || information.request() || information.smk_message() {
            return Self::Other;
        }

        if information.pairwise() {
            match (
                information.ack(),
                information.mic(),
                information.install(),
                information.secure(),
            ) {
                // The bit is clear in a first handshake and may be set in one
                // that renews the key (IEEE Std 802.11-2024, 12.7.2, field b),
                // 7)).
                (true, false, false, _) => Self::PairwiseMessage1,
                (false, true, false, false) => Self::PairwiseMessage2,
                (false, true, false, true) if has_rsn_element(key_data) => Self::PairwiseMessage2,
                (true, true, true, _) => Self::PairwiseMessage3,
                (false, true, false, true) => Self::PairwiseMessage4,
                _ => Self::Other,
            }
        } else {
            match (information.ack(), information.mic()) {
                (true, true) => Self::GroupMessage1,
                (false, true) => Self::GroupMessage2,
                _ => Self::Other,
            }
        }
    }
}

/// Whether an RSN element is among `key_data`.
fn has_rsn_element(key_data: &[u8]) -> bool {
    KeyDataElements::new(key_data)
        .filter_map(Result::ok)
        .any(|element| {
            element
                .first()
                .is_some_and(|id| ElementId::new(*id) == ElementId::RSN)
        })
}

/// Validated borrowed view of one complete RSN EAPOL-Key packet: the
/// codec's checked fields, classified and authenticated here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EapolKeyFrame<'a>(EapolKey<'a>);

impl<'a> EapolKeyFrame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, EapolParseError> {
        EapolKey::parse(bytes).map(Self)
    }

    pub const fn bytes(self) -> &'a [u8] {
        self.0.bytes()
    }

    pub const fn protocol_version(
        self,
    ) -> oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion {
        self.0.protocol_version()
    }

    pub const fn key_info(self) -> KeyInformation {
        self.0.key_information()
    }

    pub fn message(self) -> EapolKeyMessage {
        EapolKeyMessage::of(self.key_info(), self.key_data())
    }

    pub const fn key_length(self) -> EapolLength {
        self.0.key_length()
    }

    pub const fn replay_counter(self) -> oer_protocols_ieee80211_wire::eapol::ReplayCounter {
        self.0.replay_counter()
    }

    pub const fn nonce(self) -> oer_protocols_ieee80211_wire::eapol::Nonce {
        self.0.nonce()
    }

    pub const fn key_iv(self) -> &'a [u8; 16] {
        self.0.key_iv()
    }

    pub const fn mic(self) -> &'a [u8; 16] {
        self.0.mic()
    }

    /// The packet number that its Key RSC says.
    pub const fn key_receive_sequence(self) -> KeyRsc {
        CcmpPacketNumber::from_receive_sequence(*self.0.key_rsc())
    }

    pub const fn key_identifier(self) -> &'a [u8; 8] {
        self.0.key_identifier()
    }

    pub const fn key_data(self) -> &'a [u8] {
        self.0.key_data()
    }

    /// The MIC checked under the PTK's KCK: it verifies, or the failure.
    /// An AES-CMAC suite runs on `engine`; its refusal is
    /// [`MicFailure::Engine`].
    pub fn check_mic<E: Aes128Engine>(
        self,
        ptk: &Ptk,
        engine: &mut E,
    ) -> Result<(), MicFailure<E::Stop>> {
        self.verify_mic_with_kck(ptk.akm(), ptk.kck(), engine)
    }

    pub(crate) fn verify_mic_with_confirmation_key<E: Aes128Engine>(
        self,
        key: &RsnKeyConfirmationKey,
        engine: &mut E,
    ) -> Result<(), MicFailure<E::Stop>> {
        self.verify_mic_with_kck(key.akm(), key.kck(), engine)
    }

    fn verify_mic_with_kck<E: Aes128Engine>(
        self,
        akm: Akm,
        kck: &Kck,
        engine: &mut E,
    ) -> Result<(), MicFailure<E::Stop>> {
        akm.verify_mic(kck, engine, self.0.mic_input(), self.0.mic())
    }
}

#[cfg(test)]
mod tests;
