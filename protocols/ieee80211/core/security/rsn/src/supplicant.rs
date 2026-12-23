//! Allocation-free RSN supplicant: the station's four-way handshake as one
//! machine, [`RsnStaHandshake`], and the connected association it becomes,
//! [`RsnConnectedSupplicant`].
//!
//! A step runs the handshake's cryptography in place: PTK derivation, MIC
//! verification against the exact Association security IEs, the RFC 3394
//! key-data unwrap. It never waits: the caller lends its synchronous AES-128
//! engine ([`Aes128Engine`]) to every step that verifies or authenticates an
//! EAPOL-Key MIC (AES-CMAC for PSK-SHA256 and SAE) or takes a Message 3's or
//! Group Message 1's key data, so a target handles only complete EAPOL RX/TX
//! frames, the engine and the platform-specific key-slot transaction. An
//! engine refusal is the `Engine` error of the step.

use crate::AkmKeys;
use crate::MicFailure;
use crate::{
    Akm, EapolKeyFrame, Kek, Pmk, Ptk, PtkContext, RsnInterface, RsnKeyConfirmationKey,
    element::{RsnElementError, validate_rsn_element},
    frames::{
        OwnedAssociationSecurityIes, OwnedRsnIe, RsnFrameError, RsnGroupKeys, RsnIgtk, RsnTxFrame,
        SecureBit, parse_group_gtk_key_data, parse_gtk_key_data,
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
use zeroize::{Zeroize, ZeroizeOnDrop};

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
/// `wpa_sm_rx_eapol` and produces another Message 2. The six-second value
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
        if now.as_micros() >= self.deadline.as_micros() {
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
    /// The AES engine refused Message 4's MIC.
    Engine(S),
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

/// A completed handshake: the connected supplicant and Message 4.
pub struct RsnStaConnected<const N: usize> {
    pub supplicant: RsnConnectedSupplicant,
    pub message4: RsnTxFrame<N>,
}

/// What a received EAPOL-Key frame did.
#[must_use]
pub enum RsnStaEapol<const N: usize, S> {
    /// Nothing: a frame the handshake ignores (a repeat).
    None,
    /// Message 2, built, to transmit: the answer to a new Message 1 or the
    /// same frame again for a repeated one.
    Transmit(RsnTxFrame<N>),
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
    RetainedMessage3Mismatch,
    RetainedGroupMessage1Mismatch,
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

/// The group keys of an authenticated message, to install, and the response
/// that follows ([`Self::installed`]).
#[must_use = "install its keys and send the response"]
pub struct RsnGroupKeyInstallRequest<const N: usize> {
    replay_counter: ReplayCounter,
    group: RsnKeyInstall,
    igtk: Option<RsnIgtk>,
    response: RsnTxFrame<N>,
}

impl<const N: usize> RsnGroupKeyInstallRequest<N> {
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

    /// The response, to send before the keys are installed: a renewed pairwise
    /// key's ([`RsnPairwiseRenewal`]).
    pub const fn response(&self) -> &RsnTxFrame<N> {
        &self.response
    }

    /// The keys are installed: the response to send. The replay frontier
    /// took the message as the request was made, so nothing can have
    /// overtaken it. An installation that did not take effect never comes
    /// here: its owner ends the association.
    pub fn installed(self) -> RsnTxFrame<N> {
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

pub enum RsnConnectedAction<const N: usize> {
    /// A new authenticated Message 3 or Group Message 1, whose key data
    /// [`RsnConnectedSupplicant::prepare_group_key_install`] unwraps.
    GroupKeyData(RsnGroupKeyFrame<N>),
    Retransmit(RsnTxFrame<N>),
}

/// What a Message 3 is to a connected supplicant.
pub enum RsnConnectedMessage3<const N: usize> {
    /// The completed one again, or under a larger counter.
    Repeat(RsnConnectedAction<N>),
    /// The Message 3 of a renewal: the keys to install after its Message 4.
    Renewed(RsnPairwiseRenewal<N>),
}

/// Bounded binding to the exact authenticated Message 3 which installed the
/// connected association's keys.
///
/// The retained MIC is an HMAC-SHA1-128 commitment to the complete EAPOL-Key
/// packet with its MIC field cleared. The small explicit protocol prefix lets
/// descriptor, flag and replay mismatches fail before authentication; after a
/// candidate MIC verifies under the retained KCK, equality with the completed
/// MIC binds every remaining field, including ANonce, IV, RSC and encrypted
/// Key Data, without retaining those handshake bytes after connection.
#[derive(Zeroize, ZeroizeOnDrop)]
struct RsnCompletedMessage3 {
    #[zeroize(skip)]
    protocol_version: oer_protocols_ieee80211_wire::eapol::EapolProtocolVersion,
    #[zeroize(skip)]
    key_info: KeyInformation,
    /// Sent in clear in every EAPOL-Key frame (IEEE Std 802.11-2020,
    /// 12.7.2): erasing it guards nothing.
    #[zeroize(skip)]
    replay_counter: ReplayCounter,
    /// The ANonce, sent in clear in Messages 1 and 3 (IEEE Std 802.11-2020,
    /// 12.7.2, 12.7.6.2, 12.7.6.4): erasing it guards nothing.
    #[zeroize(skip)]
    authenticator_nonce: Nonce,
    mic: [u8; 16],
}

impl RsnCompletedMessage3 {
    fn capture(frame: EapolKeyFrame<'_>) -> Self {
        Self {
            protocol_version: frame.protocol_version(),
            key_info: frame.key_info(),
            replay_counter: frame.replay_counter(),
            authenticator_nonce: frame.nonce(),
            mic: *frame.mic(),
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

/// Authenticated commitment to the exact Group Message 1 whose GTK was
/// successfully published.
///
/// The retained MIC commits to the complete EAPOL-Key packet with the MIC
/// field cleared. Equality after candidate authentication therefore binds the
/// RSC, encrypted GTK and every other packet byte without retaining key data.
#[derive(Zeroize, ZeroizeOnDrop)]
struct RsnCompletedGroupMessage1 {
    mic: [u8; 16],
}

impl RsnCompletedGroupMessage1 {
    fn capture(frame: EapolKeyFrame<'_>) -> Self {
        Self { mic: *frame.mic() }
    }

    fn matches(&self, frame: EapolKeyFrame<'_>) -> bool {
        self.mic == *frame.mic()
    }
}

enum RsnCompletedKeyMessage {
    Pairwise(RsnCompletedMessage3),
    Group(RsnCompletedGroupMessage1),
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
    /// The Message 3 whose keys are taken, which a repeat must match.
    completed_message3: RsnCompletedMessage3,
    /// The last key message whose keys were taken: the replay frontier.
    frontier: Frontier,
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
pub struct RsnPairwiseRenewal<const N: usize> {
    /// The new pairwise key.
    pub pairwise: RsnKeyInstall,
    /// The group keys, and Message 4.
    pub group: RsnGroupKeyInstallRequest<N>,
}

/// The last key message whose keys were taken
/// ([`RsnConnectedSupplicant::prepare_group_key_install`]).
enum Frontier {
    /// The completed Message 3; no Group Message 1 since.
    Message3,
    /// A Group Message 1 after it, which a repeat must match.
    Group {
        replay_counter: ReplayCounter,
        completed: RsnCompletedGroupMessage1,
    },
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
        match &self.frontier {
            Frontier::Message3 => self.completed_message3.replay_counter,
            Frontier::Group { replay_counter, .. } => *replay_counter,
        }
    }

    /// Take a Message 1, with which the authenticator renews the pairwise
    /// key: a PTK of `pmk` and `supplicant_nonce`, a nonce used for nothing
    /// before, and the Message 2 to send. A repeat of the Message 1 taken last
    /// answers the same Message 2, under the nonce that one had. The keys in
    /// use stay in use.
    ///
    /// Message 1 carries no MIC: its caller takes one from the authenticator
    /// alone, by the protection of the frame that brought it.
    ///
    /// SOURCE: IEEE Std 802.11-2020, 12.7.6.2 (the counter is above every one
    /// used, and each new Message 1 has a new SNonce) and 12.7.2, field d) (the
    /// last-seen counter does not move before a MIC is verified).
    #[inline(never)]
    pub fn on_message1<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: &crate::OwnedEapolFrame<N>,
        pmk: &Pmk,
        supplicant_nonce: Nonce,
        engine: &mut E,
    ) -> Result<RsnTxFrame<N>, RsnConnectedSupplicantError<E::Stop>> {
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
        if let Renewal::Keyed {
            keyed,
            supplicant_nonce,
        } = &self.renewal
        {
            if key.replay_counter() < keyed.message1_replay {
                return refused(RsnStateError::StaleReplayCounter);
            }
            if key.replay_counter() == keyed.message1_replay
                && key.nonce() == keyed.authenticator_nonce
            {
                return Ok(self.association.message2(
                    key,
                    *supplicant_nonce,
                    &keyed.ptk,
                    engine,
                )?);
            }
        }
        let (keyed, message2) = self
            .association
            .message1(key, supplicant_nonce, pmk, engine)?;
        self.renewal = Renewal::Keyed {
            keyed,
            supplicant_nonce,
        };
        Ok(message2)
    }

    /// Authenticate a Message 3. One of the renewal under way gives its keys
    /// ([`RsnConnectedMessage3::Renewed`]); any other repeats the completed one
    /// and produces no pairwise work.
    /// An exact repeat reuses M4. A larger counter authenticates and unwraps
    /// the new GTK/IGTK while retaining the installed PTK and its frontiers.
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
            let renewal = renewed(&self.association, key, keyed, engine)?;
            // From here on the supplicant authenticates and unwraps under the
            // new PTK, whose temporal key is yet to be installed.
            (self.key_confirmation, self.key_encryption) = keyed.ptk.connected_keys();
            self.completed_message3 = RsnCompletedMessage3::capture(key);
            self.frontier = Frontier::Message3;
            self.renewal = Renewal::None;
            return Ok(RsnConnectedMessage3::Renewed(renewal));
        }
        self.completed_message3
            .validate_fields(self.key_confirmation.akm(), key)?;
        key.verify_mic_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(|failure| match failure {
                MicFailure::Mismatch => RsnConnectedSupplicantError::InvalidMic,
                MicFailure::Engine(error) => RsnConnectedSupplicantError::Engine(error),
            })?;
        if key.replay_counter() == self.completed_message3.replay_counter {
            if key.mic() != &self.completed_message3.mic {
                return Err(RsnConnectedSupplicantError::RetainedMessage3Mismatch);
            }
            let response = RsnTxFrame::message4(
                self.key_confirmation.akm(),
                self.association.authenticator,
                key.replay_counter(),
            )
            .authenticate_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(RsnConnectedSupplicantError::Engine)?;
            return Ok(RsnConnectedMessage3::Repeat(
                RsnConnectedAction::Retransmit(response),
            ));
        }
        if key.replay_counter() <= self.replay_counter() {
            return Err(RsnConnectedSupplicantError::StaleReplayCounter);
        }
        self.request_group_unwrap(frame)
            .map(RsnConnectedMessage3::Repeat)
    }

    /// Authenticate one Group Message 1.
    ///
    /// An exact repeat of the Group Message 1 whose GTK was published answers
    /// with the cached Group Message 2; a new one returns an affine request
    /// owning its verified frame. Issuing a request does not block validation
    /// of a newer frame while an older response is in flight.
    pub fn on_group_message1<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
        engine: &mut E,
    ) -> Result<RsnConnectedAction<N>, RsnConnectedSupplicantError<E::Stop>> {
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
        let replay_counter = key.replay_counter();
        // The Group Message 1 whose GTK was installed, when this frame
        // names its counter: a repeat.
        let repeated = match &self.frontier {
            Frontier::Group {
                replay_counter: installed,
                completed,
            } if *installed == replay_counter => Some(completed),
            Frontier::Group { .. } | Frontier::Message3 => None,
        };
        if replay_counter < self.replay_counter()
            || (replay_counter == self.replay_counter() && repeated.is_none())
        {
            return Err(RsnConnectedSupplicantError::StaleReplayCounter);
        }
        // A cached Group Message 2 is still an authenticated response. Verify
        // every repeated Group Message 1 before admitting the idempotent path,
        // otherwise a forged frame can elicit a valid MIC-bearing response.
        key.verify_mic_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(|failure| match failure {
                MicFailure::Mismatch => RsnConnectedSupplicantError::InvalidMic,
                MicFailure::Engine(error) => RsnConnectedSupplicantError::Engine(error),
            })?;
        if let Some(completed) = repeated {
            if !completed.matches(key) {
                return Err(RsnConnectedSupplicantError::RetainedGroupMessage1Mismatch);
            }
            let response = RsnTxFrame::group_message2(
                self.key_confirmation.akm(),
                self.association.authenticator,
                replay_counter,
            )
            .authenticate_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(RsnConnectedSupplicantError::Engine)?;
            return Ok(RsnConnectedAction::Retransmit(response));
        }
        self.request_group_unwrap(frame)
    }

    fn request_group_unwrap<const N: usize, S>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
    ) -> Result<RsnConnectedAction<N>, RsnConnectedSupplicantError<S>> {
        let key = frame.key_frame()?;
        if !key.key_info().encrypted_key_data() || key.key_data().is_empty() {
            return Err(RsnConnectedSupplicantError::MissingEncryptedKeyData);
        }
        Ok(RsnConnectedAction::GroupKeyData(RsnGroupKeyFrame {
            replay_counter: key.replay_counter(),
            frame,
        }))
    }

    /// Unwrap the key data of a frame accepted by [`Self::on_message3`] or
    /// [`Self::on_group_message1`] over `engine` and take its keys, to be
    /// installed. The replay frontier is this message from here on: an older
    /// one that still waits is stale, and a repeat of this one is a repeat.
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
    ) -> Result<RsnGroupKeyInstallRequest<N>, RsnConnectedProcessError<E::Stop>> {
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
        let (keys, commitment, response) = match key.message() {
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
                RsnCompletedKeyMessage::Pairwise(RsnCompletedMessage3::capture(key)),
                RsnTxFrame::message4(
                    self.key_confirmation.akm(),
                    self.association.authenticator,
                    replay_counter,
                ),
            ),
            crate::EapolKeyMessage::GroupMessage1 => (
                parse_group_gtk_key_data(plain, self.association.group_management),
                RsnCompletedKeyMessage::Group(RsnCompletedGroupMessage1::capture(key)),
                RsnTxFrame::group_message2(
                    self.key_confirmation.akm(),
                    self.association.authenticator,
                    replay_counter,
                ),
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
        let response = response
            .authenticate_with_confirmation_key(&self.key_confirmation, engine)
            .map_err(|error| {
                RsnConnectedProcessError::Supplicant(RsnConnectedSupplicantError::Engine(error))
            })?;
        match commitment {
            RsnCompletedKeyMessage::Pairwise(completed) => {
                self.completed_message3 = completed;
                self.frontier = Frontier::Message3;
            }
            RsnCompletedKeyMessage::Group(completed) => {
                self.frontier = Frontier::Group {
                    replay_counter,
                    completed,
                };
            }
        }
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
    /// The PTK and Message 2 of the Message 1 `key`.
    fn message1<const N: usize, E: Aes128Engine>(
        &self,
        key: EapolKeyFrame<'_>,
        supplicant_nonce: Nonce,
        pmk: &Pmk,
        engine: &mut E,
    ) -> Result<(Keyed, RsnTxFrame<N>), RsnStaError<E::Stop>> {
        let ptk = pmk.derive_ptk(
            self.akm,
            PtkContext {
                authenticator_address: self.authenticator,
                supplicant_address: self.local,
                authenticator_nonce: key.nonce(),
                supplicant_nonce,
            },
        );
        let message2 = self.message2(key, supplicant_nonce, &ptk, engine)?;
        let keyed = Keyed {
            ptk,
            authenticator_nonce: key.nonce(),
            message1_replay: key.replay_counter(),
        };
        Ok((keyed, message2))
    }

    /// Message 2 answering the Message 1 `key`, its MIC computed under `ptk`
    /// on `engine`.
    fn message2<const N: usize, E: Aes128Engine>(
        &self,
        key: EapolKeyFrame<'_>,
        supplicant_nonce: Nonce,
        ptk: &Ptk,
        engine: &mut E,
    ) -> Result<RsnTxFrame<N>, RsnStaError<E::Stop>> {
        RsnTxFrame::message2_with_security_ies(
            self.akm,
            self.authenticator,
            key.replay_counter(),
            supplicant_nonce,
            SecureBit::of(key.key_info()),
            &self.association_security_ies,
        )
        .authenticate(ptk, engine)
        .map_err(RsnStaError::Engine)
    }

    /// Verify the Message 3 `key` against `keyed`, unwrap its key data and
    /// parse it, all on `engine`. It changes nothing.
    fn message3<E: Aes128Engine>(
        &self,
        key: EapolKeyFrame<'_>,
        keyed: &Keyed,
        engine: &mut E,
    ) -> Result<OpenedMessage3, Message3Refused<E::Stop>> {
        check_message3_fields(self.akm, key, &keyed.authenticator_nonce)?;
        if key.replay_counter() <= keyed.message1_replay {
            return Err(RsnStateError::StaleReplayCounter.into());
        }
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

    /// Message 4 of `replay_counter`, not authenticated yet.
    fn message4<const N: usize>(&self, replay_counter: ReplayCounter) -> RsnTxFrame<N> {
        RsnTxFrame::message4(self.akm, self.authenticator, replay_counter)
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
    /// Message 2 is built; Message 3 is awaited.
    AwaitingMessage3,
    /// Message 3 verified: its keys are being installed, and the frame is
    /// kept as the commitment a repeat must match.
    Installing { completed: RsnCompletedMessage3 },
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
    /// A Message 1 derives the PTK and builds Message 2 in the same step. A
    /// Message 3 is checked against the accepted Message 1, its MIC
    /// verified and its key data unwrapped and parsed on `engine`, all
    /// before it changes anything. A refusal changes nothing; key data that
    /// does not unwrap or parse ends the handshake.
    #[inline(never)]
    pub fn on_eapol<const N: usize, E: Aes128Engine>(
        &mut self,
        frame: crate::OwnedEapolFrame<N>,
        pmk: &Pmk,
        engine: &mut E,
    ) -> Result<RsnStaEapol<N, E::Stop>, RsnStaError<E::Stop>> {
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
            crate::EapolKeyMessage::PairwiseMessage1 => self.on_message1(key, pmk, engine),
            crate::EapolKeyMessage::PairwiseMessage3 => self.on_message3(key, engine),
            _ => Err(RsnStaError::Rejected(RsnStateError::UnsupportedMessage)),
        }
    }

    fn on_message1<const N: usize, E: Aes128Engine>(
        &mut self,
        key: EapolKeyFrame<'_>,
        pmk: &Pmk,
        engine: &mut E,
    ) -> Result<RsnStaEapol<N, E::Stop>, RsnStaError<E::Stop>> {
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
                    return self
                        .association
                        .message2(key, self.supplicant_nonce, &keyed.ptk, engine)
                        .map(RsnStaEapol::Transmit);
                }
                if replay < keyed.message1_replay {
                    return Err(RsnStaError::Rejected(RsnStateError::StaleReplayCounter));
                }
            }
            Phase::Keyed {
                keyed,
                stage: Stage::Installing { .. },
            } => {
                return if replay <= keyed.message1_replay {
                    Ok(RsnStaEapol::None)
                } else {
                    Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
                };
            }
        }
        // A new Message 1: its PTK and Message 2, built before the phase
        // changes, so that a refused MIC changes nothing.
        let (keyed, message2) =
            self.association
                .message1(key, self.supplicant_nonce, pmk, engine)?;
        self.phase = Phase::Keyed {
            keyed,
            stage: Stage::AwaitingMessage3,
        };
        Ok(RsnStaEapol::Transmit(message2))
    }

    fn on_message3<const N: usize, E: Aes128Engine>(
        &mut self,
        key: EapolKeyFrame<'_>,
        engine: &mut E,
    ) -> Result<RsnStaEapol<N, E::Stop>, RsnStaError<E::Stop>> {
        let Phase::Keyed { keyed, stage } = &mut self.phase else {
            return Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage));
        };
        let replay_counter = key.replay_counter();
        match stage {
            Stage::AwaitingMessage3 => {}
            Stage::Installing { completed } => {
                return if replay_counter == completed.replay_counter {
                    Ok(RsnStaEapol::None)
                } else if replay_counter < completed.replay_counter {
                    Err(RsnStaError::Rejected(RsnStateError::StaleReplayCounter))
                } else {
                    Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
                };
            }
        }
        let OpenedMessage3 {
            keys: RsnGroupKeys { gtk, igtk },
            plain_key_data_len,
        } = match self.association.message3(key, keyed, engine) {
            Ok(opened) => opened,
            Err(Message3Refused::Refused(error)) => return Err(error),
            Err(Message3Refused::End(end)) => return Ok(RsnStaEapol::End(end)),
        };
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
        };
        Ok(RsnStaEapol::Install(request))
    }

    /// The installs of Message 3 ended: Message 4, authenticated on
    /// `engine`, and the connected supplicant the handshake becomes. A
    /// refused MIC ends the handshake with its cause.
    pub fn complete<const N: usize, E: Aes128Engine>(
        self,
        installed: RsnStaInstalled,
        engine: &mut E,
    ) -> Result<RsnStaConnected<N>, RsnStaEnd<E::Stop>> {
        let RsnStaInstalled(()) = installed;
        let Self {
            association, phase, ..
        } = self;
        let Phase::Keyed {
            keyed: Keyed { ptk, .. },
            stage: Stage::Installing { completed },
        } = phase
        else {
            return Err(RsnStaEnd::Unrequested);
        };
        let message4 = association
            .message4(completed.replay_counter)
            .authenticate(&ptk, engine)
            .map_err(RsnStaEnd::Engine)?;
        let (key_confirmation, key_encryption) = ptk.connected_keys();
        Ok(RsnStaConnected {
            supplicant: RsnConnectedSupplicant {
                association,
                key_confirmation,
                key_encryption,
                completed_message3: completed,
                frontier: Frontier::Message3,
                renewal: Renewal::None,
            },
            message4,
        })
    }
}

/// The keys and Message 4 of the Message 3 `key`, which ends the renewal
/// `keyed` began.
fn renewed<const N: usize, E: Aes128Engine>(
    association: &Association,
    key: EapolKeyFrame<'_>,
    keyed: &Keyed,
    engine: &mut E,
) -> Result<RsnPairwiseRenewal<N>, RsnConnectedSupplicantError<E::Stop>> {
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
    let response = association
        .message4(replay_counter)
        .authenticate(&keyed.ptk, engine)
        .map_err(RsnConnectedSupplicantError::Engine)?;
    Ok(RsnPairwiseRenewal {
        pairwise: pairwise_install(association, &keyed.ptk),
        group: RsnGroupKeyInstallRequest {
            replay_counter,
            group: RsnKeyInstall::group(RsnInterface::Station, &gtk, *key.key_receive_sequence()),
            igtk,
            response,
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
