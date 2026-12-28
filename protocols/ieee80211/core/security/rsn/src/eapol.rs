//! Validated borrowed and owned RSN EAPOL-Key packets and MIC verification.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::AkmKeys;
use crate::{Akm, Kck, Ptk, RsnInterface, RsnKeyConfirmationKey};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_protocols_ieee802_wire::Eui48;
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

pub const DEFAULT_EAPOL_FRAME_CAPACITY: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EapolCopyError {
    CapacityExceeded,
    Invalid(EapolParseError),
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

    pub const fn key_receive_sequence(self) -> &'a [u8; 8] {
        self.0.key_rsc()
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedEapolFrame<const N: usize = DEFAULT_EAPOL_FRAME_CAPACITY> {
    interface: RsnInterface,
    peer: Eui48,
    bytes: heapless::Vec<u8, N>,
}

impl<const N: usize> OwnedEapolFrame<N> {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn invalidate_for_test(&mut self) {
        self.bytes.clear();
    }

    /// A copy of the packet `bytes` begins with, without what follows it.
    pub fn try_copy(
        interface: RsnInterface,
        peer: Eui48,
        bytes: &[u8],
    ) -> Result<Self, EapolCopyError> {
        let packet = EapolKeyFrame::parse(bytes).map_err(EapolCopyError::Invalid)?;
        let owned = heapless::Vec::from_slice(packet.bytes())
            .map_err(|_| EapolCopyError::CapacityExceeded)?;
        Ok(Self {
            interface,
            peer,
            bytes: owned,
        })
    }

    pub const fn interface(&self) -> RsnInterface {
        self.interface
    }

    pub const fn peer(&self) -> Eui48 {
        self.peer
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    pub fn key_frame(&self) -> Result<EapolKeyFrame<'_>, EapolParseError> {
        EapolKeyFrame::parse(self.as_bytes())
    }
}

#[cfg(test)]
mod tests;
