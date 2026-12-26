//! Allocation-free RSN supplicant: the station's four-way handshake as one
//! machine, [`RsnStaHandshake`], and the connected association it becomes,
//! [`RsnConnectedSupplicant`].
//!
//! A step runs the handshake's cryptography in place: PTK derivation, MIC
//! verification against the exact Association security IEs, the RFC 3394
//! key-data unwrap. It never waits: the caller lends its synchronous AES-128
//! engine ([`Aes128Engine`]) to every step that verifies or authenticates an
//! EAPOL-Key MIC (AES-CMAC for PSK-SHA256 and SAE) or takes a Message 3's or
//! Group Message 1's key data, so its caller handles only complete EAPOL
//! frames, the engine and the keys that a step gives it to install. An
//! engine refusal is the `Engine` error of the step.

use crate::AkmKeys;
use crate::MicFailure;
use crate::{
    Akm, EapolKeyFrame, Kek, Pmk, Ptk, PtkContext, RsnInterface, RsnKeyConfirmationKey,
    element::{RsnElementError, validate_rsn_element},
    frames::{
        OwnedAssociationSecurityIes, OwnedRsnIe, RsnFrameError, RsnGroupKeys, RsnIgtk, RsnSigned,
        SecureBit, group_message2, message2, message4, parse_group_gtk_key_data,
        parse_gtk_key_data,
    },
    keys::RsnKeyInstall,
    state::RsnStateError,
};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_crypto_modes::rfc3394::{self, KeyUnwrapError};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData;
use oer_protocols_ieee80211_wire::eapol::{KeyInformation, Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;

/// Hardware-qualified open-STA compatibility window for the first EAPOL-Key
/// message. The numeric value is retained from the earlier hardware-tested
/// policy; it is not claimed as a recovered vendor constant.
pub const RSN_STA_MESSAGE1_TIMEOUT: Duration = Duration::from_secs(3);

/// Complete window after the original Message 2 transmission.
///
/// SOURCE: ESP-IDF 4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d,
/// components/wpa_supplicant/src/rsn_supp/wpa.c::wpa_supplicant_process_1_of_4
/// emits one Message 2 and does not register a
/// retransmission timeout. A repeated Message 1 instead re-enters through
/// `wpa_sm_rx_eapol` and produces another Message 2. It does not begin the window anew: nobody
/// signs a Message 1, so who sends one again and again would hold the station as long as it likes. The six-second value
/// covers two three-second hardware receive windows without
/// inventing a station-originated Message 2 retry.
pub const RSN_STA_MESSAGE3_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaResponseWait {
    Message1,
    Message3,
}

impl RsnStaResponseWait {
    /// How long the supplicant waits for this message.
    pub const fn timeout(self) -> Duration {
        match self {
            Self::Message1 => RSN_STA_MESSAGE1_TIMEOUT,
            Self::Message3 => RSN_STA_MESSAGE3_TIMEOUT,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaDeadlineEvent {
    Pending,
    Expired {
        wait: RsnStaResponseWait,
        elapsed: Duration,
    },
}

/// The absolute deadline of one response wait on the image's monotonic time.
///
/// The caller polls it with the time at which it last serviced received
/// frames, so a frame received by the deadline is processed before the
/// timeout wins. It never reads a clock or waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RsnStaResponseDeadline {
    wait: RsnStaResponseWait,
    started: Instant,
    deadline: Instant,
}

impl RsnStaResponseDeadline {
    /// The message that is waited for.
    pub const fn wait(&self) -> RsnStaResponseWait {
        self.wait
    }

    /// Start waiting at `now`; `None` when the deadline lies past the
    /// representable time.
    pub const fn start(wait: RsnStaResponseWait, now: Instant) -> Option<Self> {
        match now.checked_add(wait.timeout()) {
            Some(deadline) => Some(Self {
                wait,
                started: now,
                deadline,
            }),
            None => None,
        }
    }

    pub const fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Whether the wait expired at `now`.
    pub const fn poll(&self, now: Instant) -> RsnStaDeadlineEvent {
        if !now.is_before(self.deadline) {
            RsnStaDeadlineEvent::Expired {
                wait: self.wait,
                elapsed: now.saturating_duration_since(self.started),
            }
        } else {
            RsnStaDeadlineEvent::Pending
        }
    }
}

/// Why a handshake could not be made; nothing is kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaNewError {
    /// A security element does not fit or is not one.
    Frame(RsnFrameError),
    /// The station's own Association RSN element, or the access point's,
    /// names no supported suite.
    Element(RsnElementError),
    /// The station's nonce is zero.
    ZeroNonce,
}

/// Why a step of the handshake refused its input; the handshake is as it
/// was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaError<S> {
    /// The received EAPOL-Key frame was refused: unsupported, stale,
    /// forged or otherwise unauthenticated peer input.
    Rejected(RsnStateError),
    /// The frame is not an EAPOL-Key frame.
    InvalidFrame(oer_protocols_ieee80211_wire::eapol::EapolParseError),
    /// A previously validated local security-IE owner lost its invariant.
    RetainedSecurityIes(RsnFrameError),
    /// The AES engine refused a MIC's key or block.
    Engine(S),
}

impl<S> From<oer_protocols_ieee80211_wire::eapol::EapolParseError> for RsnStaError<S> {
    fn from(error: oer_protocols_ieee80211_wire::eapol::EapolParseError) -> Self {
        Self::InvalidFrame(error)
    }
}

/// Why a handshake ended. Its holder drops it, takes down what it
/// installed and deauthenticates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaEnd<S> {
    /// The authenticated Key Data field is longer than
    /// [`oer_protocols_ieee80211_core_security_cipher::key_data::RSN_KEY_DATA_CAPACITY`].
    KeyDataTooLong,
    /// The authenticated key data did not unwrap.
    KeyUnwrap(KeyUnwrapError<S>),
    /// The unwrapped key data did not parse.
    KeyData(RsnFrameError),
    /// `complete` was given an install another handshake requested: this
    /// one requested none.
    Unrequested,
}

/// The keys of an authenticated Message 3 to install: the pairwise key,
/// then the group keys. Both keys are owned copies, zeroized on drop: the
/// port's commands take them by value.
#[must_use]
pub struct RsnStaKeyInstallRequest {
    pairwise: RsnKeyInstall,
    group: RsnStaGroupInstall,
}

impl RsnStaKeyInstallRequest {
    pub const fn replay_counter(&self) -> ReplayCounter {
        self.group.replay_counter()
    }
    pub const fn plain_key_data_len(&self) -> usize {
        self.group.plain_key_data_len()
    }
    pub const fn pairwise(&self) -> &RsnKeyInstall {
        &self.pairwise
    }
    pub const fn group(&self) -> &RsnKeyInstall {
        self.group.group()
    }
    pub const fn igtk(&self) -> Option<&RsnIgtk> {
        self.group.igtk()
    }

    /// Move the pairwise installation to its consumer and retain the group
    /// installation separately. No temporal-key bytes are copied.
    pub fn into_parts(self) -> (RsnKeyInstall, RsnStaGroupInstall) {
        (self.pairwise, self.group)
    }
}

/// The group half of a Message 3's installation. It holds no pairwise key.
#[must_use]
pub struct RsnStaGroupInstall {
    replay_counter: ReplayCounter,
    plain_key_data_len: usize,
    group: RsnKeyInstall,
    igtk: Option<RsnIgtk>,
}

impl RsnStaGroupInstall {
    pub const fn replay_counter(&self) -> ReplayCounter {
        self.replay_counter
    }
    pub const fn plain_key_data_len(&self) -> usize {
        self.plain_key_data_len
    }
    pub const fn group(&self) -> &RsnKeyInstall {
        &self.group
    }
    pub const fn igtk(&self) -> Option<&RsnIgtk> {
        self.igtk.as_ref()
    }

    /// The group keys are installed: the keys go, and what remains is the
    /// proof [`RsnStaHandshake::complete`] takes.
    pub fn installed(self) -> RsnStaInstalled {
        RsnStaInstalled(())
    }
}

/// The proof that a handshake's installs ended; it carries no key.
#[must_use]
pub struct RsnStaInstalled(());

/// A completed handshake: the connected supplicant and the Message 4 it owes.
pub struct RsnStaConnected {
    pub supplicant: RsnConnectedSupplicant,
    pub message4: RsnStaAnswer,
}

/// The message that a connected station owes for keys it took. It is made and signed as it is
/// written, by the supplicant that owes it ([`RsnConnectedSupplicant::answer`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaAnswer {
    /// To the Message 3 under this counter.
    Message4(ReplayCounter),
    /// To the Group Message 1 under this counter.
    GroupMessage2(ReplayCounter),
}

/// What a received EAPOL-Key frame did.
#[must_use]
pub enum RsnStaEapol<S> {
    /// Nothing: a frame the handshake ignores (a repeat).
    None,
    /// A Message 1, new or repeated: its Message 2 is owed
    /// ([`RsnStaHandshake::message2`]).
    Answer,
    /// A verified Message 3: its keys to install, then
    /// [`RsnStaHandshake::complete`].
    Install(RsnStaKeyInstallRequest),
    /// The handshake ended.
    End(RsnStaEnd<S>),
}

/// Unwrap `wrapped` under `kek` to completion over `engine`, in the step's
/// `buffer`: the plaintext key data, a slice of it.
fn unwrap_key_data<'b, E: Aes128Engine>(
    engine: &mut E,
    kek: &Kek,
    wrapped: &[u8],
    buffer: &'b mut RsnKeyData,
) -> Result<&'b [u8], KeyDataError<E::Stop>> {
    let wrapped = buffer.wrapped(wrapped).map_err(|_| KeyDataError::TooLong)?;
    let plaintext =
        rfc3394::unwrap(engine, kek.aes_key(), wrapped).map_err(KeyDataError::Unwrap)?;
    Ok(plaintext)
}

/// Why authenticated key data yields no plaintext.
enum KeyDataError<S> {
    TooLong,
    Unwrap(KeyUnwrapError<S>),
}

impl<S> KeyDataError<S> {
    fn into_end(self) -> RsnStaEnd<S> {
        match self {
            Self::TooLong => RsnStaEnd::KeyDataTooLong,
            Self::Unwrap(error) => RsnStaEnd::KeyUnwrap(error),
        }
    }

    fn into_connected(self) -> RsnConnectedProcessError<S> {
        match self {
            Self::TooLong => RsnConnectedProcessError::KeyDataTooLong,
            Self::Unwrap(error) => RsnConnectedProcessError::KeyUnwrap(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnConnectedSupplicantError<S> {
    WrongInterface,
    WrongPeer,
    ProtocolVersionMismatch,
    UnsupportedDescriptorVersion,
    UnsupportedMessage,
    AuthenticatorNonceMismatch,
    MissingEncryptedKeyData,
    InvalidMic,
    StaleReplayCounter,
    Frame(RsnFrameError),
    InvalidFrame(oer_protocols_ieee80211_wire::eapol::EapolParseError),
    /// A previously validated local security-IE owner lost its invariant.
    RetainedSecurityIes(RsnFrameError),
    /// The AES engine refused a MIC's key or block.
    Engine(S),
    /// A frame of the pairwise key's renewal is refused; the renewal is as it
    /// was.
    Renewal(RsnStateError),
    /// A renewal's Message 3 is the authenticator's and gives no usable keys:
    /// the association ends.
    /// SOURCE: IEEE Std 802.11-2020, 12.7.6.4, a) (elements that differ).
    RenewalEnded(RsnStaEnd<S>),
}

impl<S> From<RsnStaError<S>> for RsnConnectedSupplicantError<S> {
    fn from(error: RsnStaError<S>) -> Self {
        match error {
            RsnStaError::Rejected(error) => Self::Renewal(error),
            RsnStaError::InvalidFrame(error) => Self::InvalidFrame(error),
            RsnStaError::RetainedSecurityIes(error) => Self::RetainedSecurityIes(error),
            RsnStaError::Engine(error) => Self::Engine(error),
        }
    }
}

/// Why the connected supplicant refused a frame or the key data of an
/// authenticated Message 3 or Group Message 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnConnectedProcessError<S> {
    Supplicant(RsnConnectedSupplicantError<S>),
    /// The authenticated Key Data field is longer than
    /// [`oer_protocols_ieee80211_core_security_cipher::key_data::RSN_KEY_DATA_CAPACITY`].
    KeyDataTooLong,
    /// The authenticated key data did not unwrap.
    KeyUnwrap(KeyUnwrapError<S>),
}

impl<S> From<RsnConnectedSupplicantError<S>> for RsnConnectedProcessError<S> {
    fn from(error: RsnConnectedSupplicantError<S>) -> Self {
        Self::Supplicant(error)
    }
}

impl<S> From<oer_protocols_ieee80211_wire::eapol::EapolParseError>
    for RsnConnectedSupplicantError<S>
{
    fn from(error: oer_protocols_ieee80211_wire::eapol::EapolParseError) -> Self {
        Self::InvalidFrame(error)
    }
}
impl<S> From<oer_protocols_ieee80211_wire::eapol::EapolParseError> for RsnConnectedProcessError<S> {
    fn from(error: oer_protocols_ieee80211_wire::eapol::EapolParseError) -> Self {
        Self::Supplicant(error.into())
    }
}
impl<S> From<RsnFrameError> for RsnConnectedSupplicantError<S> {
    fn from(error: RsnFrameError) -> Self {
        Self::Frame(error)
    }
}
impl<S> From<RsnFrameError> for RsnConnectedProcessError<S> {
    fn from(error: RsnFrameError) -> Self {
        Self::Supplicant(error.into())
    }
}

/// The group keys of an authenticated message, to install, and the response to it.
#[must_use = "install its keys and send the response"]
pub struct RsnGroupKeyInstallRequest {
    replay_counter: ReplayCounter,
    group: RsnKeyInstall,
    igtk: Option<RsnIgtk>,
    response: RsnStaAnswer,
}

impl RsnGroupKeyInstallRequest {
    pub const fn replay_counter(&self) -> ReplayCounter {
        self.replay_counter
    }

    pub const fn group(&self) -> &RsnKeyInstall {
        &self.group
    }

    /// The IGTK of an association that protects its management frames.
    pub const fn igtk(&self) -> Option<&RsnIgtk> {
        self.igtk.as_ref()
    }

    /// The response. The replay frontier took the message as the request was made, so nothing
    /// can have overtaken it. An installation that did not take effect sends none: its owner ends
    /// the association.
    pub const fn response(&self) -> RsnStaAnswer {
        self.response
    }
}

/// One authenticated Message 3 or Group Message 1 with encrypted key data,
/// awaiting [`RsnConnectedSupplicant::prepare_group_key_install`].
///
/// It is the affine owner of the authenticated frame. A station may retain it
/// until the current TX ends, or replace it with a newer checked frame. No
/// ticket or busy latch is needed; preparation checks the committed replay
/// frontier.
pub struct RsnGroupKeyFrame<const N: usize> {
    frame: crate::OwnedEapolFrame<N>,
    replay_counter: ReplayCounter,
}

impl<const N: usize> RsnGroupKeyFrame<N> {
    #[cfg(any(test, feature = "test-support"))]
    pub fn invalidate_frame_for_test(&mut self) {
        self.frame.invalidate_for_test();
    }

    pub fn replay_counter(&self) -> ReplayCounter {
        self.replay_counter
    }

    /// Return the authenticated frame when its exchange is disabled.
    pub fn into_frame(self) -> crate::OwnedEapolFrame<N> {
        self.frame
    }
}

/// What a Message 3 is to a connected supplicant.
pub enum RsnConnectedMessage3<const N: usize> {
    /// The completed handshake's again, under a larger counter: its key data
    /// [`RsnConnectedSupplicant::prepare_group_key_install`] unwraps.
    Again(RsnGroupKeyFrame<N>),
    /// The Message 3 of a renewal: the keys to install after its Message 4.
    Renewed(RsnPairwiseRenewal),
}

/// What the Message 3 that a handshake ended with fixes for each that comes again: a frame
/// with other fields is refused before its MIC is computed. All of it goes in clear in every
/// EAPOL-Key frame (IEEE Std 802.11-2020, 12.7.2), so erasing it guards nothing.
#[derive(Clone, Copy)]
struct RsnCompletedMessage3 {
    protocol_version: oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion,
    key_info: KeyInformation,
    /// The ANonce.
    authenticator_nonce: Nonce,
}

impl RsnCompletedMessage3 {
    fn capture(frame: EapolKeyFrame<'_>) -> Self {
        Self {
            protocol_version: frame.protocol_version(),
            key_info: frame.key_info(),
            authenticator_nonce: frame.nonce(),
        }
    }

    fn validate_fields<S>(
        &self,
        akm: Akm,
        frame: EapolKeyFrame<'_>,
    ) -> Result<(), RsnConnectedSupplicantError<S>> {
        if frame.protocol_version() != self.protocol_version {
            return Err(RsnConnectedSupplicantError::ProtocolVersionMismatch);
        }
        if frame.key_info().descriptor_version() != akm.key_descriptor_version() {
            return Err(RsnConnectedSupplicantError::UnsupportedDescriptorVersion);
        }
        if frame.message() != crate::EapolKeyMessage::PairwiseMessage3
            || frame.key_info() != self.key_info
        {
            return Err(RsnConnectedSupplicantError::UnsupportedMessage);
        }
        if frame.nonce() != self.authenticator_nonce {
            return Err(RsnConnectedSupplicantError::AuthenticatorNonceMismatch);
        }
        Ok(())
    }
}

/// WPA2 state which must survive for the complete connected association.
///
/// It retains only PTK-derived authentication material, the association's
/// facts and replay state. The PMK, from which a renewed pairwise key is
/// derived ([`Self::on_message1`]), and the association's retry policy remain
/// owned by the outer station lifecycle.
pub struct RsnConnectedSupplicant {
    association: Association,
    key_confirmation: RsnKeyConfirmationKey,
    key_encryption: Kek,
    /// The Message 3 whose keys are taken, which one that comes again must match.
    completed_message3: RsnCompletedMessage3,
    /// The counter of the last key message whose keys were taken: the replay frontier.
    frontier: ReplayCounter,
    renewal: Renewal,
}

/// Whether the authenticator renews the pairwise key.
enum Renewal {
    None,
    /// Its Message 1 was taken and answered: Message 3 is awaited. The keys
    /// in use stay until it comes.
    Keyed {
        keyed: Keyed,
        supplicant_nonce: Nonce,
    },
}

/// A renewed pairwise key of a verified Message 3.
///
/// Message 4 ([`RsnGroupKeyInstallRequest::response`]) is sent first, under
/// the key in use, and the keys are installed after it: the authenticator
/// changes its own at Message 4.
///
/// SOURCE: IEEE Std 802.11-2020, 12.7.6.4, e) to g) (the supplicant sends
/// Message 4 and then sets the keys), and 12.7.6.5 (the authenticator).
#[must_use = "send its Message 4, then install its keys"]
pub struct RsnPairwiseRenewal {
    /// The new pairwise key.
    pub pairwise: RsnKeyInstall,
    /// The group keys, and Message 4.
    pub group: RsnGroupKeyInstallRequest,
}

impl RsnConnectedSupplicant {
    #[cfg(any(test, feature = "test-support"))]
    pub fn invalidate_security_ies_for_test(&mut self) {
        self.association
            .authenticator_security_ies
            .invalidate_for_test();
    }

    /// The replay frontier: the counter of the last key message whose keys
    /// were taken.
    pub const fn replay_counter(&self) -> ReplayCounter {
        self.frontier
    }

    /// Take a Message 1, with which the authenticator renews the pairwise
    /// key: a PTK of `pmk` and `supplicant_nonce`, a nonce used for nothing
    /// before. Its Message 2 is owed ([`Self::message2`]). The keys in use stay in use.
    ///
    /// One renewal has one nonce of the station's, the first, until its Message 3 came: a
    /// Message 1 that comes again, under the same counter or a larger one, is answered under
    /// it, so that an authenticator which takes the answer to either has the same PTK.
    ///
    /// Message 1 carries no MIC: its caller takes one from the authenticator
    /// alone, by the protection of the frame that brought it.
    ///
    /// It sets no floor either: the counter of the last key message whose MIC verified is the one
    /// that it and the Message 3 behind it are measured by.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.7.6.2 (the counter is above every one
    /// used, and one handshake has one SNonce until a valid Message 3) and 12.7.2, field d) (the
    /// last-seen counter does not move before a MIC is verified).
    #[inline(never)]
    pub fn on_message1<const N: usize, S>(
        &mut self,
        frame: &crate::OwnedEapolFrame<N>,
        pmk: &Pmk,
        supplicant_nonce: Nonce,
    ) -> Result<(), RsnConnectedSupplicantError<S>> {
        let refused = |error| Err(RsnConnectedSupplicantError::Renewal(error));
        if frame.interface() != RsnInterface::Station {
            return refused(RsnStateError::WrongInterface);
        }
        if frame.peer() != self.association.authenticator {
            return refused(RsnStateError::WrongPeer);
        }
        let key = frame.key_frame()?;
        if key.key_info().descriptor_version() != self.association.akm.key_descriptor_version() {
            return refused(RsnStateError::UnsupportedDescriptorVersion);
        }
        if key.message() != crate::EapolKeyMessage::PairwiseMessage1 {
            return refused(RsnStateError::UnsupportedMessage);
        }
        if key.nonce().is_zero() || supplicant_nonce.is_zero() {
            return refused(RsnStateError::ZeroNonce);
        }
        if key.replay_counter() <= self.replay_counter() {
            return refused(RsnStateError::StaleReplayCounter);
        }
        let mut supplicant_nonce = supplicant_nonce;
        if let Renewal::Keyed {
            keyed,
            supplicant_nonce: begun,
        } = &self.renewal
        {
            if key.replay_counter() == keyed.message1_replay
                && key.nonce() == keyed.authenticator_nonce
            {
                return Ok(());
            }
            supplicant_nonce = *begun;
        }
        self.renewal = Renewal::Keyed {
            keyed: self.association.keyed(key, supplicant_nonce, pmk),
            supplicant_nonce,
        };
        Ok(())
    }

    /// The Message 2 that is owed, to be written where it goes from: the answer to the last
    /// Message 1 of the renewal under way. `None` when none is.
    pub fn message2(&self) -> Option<RsnSigned<'_>> {
        match &self.renewal {
            Renewal::Keyed {
                keyed,
                supplicant_nonce,
            } => Some(self.association.message2(keyed, *supplicant_nonce)),
            Renewal::None => None,
        }
    }

    /// The message of `answer`, to be written where it goes from.
    pub fn answer(&self, answer: RsnStaAnswer) -> RsnSigned<'_> {
        let akm = self.key_confirmation.akm();
        RsnSigned {
            fields: match answer {
                RsnStaAnswer::Message4(counter) => message4(akm, counter),
                RsnStaAnswer::GroupMessage2(counter) => group_message2(akm, counter),
            },
            akm,
            kck: self.key_confirmation.kck(),
        }
    }

    /// Authenticate a Message 3. One of the renewal under way gives its keys
    /// ([`RsnConnectedMessage3::Renewed`]); any other is the completed handshake's again
    /// and produces no pairwise work: its group keys are taken while the installed PTK
    /// and its frontiers stay.
    ///
    /// One under a counter that was used is dropped, an exact repeat too, before its MIC is
    /// computed (IEEE Std 802.11-2024, 12.7.2, field d), and 12.7.6.4): an authenticator that
    /// repeats itself counts on, and a recorded frame draws no answer.
    pub fn on_message3<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
        engine: &mut E,
    ) -> Result<RsnConnectedMessage3<N>, RsnConnectedSupplicantError<E::Stop>> {
        if frame.interface() != RsnInterface::Station {
            return Err(RsnConnectedSupplicantError::WrongInterface);
        }
        if frame.peer() != self.association.authenticator {
            return Err(RsnConnectedSupplicantError::WrongPeer);
        }
        let key = frame.key_frame()?;
        if let Renewal::Keyed { keyed, .. } = &self.renewal
            && key.nonce() == keyed.authenticator_nonce
        {
            if key.replay_counter() <= self.frontier {
                return Err(RsnConnectedSupplicantError::StaleReplayCounter);
            }
            let renewal = renewed(&self.association, key, keyed, engine)?;
            // From here on the supplicant authenticates and unwraps under the
            // new PTK, whose temporal key is yet to be installed.
            (self.key_confirmation, self.key_encryption) = keyed.ptk.connected_keys();
            self.completed_message3 = RsnCompletedMessage3::capture(key);
            self.frontier = key.replay_counter();
            self.renewal = Renewal::None;
            return Ok(RsnConnectedMessage3::Renewed(renewal));
        }
        self.completed_message3
            .validate_fields(self.key_confirmation.akm(), key)?;
        if key.replay_counter() <= self.frontier {
            return Err(RsnConnectedSupplicantError::StaleReplayCounter);
        }
        key.verify_mic_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(|failure| match failure {
                MicFailure::Mismatch => RsnConnectedSupplicantError::InvalidMic,
                MicFailure::Engine(error) => RsnConnectedSupplicantError::Engine(error),
            })?;
        Self::group_key_data(frame).map(RsnConnectedMessage3::Again)
    }

    /// Authenticate one Group Message 1.
    ///
    /// It gives an affine request owning its verified frame. Issuing a request does not block
    /// validation of a newer frame while an older response is in flight. One under a counter
    /// that was used is dropped, as [`Self::on_message3`]'s.
    pub fn on_group_message1<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
        engine: &mut E,
    ) -> Result<RsnGroupKeyFrame<N>, RsnConnectedSupplicantError<E::Stop>> {
        if frame.interface() != RsnInterface::Station {
            return Err(RsnConnectedSupplicantError::WrongInterface);
        }
        if frame.peer() != self.association.authenticator {
            return Err(RsnConnectedSupplicantError::WrongPeer);
        }
        let key = frame.key_frame()?;
        if key.key_info().descriptor_version()
            != self.key_confirmation.akm().key_descriptor_version()
        {
            return Err(RsnConnectedSupplicantError::UnsupportedDescriptorVersion);
        }
        if key.message() != crate::EapolKeyMessage::GroupMessage1 {
            return Err(RsnConnectedSupplicantError::UnsupportedMessage);
        }
        if key.replay_counter() <= self.frontier {
            return Err(RsnConnectedSupplicantError::StaleReplayCounter);
        }
        key.verify_mic_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(|failure| match failure {
                MicFailure::Mismatch => RsnConnectedSupplicantError::InvalidMic,
                MicFailure::Engine(error) => RsnConnectedSupplicantError::Engine(error),
            })?;
        Self::group_key_data(frame)
    }

    /// The verified `frame`, whose key data is to be unwrapped.
    fn group_key_data<const N: usize, S>(
        frame: crate::OwnedEapolFrame<N>,
    ) -> Result<RsnGroupKeyFrame<N>, RsnConnectedSupplicantError<S>> {
        let key = frame.key_frame()?;
        if !key.key_info().encrypted_key_data() || key.key_data().is_empty() {
            return Err(RsnConnectedSupplicantError::MissingEncryptedKeyData);
        }
        Ok(RsnGroupKeyFrame {
            replay_counter: key.replay_counter(),
            frame,
        })
    }

    /// Unwrap the key data of a frame accepted by [`Self::on_message3`] or
    /// [`Self::on_group_message1`] over `engine` and take its keys, to be
    /// installed. The replay frontier is this message from here on: an older
    /// one that still waits is stale, and so is this one again.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 12.7.2, field d) (Key Replay Counter:
    /// the supplicant's is not updated until the MIC is found valid), and
    /// 12.7.6.4 (the steps on Message 3 update its last-seen value). A message
    /// whose key data gives no keys does not move the frontier here: it may
    /// come again under its counter.
    ///
    /// Key data that does not unwrap or parse returns the error and leaves the
    /// supplicant ready for the next Group Message 1, with nothing retained.
    pub fn prepare_group_key_install<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: RsnGroupKeyFrame<N>,
        engine: &mut E,
    ) -> Result<RsnGroupKeyInstallRequest, RsnConnectedProcessError<E::Stop>> {
        let RsnGroupKeyFrame {
            frame,
            replay_counter: verified,
        } = frame;
        if verified <= self.replay_counter() {
            return Err(RsnConnectedProcessError::Supplicant(
                RsnConnectedSupplicantError::StaleReplayCounter,
            ));
        }
        let key = frame.key_frame()?;
        let replay_counter = key.replay_counter();
        // The step's own place for the key data, lent to the unwrap.
        let mut buffer = RsnKeyData::new();
        let plain = unwrap_key_data(engine, &self.key_encryption, key.key_data(), &mut buffer)
            .map_err(KeyDataError::into_connected)?;
        let (keys, completed, response) = match key.message() {
            crate::EapolKeyMessage::PairwiseMessage3 => (
                parse_gtk_key_data(
                    plain,
                    self.association
                        .authenticator_security_ies
                        .rsn_ie()
                        .map_err(RsnConnectedSupplicantError::RetainedSecurityIes)?,
                    self.association
                        .authenticator_security_ies
                        .rsnxe()
                        .map_err(RsnConnectedSupplicantError::RetainedSecurityIes)?,
                    self.association.group_management,
                ),
                Some(RsnCompletedMessage3::capture(key)),
                RsnStaAnswer::Message4(replay_counter),
            ),
            crate::EapolKeyMessage::GroupMessage1 => (
                parse_group_gtk_key_data(plain, self.association.group_management),
                None,
                RsnStaAnswer::GroupMessage2(replay_counter),
            ),
            _ => {
                return Err(RsnConnectedProcessError::Supplicant(
                    RsnConnectedSupplicantError::UnsupportedMessage,
                ));
            }
        };
        let map_error =
            |error| RsnConnectedProcessError::Supplicant(RsnConnectedSupplicantError::Frame(error));
        let RsnGroupKeys { gtk, igtk } = keys.map_err(map_error)?;
        let group = RsnKeyInstall::group(RsnInterface::Station, &gtk, *key.key_receive_sequence());
        if let Some(completed) = completed {
            self.completed_message3 = completed;
        }
        self.frontier = replay_counter;
        Ok(RsnGroupKeyInstallRequest {
            replay_counter,
            group,
            igtk,
            response,
        })
    }
}

/// What an association fixes for each of its four-way handshakes: the first,
/// and those that renew its pairwise key.
#[derive(Clone)]
struct Association {
    akm: Akm,
    local: Eui48,
    authenticator: Eui48,
    /// The station's Association RSN element and RSNXE, which Message 2
    /// echoes.
    association_security_ies: OwnedAssociationSecurityIes,
    /// The access point's, which Message 3's key data must repeat.
    authenticator_security_ies: OwnedAssociationSecurityIes,
    /// The group management cipher, when both RSN elements advertise MFPC:
    /// management frames are protected.
    group_management: Option<GroupManagementCipher>,
}

/// A handshake whose Message 1 was taken, to its Message 3.
struct Keyed {
    ptk: Ptk,
    authenticator_nonce: Nonce,
    message1_replay: ReplayCounter,
    /// The Secure bit of that Message 1, which Message 2 repeats.
    message1_secure: SecureBit,
}

/// The group keys of a verified Message 3.
struct OpenedMessage3 {
    keys: RsnGroupKeys,
    plain_key_data_len: usize,
}

/// Why a Message 3 gave no keys.
enum Message3Refused<S> {
    /// It is refused, and changes nothing: the real one may still come.
    Refused(RsnStaError<S>),
    /// It is the authenticator's, and its key data is not usable: the
    /// handshake ends.
    End(RsnStaEnd<S>),
}

impl<S> From<RsnStateError> for Message3Refused<S> {
    fn from(error: RsnStateError) -> Self {
        Self::Refused(RsnStaError::Rejected(error))
    }
}

impl Association {
    /// What the Message 1 `key` begins.
    fn keyed(&self, key: EapolKeyFrame<'_>, supplicant_nonce: Nonce, pmk: &Pmk) -> Keyed {
        Keyed {
            ptk: pmk.derive_ptk(
                self.akm,
                PtkContext {
                    authenticator_address: self.authenticator,
                    supplicant_address: self.local,
                    authenticator_nonce: key.nonce(),
                    supplicant_nonce,
                },
            ),
            authenticator_nonce: key.nonce(),
            message1_replay: key.replay_counter(),
            message1_secure: SecureBit::of(key.key_info()),
        }
    }

    /// The Message 2 that answers the Message 1 of `keyed`.
    fn message2<'k>(&'k self, keyed: &'k Keyed, supplicant_nonce: Nonce) -> RsnSigned<'k> {
        RsnSigned {
            fields: message2(
                self.akm,
                keyed.message1_replay,
                supplicant_nonce,
                keyed.message1_secure,
                self.association_security_ies.as_bytes(),
            ),
            akm: self.akm,
            kck: keyed.ptk.kck(),
        }
    }

    /// Verify the Message 3 `key` against `keyed`, unwrap its key data and
    /// parse it, all on `engine`. It changes nothing. Its caller compared its counter with the last
    /// that was verified: the Message 1's proves nothing.
    fn message3<E: Aes128Engine>(
        &self,
        key: EapolKeyFrame<'_>,
        keyed: &Keyed,
        engine: &mut E,
    ) -> Result<OpenedMessage3, Message3Refused<E::Stop>> {
        check_message3_fields(self.akm, key, &keyed.authenticator_nonce)?;
        match key.check_mic(&keyed.ptk, engine) {
            Ok(()) => {}
            // A forged Message 3 is refused and stores nothing; the real one
            // may still come.
            Err(MicFailure::Mismatch) => return Err(RsnStateError::InvalidMic.into()),
            Err(MicFailure::Engine(error)) => {
                return Err(Message3Refused::Refused(RsnStaError::Engine(error)));
            }
        }
        let retained = |error| Message3Refused::Refused(RsnStaError::RetainedSecurityIes(error));
        let rsn_ie = self.authenticator_security_ies.rsn_ie().map_err(retained)?;
        let rsnxe = self.authenticator_security_ies.rsnxe().map_err(retained)?;
        // The step's own place for the key data, lent to the unwrap.
        let mut buffer = RsnKeyData::new();
        let plain = unwrap_key_data(engine, keyed.ptk.kek(), key.key_data(), &mut buffer)
            .map_err(|error| Message3Refused::End(error.into_end()))?;
        let keys = parse_gtk_key_data(plain, rsn_ie, rsnxe, self.group_management)
            .map_err(|error| Message3Refused::End(RsnStaEnd::KeyData(error)))?;
        Ok(OpenedMessage3 {
            keys,
            plain_key_data_len: plain.len(),
        })
    }
}

/// One station's four-way handshake with the access point it associated
/// with: a sum by phase whose steps run the handshake's cryptography in
/// place, over the engine each step is lent.
pub struct RsnStaHandshake {
    association: Association,
    supplicant_nonce: Nonce,
    phase: Phase,
}

/// What exists in each phase.
enum Phase {
    /// No Message 1 was accepted.
    AwaitingMessage1,
    /// A Message 1 was accepted: its PTK, through Message 3 and the keys'
    /// installation.
    Keyed { keyed: Keyed, stage: Stage },
}

/// What exists beside the PTK.
enum Stage {
    /// Message 2 answers it; Message 3 is awaited.
    AwaitingMessage3,
    /// Message 3 verified: its keys are being installed. The fields that one which comes again
    /// must match are kept, and its counter.
    Installing {
        completed: RsnCompletedMessage3,
        replay_counter: ReplayCounter,
    },
}

impl RsnStaHandshake {
    #[cfg(any(test, feature = "test-support"))]
    pub fn invalidate_security_ies_for_test(&mut self) {
        self.association
            .authenticator_security_ies
            .invalidate_for_test();
    }

    /// A handshake of the association whose security IEs the station sent,
    /// with the access point's RSN element and RSNXE. A refusal keeps
    /// nothing.
    pub fn new(
        local: Eui48,
        authenticator: Eui48,
        supplicant_nonce: Nonce,
        association_security_ies: &[u8],
        authenticator_rsn_ie: &[u8],
        authenticator_rsnxe: &[u8],
    ) -> Result<Self, RsnStaNewError> {
        if supplicant_nonce.is_zero() {
            return Err(RsnStaNewError::ZeroNonce);
        }
        let association_security_ies =
            OwnedAssociationSecurityIes::try_copy_bytes(association_security_ies)
                .map_err(RsnStaNewError::Frame)?;
        // The station's own Association RSN element names the negotiated suite.
        let own = validate_rsn_element(
            association_security_ies
                .rsn_ie()
                .map_err(RsnStaNewError::Frame)?,
        )
        .map_err(RsnStaNewError::Element)?;
        let peer_protection = validate_rsn_element(authenticator_rsn_ie)
            .map_err(RsnStaNewError::Element)?
            .management_frame_protection();
        // Protection is in effect when both parties are capable; the
        // validated elements carry BIP-CMAC-128 then.
        let group_management = (own.management_frame_protection().capable()
            && peer_protection.capable())
        .then_some(GroupManagementCipher::BipCmac128);
        let authenticator_rsn_ie =
            OwnedRsnIe::<{ crate::frames::RSN_IE_CAPACITY }>::try_copy(authenticator_rsn_ie)
                .map_err(RsnStaNewError::Frame)?;
        let authenticator_security_ies =
            OwnedAssociationSecurityIes::try_copy(&authenticator_rsn_ie, authenticator_rsnxe)
                .map_err(RsnStaNewError::Frame)?;
        Ok(Self {
            association: Association {
                akm: own.akm(),
                local,
                authenticator,
                association_security_ies,
                authenticator_security_ies,
                group_management,
            },
            supplicant_nonce,
            phase: Phase::AwaitingMessage1,
        })
    }

    /// The group management cipher, when the association protects its
    /// management frames.
    pub const fn group_management(&self) -> Option<GroupManagementCipher> {
        self.association.group_management
    }

    /// Take one EAPOL-Key frame of the access point with the association's
    /// `pmk`.
    ///
    /// A Message 1 derives the PTK in the same step, and Message 2 is owed. A
    /// Message 3 has its MIC verified and its key data unwrapped and parsed on `engine`, all
    /// before it changes anything. A refusal changes nothing; key data that
    /// does not unwrap or parse ends the handshake.
    ///
    /// **Nobody signs a Message 1, so it moves nothing but the answer that is owed**: the last that
    /// came is answered, whatever its counter, and none keeps out the Message 3 of another. No key
    /// message of this handshake was verified before its Message 3, so no counter is too low.
    ///
    /// DEPARTURE: a Message 3 whose ANonce is another than the last Message 1's is verified under
    /// the key that its own ANonce gives, where IEEE Std 802.11-2024, 12.7.6.4 has it dropped. It
    /// has the MIC of who knows the PMK and answered our SNonce, which a Message 1 has not; and
    /// one forged Message 1 between the two would else end the handshake.
    /// SOURCE: C. He and J. C. Mitchell, "Security Analysis and Improvements for IEEE 802.11i", NDSS
    /// 2005, 5.4 ("4-Way Handshake Blocking"): the attack, and this remedy, one SNonce for the
    /// handshake and the PTK computed from the nonce of the message that came.
    /// The owner's word, 2026-12-26.
    #[inline(never)]
    pub fn on_eapol<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
        pmk: &Pmk,
        engine: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        if frame.interface() != RsnInterface::Station {
            return Err(RsnStaError::Rejected(RsnStateError::WrongInterface));
        }
        if frame.peer() != self.association.authenticator {
            return Err(RsnStaError::Rejected(RsnStateError::WrongPeer));
        }
        let key = frame.key_frame()?;
        if key.key_info().descriptor_version() != self.association.akm.key_descriptor_version() {
            return Err(RsnStaError::Rejected(
                RsnStateError::UnsupportedDescriptorVersion,
            ));
        }
        match key.message() {
            crate::EapolKeyMessage::PairwiseMessage1 => self.on_message1(key, pmk),
            crate::EapolKeyMessage::PairwiseMessage3 => self.on_message3(key, pmk, engine),
            _ => Err(RsnStaError::Rejected(RsnStateError::UnsupportedMessage)),
        }
    }

    /// The Message 2 that is owed, to be written where it goes from: the answer to the Message 1
    /// that was taken last. `None` before one was, and once Message 3 verified.
    pub fn message2(&self) -> Option<RsnSigned<'_>> {
        match &self.phase {
            Phase::Keyed {
                keyed,
                stage: Stage::AwaitingMessage3,
            } => Some(self.association.message2(keyed, self.supplicant_nonce)),
            Phase::AwaitingMessage1
            | Phase::Keyed {
                stage: Stage::Installing { .. },
                ..
            } => None,
        }
    }

    fn on_message1<S>(
        &mut self,
        key: EapolKeyFrame<'_>,
        pmk: &Pmk,
    ) -> Result<RsnStaEapol<S>, RsnStaError<S>> {
        let replay = key.replay_counter();
        let nonce = key.nonce();
        if nonce.is_zero() {
            return Err(RsnStaError::Rejected(RsnStateError::ZeroNonce));
        }
        match &self.phase {
            Phase::AwaitingMessage1 => {}
            Phase::Keyed {
                keyed,
                stage: Stage::AwaitingMessage3,
            } => {
                if replay == keyed.message1_replay && nonce == keyed.authenticator_nonce {
                    // A repeat of the accepted Message 1: Message 2 again.
                    return Ok(RsnStaEapol::Answer);
                }
            }
            Phase::Keyed {
                stage: Stage::Installing { replay_counter, .. },
                ..
            } => {
                return if replay <= *replay_counter {
                    Ok(RsnStaEapol::None)
                } else {
                    Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
                };
            }
        }
        self.phase = Phase::Keyed {
            keyed: self.association.keyed(key, self.supplicant_nonce, pmk),
            stage: Stage::AwaitingMessage3,
        };
        Ok(RsnStaEapol::Answer)
    }

    fn on_message3<E: Aes128Engine>(
        &mut self,
        key: EapolKeyFrame<'_>,
        pmk: &Pmk,
        engine: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        let Phase::Keyed { keyed, stage } = &mut self.phase else {
            return Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage));
        };
        let replay_counter = key.replay_counter();
        match stage {
            Stage::AwaitingMessage3 => {}
            Stage::Installing {
                replay_counter: installing,
                ..
            } => {
                return if replay_counter == *installing {
                    Ok(RsnStaEapol::None)
                } else if replay_counter < *installing {
                    Err(RsnStaError::Rejected(RsnStateError::StaleReplayCounter))
                } else {
                    Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
                };
            }
        }
        if key.nonce().is_zero() {
            return Err(RsnStaError::Rejected(RsnStateError::ZeroNonce));
        }
        // Of another Message 1 than the last that was answered: its own ANonce gives its key.
        let of_another = (key.nonce() != keyed.authenticator_nonce)
            .then(|| self.association.keyed(key, self.supplicant_nonce, pmk));
        let OpenedMessage3 {
            keys: RsnGroupKeys { gtk, igtk },
            plain_key_data_len,
        } = match self
            .association
            .message3(key, of_another.as_ref().unwrap_or(keyed), engine)
        {
            Ok(opened) => opened,
            Err(Message3Refused::Refused(error)) => return Err(error),
            Err(Message3Refused::End(end)) => return Ok(RsnStaEapol::End(end)),
        };
        if let Some(of_another) = of_another {
            *keyed = of_another;
        }
        let request = RsnStaKeyInstallRequest {
            pairwise: pairwise_install(&self.association, &keyed.ptk),
            group: RsnStaGroupInstall {
                replay_counter,
                plain_key_data_len,
                group: RsnKeyInstall::group(
                    RsnInterface::Station,
                    &gtk,
                    *key.key_receive_sequence(),
                ),
                igtk,
            },
        };
        *stage = Stage::Installing {
            completed: RsnCompletedMessage3::capture(key),
            replay_counter,
        };
        Ok(RsnStaEapol::Install(request))
    }

    /// The installs of Message 3 ended: the connected supplicant that follows the handshake, and the
    /// Message 4 it owes. `installed` is the one proof of these installs, so there is one such
    /// supplicant; the handshake stays in its place, and its keys are erased with it.
    pub fn complete<S>(&self, installed: RsnStaInstalled) -> Result<RsnStaConnected, RsnStaEnd<S>> {
        let RsnStaInstalled(()) = installed;
        let Phase::Keyed {
            keyed: Keyed { ptk, .. },
            stage:
                Stage::Installing {
                    completed,
                    replay_counter,
                },
        } = &self.phase
        else {
            return Err(RsnStaEnd::Unrequested);
        };
        let (key_confirmation, key_encryption) = ptk.connected_keys();
        Ok(RsnStaConnected {
            supplicant: RsnConnectedSupplicant {
                association: self.association.clone(),
                key_confirmation,
                key_encryption,
                completed_message3: *completed,
                frontier: *replay_counter,
                renewal: Renewal::None,
            },
            message4: RsnStaAnswer::Message4(*replay_counter),
        })
    }
}

/// The keys and Message 4 of the Message 3 `key`, which ends the renewal
/// `keyed` began.
fn renewed<E: Aes128Engine>(
    association: &Association,
    key: EapolKeyFrame<'_>,
    keyed: &Keyed,
    engine: &mut E,
) -> Result<RsnPairwiseRenewal, RsnConnectedSupplicantError<E::Stop>> {
    let replay_counter = key.replay_counter();
    let OpenedMessage3 {
        keys: RsnGroupKeys { gtk, igtk },
        ..
    } = match association.message3(key, keyed, engine) {
        Ok(opened) => opened,
        Err(Message3Refused::Refused(error)) => return Err(error.into()),
        Err(Message3Refused::End(end)) => {
            return Err(RsnConnectedSupplicantError::RenewalEnded(end));
        }
    };
    Ok(RsnPairwiseRenewal {
        pairwise: pairwise_install(association, &keyed.ptk),
        group: RsnGroupKeyInstallRequest {
            replay_counter,
            group: RsnKeyInstall::group(RsnInterface::Station, &gtk, *key.key_receive_sequence()),
            igtk,
            response: RsnStaAnswer::Message4(replay_counter),
        },
    })
}

/// The pairwise key of `ptk`, to install.
fn pairwise_install(association: &Association, ptk: &Ptk) -> RsnKeyInstall {
    RsnKeyInstall::pairwise(
        RsnInterface::Station,
        association.authenticator,
        [0; 8],
        ptk,
    )
}

/// Whether Message 3's fields are those of an authenticator's Message 3 for
/// `akm`, bound to the accepted Message 1's ANonce.
fn check_message3_fields(
    akm: Akm,
    key: EapolKeyFrame<'_>,
    authenticator_nonce: &Nonce,
) -> Result<(), RsnStateError> {
    if key.key_info() != crate::state::pairwise_message3_key_info(akm) {
        return Err(RsnStateError::InvalidMessage3KeyInfo);
    }
    if key.key_length() != crate::state::RSN_CCMP_TEMPORAL_KEY_LEN {
        return Err(RsnStateError::InvalidKeyLength);
    }
    if key.nonce() != *authenticator_nonce {
        return Err(RsnStateError::AuthenticatorNonceMismatch);
    }
    if key.key_iv().iter().any(|byte| *byte != 0) {
        return Err(RsnStateError::NonzeroKeyIv);
    }
    if key.key_identifier().iter().any(|byte| *byte != 0) {
        return Err(RsnStateError::NonzeroKeyIdentifier);
    }
    if key.key_data().is_empty() {
        return Err(RsnStateError::MissingEncryptedKeyData);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
