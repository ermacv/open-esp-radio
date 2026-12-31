//! Allocation-free RSN supplicant: the station's four-way handshake as one
//! machine, [`RsnStaHandshake`], and the connected association it becomes,
//! [`RsnConnectedSupplicant`].
//!
//! A step runs the handshake's cryptography in place: PTK derivation, MIC
//! verification against the exact Association security IEs, the RFC 3394
//! key-data unwrap. It never waits: the caller lends its synchronous engines
//! ([`Engines`]) to every step that computes, so it handles only complete EAPOL
//! frames, the engines and the keys that a step gives it to install. An
//! engine's stop is the `Engine` end of the step.

use crate::AkmKeys;
use crate::MicFailure;
use crate::announced::{AnnouncedParameters, RsnParametersDigest};
use crate::{
    Akm, EapolKeyFrame, Kek, Pmk, Ptk, PtkContext, RsnKeyConfirmationKey,
    frames::{
        KeyDataUnread, OwnedAssociationSecurityIes, RsnBigtk, RsnFrameError, RsnGroupKeys, RsnIgtk,
        RsnSigned, SecureBit, group_message2, is_named, message2, message4,
        parse_group_gtk_key_data, parse_gtk_key_data,
    },
    keys::RsnKeyInstall,
    nonce::SupplicantNonce,
    state::RsnStateError,
};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_modes::rfc3394::{self, KeyUnwrapError};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData;
use oer_protocols_ieee80211_wire::eapol::{KeyInformation, Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::scan::{RSN_IE_CAPACITY, RSNXE_CAPACITY};
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;
use oer_protocols_ieee80211_wire::security::overriding::{RSN_SELECTION_LEN, RsnVariant};
use oer_protocols_ieee80211_wire::security::rsn::rsnx_capabilities;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::station::SELECTED_SECURITY_IES_CAPACITY;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaResponseWait {
    Message1,
    Message3,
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

    /// Start waiting at `now` for no longer than `within`.
    pub const fn start(wait: RsnStaResponseWait, within: Duration, now: Instant) -> Self {
        Self {
            wait,
            started: now,
            deadline: now.saturating_add(within),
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

/// Why a step of the handshake refused its input; the handshake is as it
/// was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnStaError<S> {
    /// The received EAPOL-Key frame was refused: unsupported, stale,
    /// forged or otherwise unauthenticated peer input.
    Rejected(RsnStateError),
    /// An engine stopped before anything changed: a MIC or a key was not
    /// computed.
    Engine(S),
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
    /// An engine stopped as the unwrapped key data was compared with what the access point
    /// announced.
    Engine(S),
}

/// What a verified Message 3 makes of a handshake, which keeps nothing of it. The association stays where it lies.
pub struct RsnStaConnected {
    pub supplicant: RsnConnectedSupplicant,
    /// The keys to install, and the Message 4 that is owed.
    pub keys: RsnPairwiseKeys,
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
#[expect(
    clippy::large_enum_variant,
    reason = "the one connected station that a handshake makes; there is no allocator"
)]
#[must_use]
pub enum RsnStaEapol<S> {
    /// A Message 1, new or repeated: its Message 2 is owed
    /// ([`RsnStaHandshake::owed`]).
    Answer,
    /// A verified Message 3.
    Connected(RsnStaConnected),
    /// The handshake ended.
    End(RsnStaEnd<S>),
}

/// Unwrap `wrapped` under `kek` to completion over `engines`, in the step's
/// `buffer`: the plaintext key data, a slice of it.
fn unwrap_key_data<'b, E: Engines>(
    engines: &mut E,
    kek: &Kek,
    wrapped: &[u8],
    buffer: &'b mut RsnKeyData,
) -> Result<&'b [u8], KeyDataError<E::Stop>> {
    let wrapped = buffer.wrapped(wrapped).map_err(|_| KeyDataError::TooLong)?;
    let plaintext =
        rfc3394::unwrap(engines.aes(), kek.aes_key(), wrapped).map_err(KeyDataError::Unwrap)?;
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

    fn into_connected(self) -> RsnConnectedSupplicantError<S> {
        match self {
            Self::TooLong => RsnConnectedSupplicantError::KeyDataTooLong,
            Self::Unwrap(error) => RsnConnectedSupplicantError::KeyUnwrap(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnConnectedSupplicantError<S> {
    ProtocolVersionMismatch,
    UnsupportedDescriptorVersion,
    UnsupportedMessage,
    AuthenticatorNonceMismatch,
    MissingEncryptedKeyData,
    InvalidMic,
    StaleReplayCounter,
    /// The authenticated Key Data field is longer than
    /// [`oer_protocols_ieee80211_core_security_cipher::key_data::RSN_KEY_DATA_CAPACITY`].
    KeyDataTooLong,
    /// The authenticated key data did not unwrap.
    KeyUnwrap(KeyUnwrapError<S>),
    /// The unwrapped key data did not parse.
    Frame(RsnFrameError),
    /// An engine stopped.
    Engine(S),
    /// A frame of the pairwise key's renewal is refused; the renewal is as it
    /// was.
    Renewal(RsnStateError),
    /// A renewal's Message 3 is the authenticator's and gives no usable keys:
    /// the association ends.
    /// SOURCE: IEEE Std 802.11-2024, 12.7.6.4, a) (elements that differ).
    RenewalEnded(RsnStaEnd<S>),
}

impl<S> From<RsnStaError<S>> for RsnConnectedSupplicantError<S> {
    fn from(error: RsnStaError<S>) -> Self {
        match error {
            RsnStaError::Rejected(error) => Self::Renewal(error),
            RsnStaError::Engine(error) => Self::Engine(error),
        }
    }
}

impl<S> From<KeyDataUnread<S>> for RsnConnectedSupplicantError<S> {
    fn from(error: KeyDataUnread<S>) -> Self {
        match error {
            KeyDataUnread::Frame(error) => Self::Frame(error),
            KeyDataUnread::Engine(stop) => Self::Engine(stop),
        }
    }
}

impl<S> From<RsnFrameError> for RsnConnectedSupplicantError<S> {
    fn from(error: RsnFrameError) -> Self {
        Self::Frame(error)
    }
}
/// The group keys of an authenticated message, to install, and the response to it.
#[must_use = "install its keys and send the response"]
pub struct RsnGroupKeyInstallRequest {
    replay_counter: ReplayCounter,
    group: RsnKeyInstall,
    igtk: Option<RsnIgtk>,
    bigtk: Option<RsnBigtk>,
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

    /// The BIGTK of an access point that protects its beacons.
    pub const fn bigtk(&self) -> Option<&RsnBigtk> {
        self.bigtk.as_ref()
    }

    /// The response. The replay frontier took the message as its MIC verified, so nothing
    /// can have overtaken it. An installation that did not take effect sends none: its owner ends
    /// the association.
    pub const fn response(&self) -> RsnStaAnswer {
        self.response
    }
}

/// What a Message 3 is to a connected supplicant.
pub enum RsnConnectedMessage3 {
    /// The completed handshake's again, under a larger counter: its group keys, and no pairwise one.
    Again(RsnGroupKeyInstallRequest),
    /// The Message 3 of a renewal: the keys to install after its Message 4.
    Renewed(RsnPairwiseKeys),
}

/// What the Message 3 that a handshake ended with fixes for each that comes again: a frame
/// with other fields is refused before its MIC is computed. All of it goes in clear in every
/// EAPOL-Key frame (IEEE Std 802.11-2024, 12.7.2), so erasing it guards nothing.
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
    key_confirmation: RsnKeyConfirmationKey,
    key_encryption: Kek,
    /// The Message 3 whose keys are taken, which one that comes again must match.
    completed_message3: RsnCompletedMessage3,
    /// The counter of the last key message whose MIC verified: the replay frontier.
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

/// The keys of a verified Message 3: the pairwise key, and with the group's the Message 4 that is owed.
///
/// Those of a first handshake go before its Message 4, which nothing protects. In a renewal
/// Message 4 ([`RsnGroupKeyInstallRequest::response`]) is sent first, under
/// the key in use, and the keys are installed after it: the authenticator
/// changes its own at Message 4.
///
/// SOURCE: IEEE Std 802.11-2024, 12.7.6.4, e) to g) (the supplicant sends
/// Message 4 and then sets the keys), and 12.7.6.5 (the authenticator).
#[must_use = "install its keys and send its Message 4"]
pub struct RsnPairwiseKeys {
    pub pairwise: RsnKeyInstall,
    /// The group keys, and Message 4.
    pub group: RsnGroupKeyInstallRequest,
    /// What the access point says of its network, to a station that came by SAE: of any other it says
    /// nothing (Wi-Fi Alliance, WPA3 Specification 4.0, 9.3.2).
    pub transition: PersonalTransition,
}

impl RsnConnectedSupplicant {
    /// The association's, by which every message of it is.
    pub const fn akm(&self) -> Akm {
        self.key_confirmation.akm()
    }

    /// The replay frontier: the counter of the last key message whose MIC verified.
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
    pub fn on_message1<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        (association, pmk): (&RsnSupplicantAssociation, &Pmk),
        supplicant_nonce: SupplicantNonce,
        engines: &mut E,
    ) -> Result<(), RsnConnectedSupplicantError<E::Stop>> {
        let refused = |error| Err(RsnConnectedSupplicantError::Renewal(error));
        if key.key_info().descriptor_version() != association.akm.key_descriptor_version() {
            return refused(RsnStateError::UnsupportedDescriptorVersion);
        }
        if key.message() != crate::EapolKeyMessage::PairwiseMessage1 {
            return refused(RsnStateError::UnsupportedMessage);
        }
        if key.nonce().is_zero() {
            return refused(RsnStateError::ZeroNonce);
        }
        if key.replay_counter() <= self.replay_counter() {
            return refused(RsnStateError::StaleReplayCounter);
        }
        let mut supplicant_nonce = supplicant_nonce.get();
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
            keyed: association
                .keyed(key, supplicant_nonce, pmk, engines)
                .map_err(RsnConnectedSupplicantError::Engine)?,
            supplicant_nonce,
        };
        Ok(())
    }

    /// The Message 2 that is owed in `association`, to be written where it goes from: the answer to the last
    /// Message 1 of the renewal under way. `None` when none is.
    pub fn message2<'k>(
        &'k self,
        association: &'k RsnSupplicantAssociation,
    ) -> Option<RsnSigned<'k>> {
        match &self.renewal {
            Renewal::Keyed {
                keyed,
                supplicant_nonce,
            } => Some(association.message2(keyed, *supplicant_nonce)),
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

    /// Authenticate a Message 3 in the network `name`, the SSID of the station's Association Request. One of the renewal under way gives its keys
    /// ([`RsnConnectedMessage3::Renewed`]); any other is the completed handshake's again
    /// and produces no pairwise work: its group keys are taken while the installed PTK
    /// and its frontiers stay.
    ///
    /// One under a counter that was used is dropped, an exact repeat too, before its MIC is
    /// computed (IEEE Std 802.11-2024, 12.7.2, field d), and 12.7.6.4): an authenticator that
    /// repeats itself counts on, and a recorded frame draws no answer.
    ///
    /// # Errors
    ///
    /// It is refused, or it is the authenticator's and brings no keys ([`Self::group_keys`]).
    pub fn on_message3<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        (association, name): (&RsnSupplicantAssociation, &[u8]),
        engines: &mut E,
    ) -> Result<RsnConnectedMessage3, RsnConnectedSupplicantError<E::Stop>> {
        if let Renewal::Keyed { keyed, .. } = &self.renewal
            && key.nonce() == keyed.authenticator_nonce
        {
            if key.replay_counter() <= self.frontier {
                return Err(RsnConnectedSupplicantError::StaleReplayCounter);
            }
            let renewal = renewed(association, (key, name), keyed, engines)?;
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
        self.group_keys(KeysOf::Message3(name), key, association, engines)
            .map(RsnConnectedMessage3::Again)
    }

    /// Take a Group Message 1: its keys to install, and the Group Message 2 that is owed. One under a counter
    /// that was used is dropped, as [`Self::on_message3`]'s.
    ///
    /// # Errors
    ///
    /// It is refused, or it is the authenticator's and brings no keys ([`Self::group_keys`]).
    pub fn on_group_message1<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        association: &RsnSupplicantAssociation,
        engines: &mut E,
    ) -> Result<RsnGroupKeyInstallRequest, RsnConnectedSupplicantError<E::Stop>> {
        if key.key_info().descriptor_version()
            != self.key_confirmation.akm().key_descriptor_version()
        {
            return Err(RsnConnectedSupplicantError::UnsupportedDescriptorVersion);
        }
        if key.message() != crate::EapolKeyMessage::GroupMessage1 {
            return Err(RsnConnectedSupplicantError::UnsupportedMessage);
        }
        self.group_keys(KeysOf::GroupMessage1, key, association, engines)
    }

    /// Verify the message `key` and take its group keys, all in one step over `engines`.
    ///
    /// **The replay frontier is this message as its MIC verifies, whatever its key data is.** One whose key
    /// data does not unwrap or parse draws no answer and leaves nothing else behind, and does not come again
    /// under its counter: an authenticator that hears no answer counts on.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.7.2, field d): a supplicant ignores a counter "smaller than or equal to
    /// any received in a valid message", and its own moves once the MIC is found valid.
    fn group_keys<E: Engines>(
        &mut self,
        of: KeysOf<'_>,
        key: EapolKeyFrame<'_>,
        association: &RsnSupplicantAssociation,
        engines: &mut E,
    ) -> Result<RsnGroupKeyInstallRequest, RsnConnectedSupplicantError<E::Stop>> {
        let replay_counter = key.replay_counter();
        if replay_counter <= self.frontier {
            return Err(RsnConnectedSupplicantError::StaleReplayCounter);
        }
        key.verify_mic_with_confirmation_key(&self.key_confirmation, engines)
            .map_err(|failure| match failure {
                MicFailure::Mismatch => RsnConnectedSupplicantError::InvalidMic,
                MicFailure::Engine(error) => RsnConnectedSupplicantError::Engine(error),
            })?;
        self.frontier = replay_counter;
        if !key.key_info().encrypted_key_data() || key.key_data().is_empty() {
            return Err(RsnConnectedSupplicantError::MissingEncryptedKeyData);
        }
        // The step's own place for the key data, lent to the unwrap.
        let mut buffer = RsnKeyData::new();
        let plain = unwrap_key_data(engines, &self.key_encryption, key.key_data(), &mut buffer)
            .map_err(KeyDataError::into_connected)?;
        let (keys, response) = match of {
            KeysOf::Message3(name) => (
                association.message3_keys(plain, name, engines)?,
                RsnStaAnswer::Message4(replay_counter),
            ),
            KeysOf::GroupMessage1 => (
                parse_group_gtk_key_data(plain, association.group_management)?,
                RsnStaAnswer::GroupMessage2(replay_counter),
            ),
        };
        Ok(group_install(key, keys, response))
    }
}

/// The message that brings group keys to a connected station.
#[derive(Clone, Copy)]
enum KeysOf<'n> {
    /// The completed handshake's again, in the network of this name.
    Message3(&'n [u8]),
    GroupMessage1,
}

/// The `keys` of the message `key` to install, and its answer.
fn group_install(
    key: EapolKeyFrame<'_>,
    RsnGroupKeys {
        gtk, igtk, bigtk, ..
    }: RsnGroupKeys,
    response: RsnStaAnswer,
) -> RsnGroupKeyInstallRequest {
    RsnGroupKeyInstallRequest {
        replay_counter: key.replay_counter(),
        group: RsnKeyInstall::group(&gtk, key.key_receive_sequence()),
        igtk,
        bigtk,
        response,
    }
}

/// The longest elements of a station's Association Request that Message 2 echoes, its RSN Selection behind them.
const OWN_CAPACITY: usize = SELECTED_SECURITY_IES_CAPACITY + RSN_SELECTION_LEN;
/// The longest that a scan's record holds of an access point's.
const ANNOUNCED_CAPACITY: usize = RSN_IE_CAPACITY + RSNXE_CAPACITY;

/// What an association fixes for each of its four-way handshakes: the first,
/// and those that renew its pairwise key.
///
/// It lies in one place from the association to its end, and each step of a handshake ([`RsnStaHandshake`]) or of the
/// connected station ([`RsnConnectedSupplicant`]) is lent it, as it is lent the PMK. One that is lent another finds
/// no MIC right.
pub struct RsnSupplicantAssociation {
    akm: Akm,
    local: Eui48,
    authenticator: Eui48,
    /// The station's Association RSN element and RSNXE, which Message 2
    /// echoes.
    association_security_ies: OwnedAssociationSecurityIes<OWN_CAPACITY>,
    /// The access point's, which Message 3's key data must repeat.
    announced: OwnedParameters,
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

/// [`AnnouncedParameters`], kept.
enum OwnedParameters {
    Plain(OwnedAssociationSecurityIes<ANNOUNCED_CAPACITY>),
    Overridden {
        digest: RsnParametersDigest,
        taken: RsnVariant,
    },
}

impl OwnedParameters {
    fn of(announced: AnnouncedParameters<'_>) -> Result<Self, RsnFrameError> {
        Ok(match announced {
            AnnouncedParameters::Plain { rsn_ie, rsnxe } => {
                Self::Plain(OwnedAssociationSecurityIes::try_copy(rsn_ie, rsnxe)?)
            }
            AnnouncedParameters::Overridden { digest, taken } => Self::Overridden { digest, taken },
        })
    }

    fn get(&self) -> AnnouncedParameters<'_> {
        match self {
            Self::Plain(elements) => AnnouncedParameters::Plain {
                rsn_ie: elements.rsn_ie(),
                rsnxe: elements.rsnxe(),
            },
            Self::Overridden { digest, taken } => AnnouncedParameters::Overridden {
                digest: *digest,
                taken: *taken,
            },
        }
    }
}

impl RsnSupplicantAssociation {
    /// What `association` fixes, copied.
    ///
    /// # Errors
    ///
    /// An element of either side is none, or the two do not fit.
    pub fn of(association: RsnStaAssociation<'_>) -> Result<Self, RsnFrameError> {
        let RsnStaAssociation {
            local,
            authenticator,
            akm,
            group_management,
            own_elements,
            announced,
        } = association;
        let own = OwnedAssociationSecurityIes::try_copy_bytes(own_elements)?;
        Ok(Self {
            akm,
            local,
            authenticator,
            association_security_ies: match announced {
                AnnouncedParameters::Plain { .. } => own,
                AnnouncedParameters::Overridden { taken, .. } => own.selecting(taken)?,
            },
            announced: OwnedParameters::of(announced)?,
            group_management,
        })
    }

    /// The group management cipher, when the association protects its
    /// management frames.
    pub const fn group_management(&self) -> Option<GroupManagementCipher> {
        self.group_management
    }

    /// What the Message 1 `key` begins.
    fn keyed<E: Engines>(
        &self,
        key: EapolKeyFrame<'_>,
        supplicant_nonce: Nonce,
        pmk: &Pmk,
        engines: &mut E,
    ) -> Result<Keyed, E::Stop> {
        Ok(Keyed {
            ptk: pmk.derive_ptk(
                self.akm,
                PtkContext {
                    authenticator_address: self.authenticator,
                    supplicant_address: self.local,
                    authenticator_nonce: key.nonce(),
                    supplicant_nonce,
                },
                engines,
            )?,
            authenticator_nonce: key.nonce(),
            message1_replay: key.replay_counter(),
            message1_secure: SecureBit::of(key.key_info()),
        })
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
    /// parse it, all on `engines`. It changes nothing. Its caller compared its counter with the last
    /// that was verified: the Message 1's proves nothing.
    fn message3<E: Engines>(
        &self,
        (key, name): (EapolKeyFrame<'_>, &[u8]),
        keyed: &Keyed,
        engines: &mut E,
    ) -> Result<RsnGroupKeys, Message3Refused<E::Stop>> {
        check_message3_fields(self.akm, key, &keyed.authenticator_nonce)?;
        match key.check_mic(&keyed.ptk, engines) {
            Ok(()) => {}
            // A forged Message 3 is refused and stores nothing; the real one
            // may still come.
            Err(MicFailure::Mismatch) => return Err(RsnStateError::InvalidMic.into()),
            Err(MicFailure::Engine(error)) => {
                return Err(Message3Refused::Refused(RsnStaError::Engine(error)));
            }
        }
        // The step's own place for the key data, lent to the unwrap.
        let mut buffer = RsnKeyData::new();
        let plain = unwrap_key_data(engines, keyed.ptk.kek(), key.key_data(), &mut buffer)
            .map_err(|error| Message3Refused::End(error.into_end()))?;
        self.message3_keys(plain, name, engines).map_err(|error| {
            Message3Refused::End(match error {
                KeyDataUnread::Frame(error) => RsnStaEnd::KeyData(error),
                KeyDataUnread::Engine(stop) => RsnStaEnd::Engine(stop),
            })
        })
    }

    /// The keys of a Message 3's key data `plain`, which repeats what the access point announced and, where both
    /// sides said so in their RSNXE, names the network `name` that the station asked for (IEEE Std 802.11-2024, 12.7.6.6).
    /// The station says it behind an access point that did, so its own element tells of both.
    fn message3_keys<E: Engines>(
        &self,
        plain: &[u8],
        name: &[u8],
        engines: &mut E,
    ) -> Result<RsnGroupKeys, KeyDataUnread<E::Stop>> {
        let keys = parse_gtk_key_data(plain, self.announced.get(), self.group_management, engines)?;
        let own = rsnx_capabilities(self.association_security_ies.rsnxe());
        if own.is_some_and(|own| own.ssid_protection()) {
            is_named(plain, name).map_err(KeyDataUnread::Frame)?;
        }
        Ok(keys)
    }
}

/// The association that a station's handshake is of: what was chosen as it was asked for, and what each side
/// said of itself.
#[derive(Clone, Copy, Debug)]
pub struct RsnStaAssociation<'a> {
    pub local: Eui48,
    pub authenticator: Eui48,
    pub akm: Akm,
    /// Present exactly when both protect their management frames.
    pub group_management: Option<GroupManagementCipher>,
    /// The RSN element and the RSNXE of the station's Association Request.
    pub own_elements: &'a [u8],
    /// What the access point's beacon said.
    pub announced: AnnouncedParameters<'a>,
}

/// One station's four-way handshake with the access point it associated
/// with: a sum by phase whose steps run the handshake's cryptography in
/// place, over the engines each step is lent.
pub struct RsnStaHandshake {
    supplicant_nonce: Nonce,
    phase: Phase,
}

/// What exists in each phase.
enum Phase {
    /// No Message 1 was accepted.
    AwaitingMessage1,
    /// A Message 1 was accepted: its PTK, which its Message 3 verifies under, and whether its Message 2 is
    /// still to go.
    AwaitingMessage3 { keyed: Keyed, message2: Say },
    /// Message 3 verified, and its keys went to whoever installs them.
    ///
    /// **Nothing of the PTK is left here, and no message is taken.** The SNonce is the handshake's, so a
    /// recorded Message 3 would verify behind any Message 1, and a second time the same pairwise key would
    /// be installed, its packet numbers at zero.
    Over,
}

/// Whether a message is still to go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Say {
    Owed,
    Said,
}

/// The Message 2 that a handshake owes.
#[must_use = "send it, or it stays owed"]
pub struct RsnOwedMessage2<'h> {
    association: &'h RsnSupplicantAssociation,
    supplicant_nonce: Nonce,
    keyed: &'h Keyed,
    say: &'h mut Say,
}

impl RsnOwedMessage2<'_> {
    /// The message, to be written where it goes from.
    pub fn message(&self) -> RsnSigned<'_> {
        self.association.message2(self.keyed, self.supplicant_nonce)
    }

    /// It went, or is not to go: the access point says its Message 1 again when it wants another.
    pub fn said(self) {
        *self.say = Say::Said;
    }
}

impl RsnStaHandshake {
    /// A handshake of an association, by a nonce of its own.
    pub fn new(supplicant_nonce: SupplicantNonce) -> Self {
        Self {
            supplicant_nonce: supplicant_nonce.get(),
            phase: Phase::AwaitingMessage1,
        }
    }

    /// Take one EAPOL-Key frame of the access point of `association` with its
    /// `pmk` in the network `name`, the SSID of its Association Request.
    ///
    /// A Message 1 derives the PTK in the same step, and Message 2 is owed. A
    /// Message 3 has its MIC verified and its key data unwrapped and parsed on `engines`, all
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
    pub fn on_eapol<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        (association, pmk, name): (&RsnSupplicantAssociation, &Pmk, &[u8]),
        engines: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        if key.key_info().descriptor_version() != association.akm.key_descriptor_version() {
            return Err(RsnStaError::Rejected(
                RsnStateError::UnsupportedDescriptorVersion,
            ));
        }
        match key.message() {
            crate::EapolKeyMessage::PairwiseMessage1 => {
                self.on_message1(key, (association, pmk), engines)
            }
            crate::EapolKeyMessage::PairwiseMessage3 => {
                self.on_message3((key, name), (association, pmk), engines)
            }
            _ => Err(RsnStaError::Rejected(RsnStateError::UnsupportedMessage)),
        }
    }

    /// The Message 2 that is owed in `association`: the answer to the Message 1 that was taken last. `None` when none is.
    pub fn owed<'h>(
        &'h mut self,
        association: &'h RsnSupplicantAssociation,
    ) -> Option<RsnOwedMessage2<'h>> {
        match &mut self.phase {
            Phase::AwaitingMessage3 {
                keyed,
                message2: say @ Say::Owed,
            } => Some(RsnOwedMessage2 {
                association,
                supplicant_nonce: self.supplicant_nonce,
                keyed,
                say,
            }),
            Phase::AwaitingMessage1
            | Phase::AwaitingMessage3 {
                message2: Say::Said,
                ..
            }
            | Phase::Over => None,
        }
    }

    fn on_message1<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        (association, pmk): (&RsnSupplicantAssociation, &Pmk),
        engines: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        if key.nonce().is_zero() {
            return Err(RsnStaError::Rejected(RsnStateError::ZeroNonce));
        }
        match &mut self.phase {
            // A repeat of the accepted Message 1: Message 2 again.
            Phase::AwaitingMessage3 { keyed, message2 }
                if key.replay_counter() == keyed.message1_replay
                    && key.nonce() == keyed.authenticator_nonce =>
            {
                *message2 = Say::Owed;
            }
            phase @ (Phase::AwaitingMessage1 | Phase::AwaitingMessage3 { .. }) => {
                *phase = Phase::AwaitingMessage3 {
                    keyed: association
                        .keyed(key, self.supplicant_nonce, pmk, engines)
                        .map_err(RsnStaError::Engine)?,
                    message2: Say::Owed,
                };
            }
            Phase::Over => return Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage)),
        }
        Ok(RsnStaEapol::Answer)
    }

    fn on_message3<E: Engines>(
        &mut self,
        (key, name): (EapolKeyFrame<'_>, &[u8]),
        (association, pmk): (&RsnSupplicantAssociation, &Pmk),
        engines: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        let Phase::AwaitingMessage3 { keyed, .. } = &self.phase else {
            return Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage));
        };
        if key.nonce().is_zero() {
            return Err(RsnStaError::Rejected(RsnStateError::ZeroNonce));
        }
        // Of another Message 1 than the last that was answered: its own ANonce gives its key.
        let of_another = (key.nonce() != keyed.authenticator_nonce)
            .then(|| association.keyed(key, self.supplicant_nonce, pmk, engines))
            .transpose()
            .map_err(RsnStaError::Engine)?;
        let keyed = of_another.as_ref().unwrap_or(keyed);
        let answered = match association.message3((key, name), keyed, engines) {
            Ok(group) => {
                let (key_confirmation, key_encryption) = keyed.ptk.connected_keys();
                RsnStaEapol::Connected(RsnStaConnected {
                    supplicant: RsnConnectedSupplicant {
                        key_confirmation,
                        key_encryption,
                        completed_message3: RsnCompletedMessage3::capture(key),
                        frontier: key.replay_counter(),
                        renewal: Renewal::None,
                    },
                    keys: pairwise_keys(association, &keyed.ptk, key, group),
                })
            }
            Err(Message3Refused::Refused(error)) => return Err(error),
            Err(Message3Refused::End(end)) => RsnStaEapol::End(end),
        };
        self.phase = Phase::Over;
        Ok(answered)
    }
}

/// The keys and Message 4 of the Message 3 `key`, which ends the renewal
/// `keyed` began.
fn renewed<E: Engines>(
    association: &RsnSupplicantAssociation,
    (key, name): (EapolKeyFrame<'_>, &[u8]),
    keyed: &Keyed,
    engines: &mut E,
) -> Result<RsnPairwiseKeys, RsnConnectedSupplicantError<E::Stop>> {
    match association.message3((key, name), keyed, engines) {
        Ok(group) => Ok(pairwise_keys(association, &keyed.ptk, key, group)),
        Err(Message3Refused::Refused(error)) => Err(error.into()),
        Err(Message3Refused::End(end)) => Err(RsnConnectedSupplicantError::RenewalEnded(end)),
    }
}

/// The pairwise key of `ptk` and the group keys of the verified Message 3 `key`, to install, with the
/// Message 4 that is owed.
fn pairwise_keys(
    association: &RsnSupplicantAssociation,
    ptk: &Ptk,
    key: EapolKeyFrame<'_>,
    group: RsnGroupKeys,
) -> RsnPairwiseKeys {
    let response = RsnStaAnswer::Message4(key.replay_counter());
    let transition = match association.akm {
        Akm::Sae => group.transition,
        Akm::Psk | Akm::PskSha256 => PersonalTransition::Unsaid,
    };
    RsnPairwiseKeys {
        transition,
        pairwise: RsnKeyInstall::pairwise(association.authenticator, ptk),
        group: group_install(key, group, response),
    }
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
