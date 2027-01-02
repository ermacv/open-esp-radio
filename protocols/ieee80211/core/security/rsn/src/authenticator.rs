//! Allocation-free RSN authenticator: one station's four-way handshake as
//! one machine, the counterpart of [`crate::supplicant`].
//!
//! [`RsnApHandshake`] is a sum by phase whose steps run the handshake's
//! cryptography in place, over the engines each step is lent: the PTK's
//! derivation from the association's PMK, Message 2's and Message 4's MIC,
//! the binding of the station's exact Association security IEs, and the wrap
//! and MIC of Message 3. The PMK is lent to the step too: the machine keeps
//! none. A message is built when it goes ([`RsnApHandshake::message`]), so
//! Message 3 carries the group keys' packet numbers of that moment, a repeat
//! as the first. The access point keeps its peer table, the response windows'
//! timing, the group keys and the Message 3 key data it advertises, and
//! transmission. Of a handshake that ended [`RsnApConnected`] keeps what a later Group Message 1 takes.
//! The SAE side of an access point is [`crate::sae::responder`].
//!
//! Received EAPOL reaches this module; nothing here panics on it.

use crate::crypto::{Kek, RsnKeyConfirmationKey};
use crate::{
    Akm, AssociationSecurityBinding, EapolKeyFrame, EapolKeyMessage, Pmk, Ptk, PtkContext,
    frames::{RsnPlainKeyData, RsnSigned, RsnUnwritten, group_message1, message1, message3},
    nonce::FreshNonce,
    state::RsnStateError,
};
use crate::{AkmKeys, MicFailure};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_modes::rfc3394::{self, KeyWrapError};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData;
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::eapol::{EapolEncodeError, Nonce, ReplayCounter, pmkid_kde};
use oer_protocols_ieee80211_wire::security::Pmkid;
use oer_protocols_ieee80211_wire::security::overriding::is_reader;

/// How many built transmissions of one handshake message stay awaited.
///
/// Every Message 1 and Message 3, a repeat included, takes a new counter
/// that is never handed out again. Only a transmission whose frame was built
/// enters the history of awaited answers; a counter whose frame failed to
/// build stays spent, is not awaited and evicts nothing. An answer to any of
/// the latest `RSN_AP_REPLAY_WINDOW` built transmissions completes the step,
/// so a repeat never invalidates an earlier frame the station may already
/// have answered. The history closes when the step completes. hostapd keeps
/// a bounded history of expected counters the same way
/// (`src/ap/wpa_auth.c`, `wpa_replay_counter_valid`).
pub const RSN_AP_REPLAY_WINDOW: usize = 4;

/// The replay counters of one step's built transmissions; the oldest is
/// replaced once all slots hold one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AwaitedAnswers {
    counters: [ReplayCounter; RSN_AP_REPLAY_WINDOW],
    filled: Length<RSN_AP_REPLAY_WINDOW>,
    /// Where the next one goes.
    next: Index<RSN_AP_REPLAY_WINDOW>,
}

impl AwaitedAnswers {
    /// The history of a step none of whose messages was built.
    const NONE: Self = Self {
        counters: [ReplayCounter::ZERO; RSN_AP_REPLAY_WINDOW],
        filled: Length::ZERO,
        next: Index::constant::<0>(),
    };

    fn contains(&self, counter: ReplayCounter) -> bool {
        self.filled.prefix(&self.counters).contains(&counter)
    }

    fn record(&mut self, counter: ReplayCounter) {
        *self.next.slot(&mut self.counters) = counter;
        self.filled = self.filled.increment();
        self.next = self.next.advance(1);
    }
}

/// Why a received EAPOL-Key frame was refused; the handshake is as it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnApError<S> {
    /// The frame was refused on admission: unsupported, stale or otherwise
    /// unauthenticated peer input, local to that peer.
    Rejected(RsnStateError),
    /// An engine stopped.
    Engine(S),
}

/// Why a message was not built. Its replay counter stays spent and is not
/// awaited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnApUnbuilt<S> {
    /// An engine stopped: the message may be built again later.
    Engine(S),
    /// The key data cannot be wrapped, or its place has no room for the message: no later build
    /// differs.
    KeyData,
}

impl<S> From<RsnUnwritten<S>> for RsnApUnbuilt<S> {
    fn from(error: RsnUnwritten<S>) -> Self {
        match error {
            RsnUnwritten::Encode(_) => Self::KeyData,
            RsnUnwritten::Engine(stop) => Self::Engine(stop),
        }
    }
}

impl<S> From<KeyWrapError<S>> for RsnApUnbuilt<S> {
    fn from(error: KeyWrapError<S>) -> Self {
        match error {
            KeyWrapError::InvalidLength => Self::KeyData,
            KeyWrapError::Engine(stop) => Self::Engine(stop),
        }
    }
}

/// What Message 3 carries beside its PTK: the key data the access point
/// advertises and, as its Key RSC, the last packet number the installed GTK
/// in it has handed out.
pub struct Message3Material<'a, const K: usize> {
    pub key_data: &'a RsnPlainKeyData<K>,
    pub group_packet_number: CcmpPacketNumber,
}

/// What a received EAPOL-Key frame did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnApEapol {
    /// Nothing: a frame the handshake ignores (a forged one, a repeat).
    None,
    /// A verified Message 2: the PTK is derived ([`RsnApHandshake::ptk`]),
    /// and Message 3 is the message to send.
    Keyed,
    /// A verified Message 4: the peer is authorized, and the handshake has
    /// nothing more to do.
    Authorized,
    /// The authenticated Message 2 names other security elements than the
    /// association: the handshake ends, its holder drops it and
    /// deauthenticates the peer.
    SecurityIesMismatch,
}

/// What an association's PMK is made by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnApSuite {
    /// The network's passphrase.
    Psk,
    /// The same, with a handshake by SHA-256.
    PskSha256,
    /// The station's SAE exchange: the PMKID names the PMK.
    Sae(Pmkid),
}

impl RsnApSuite {
    /// Its authentication and key management suite.
    pub const fn akm(self) -> Akm {
        match self {
            Self::Psk => Akm::Psk,
            Self::PskSha256 => Akm::PskSha256,
            Self::Sae(_) => Akm::Sae,
        }
    }
}

/// One station's four-way handshake.
pub struct RsnApHandshake {
    suite: RsnApSuite,
    authenticator: Eui48,
    supplicant: Eui48,
    authenticator_nonce: Nonce,
    /// The last replay counter handed out; none is handed out twice.
    last_counter: ReplayCounter,
    /// The answers awaited to the phase's message.
    awaited: AwaitedAnswers,
    phase: Phase,
}

/// What exists in each phase.
enum Phase {
    /// Message 1 is the message to send; Message 2 is awaited once it is
    /// built.
    Unkeyed { binding: AssociationSecurityBinding },
    /// Message 2 verified: Message 3 is the message to send, and Message 4
    /// is awaited once it is built.
    Keyed {
        ptk: Ptk,
        overriding: ReadsOverriding,
    },
}

/// Whether the client reads the elements that override an access point's RSN element, as its SNonce says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadsOverriding {
    Yes,
    No,
}

/// The message a handshake sends now, each repeat included: the one whose
/// answer it awaits.
pub enum RsnApMessage<'h> {
    Message1(Message1<'h>),
    Message3(Message3<'h>),
}

/// Message 1, to build.
pub struct Message1<'h> {
    handshake: &'h mut RsnApHandshake,
}

/// Message 3, to build under the PTK of the verified Message 2.
pub struct Message3<'h> {
    akm: Akm,
    authenticator_nonce: Nonce,
    last_counter: &'h mut ReplayCounter,
    awaited: &'h mut AwaitedAnswers,
    ptk: &'h Ptk,
    overriding: ReadsOverriding,
}

impl RsnApHandshake {
    /// The handshake of an accepted association, before its Message 1:
    /// `binding` commits it to the association's security IEs.
    pub fn new(
        suite: RsnApSuite,
        authenticator: Eui48,
        supplicant: Eui48,
        authenticator_nonce: FreshNonce,
        binding: AssociationSecurityBinding,
    ) -> Self {
        Self {
            suite,
            authenticator,
            supplicant,
            authenticator_nonce: authenticator_nonce.get(),
            last_counter: ReplayCounter::ZERO,
            awaited: AwaitedAnswers::NONE,
            phase: Phase::Unkeyed { binding },
        }
    }

    pub const fn akm(&self) -> Akm {
        self.suite.akm()
    }

    /// The PTK of the verified Message 2.
    pub const fn ptk(&self) -> Option<&Ptk> {
        match &self.phase {
            Phase::Keyed { ptk, .. } => Some(ptk),
            Phase::Unkeyed { .. } => None,
        }
    }

    /// The message to send now, or again: Message 1 until a Message 2
    /// verifies, Message 3 after it.
    pub fn message(&mut self) -> RsnApMessage<'_> {
        let Self {
            suite,
            authenticator_nonce,
            last_counter,
            awaited,
            phase: Phase::Keyed { ptk, overriding },
            ..
        } = self
        else {
            return RsnApMessage::Message1(Message1 { handshake: self });
        };
        RsnApMessage::Message3(Message3 {
            akm: suite.akm(),
            authenticator_nonce: *authenticator_nonce,
            last_counter,
            awaited,
            ptk,
            overriding: *overriding,
        })
    }

    /// Advance through Message 2 or Message 4 of the station with the association's `pmk`.
    ///
    /// A Message 2 derives the PTK and verifies its MIC; only then may its
    /// Key Data, the station's security IEs, decide the outcome, and a
    /// mismatch ends the handshake. A forged frame changes nothing.
    ///
    /// # Errors
    ///
    /// The frame was refused on admission or the engine stopped; the
    /// handshake is as it was.
    pub fn on_eapol<E: Engines>(
        &mut self,
        pmk: &Pmk,
        key: EapolKeyFrame<'_>,
        engines: &mut E,
    ) -> Result<RsnApEapol, RsnApError<E::Stop>> {
        if key.key_info().descriptor_version() != self.akm().key_descriptor_version() {
            return Err(RsnApError::Rejected(
                RsnStateError::UnsupportedDescriptorVersion,
            ));
        }
        match key.message() {
            EapolKeyMessage::PairwiseMessage2 => self.on_message2(pmk, key, engines),
            EapolKeyMessage::PairwiseMessage4 => self.on_message4(key, engines),
            _ => Err(RsnApError::Rejected(RsnStateError::UnsupportedMessage)),
        }
    }

    fn on_message2<E: Engines>(
        &mut self,
        pmk: &Pmk,
        key: EapolKeyFrame<'_>,
        engines: &mut E,
    ) -> Result<RsnApEapol, RsnApError<E::Stop>> {
        let Phase::Unkeyed { binding } = &self.phase else {
            // Its replay counter and SNonce are public and authenticate no
            // repeated Message 2: Message 3's repeat answers it on its
            // timer, never an unverified frame.
            return Ok(RsnApEapol::None);
        };
        if !self.awaited.contains(key.replay_counter()) {
            return Err(RsnApError::Rejected(RsnStateError::ReplayCounterMismatch));
        }
        let supplicant_nonce = key.nonce();
        if supplicant_nonce.is_zero() {
            return Err(RsnApError::Rejected(RsnStateError::ZeroNonce));
        }
        let ptk = pmk
            .derive_ptk(
                self.akm(),
                PtkContext {
                    authenticator_address: self.authenticator,
                    supplicant_address: self.supplicant,
                    authenticator_nonce: self.authenticator_nonce,
                    supplicant_nonce,
                },
                engines,
            )
            .map_err(RsnApError::Engine)?;
        match key.check_mic(&ptk, engines) {
            Ok(()) => {}
            // A spoofed Message 2 is ignored; the peer may send it again.
            Err(MicFailure::Mismatch) => return Ok(RsnApEapol::None),
            Err(MicFailure::Engine(error)) => return Err(RsnApError::Engine(error)),
        }
        // The association commitment is an authenticated semantic binding:
        // attacker-controlled Key Data decides nothing until this exact
        // Message 2 has passed its PTK-derived MIC.
        if !binding
            .matches(pmk, key.key_data(), engines)
            .map_err(RsnApError::Engine)?
        {
            return Ok(RsnApEapol::SecurityIesMismatch);
        }
        self.awaited = AwaitedAnswers::NONE;
        self.phase = Phase::Keyed {
            ptk,
            overriding: if is_reader(&supplicant_nonce) {
                ReadsOverriding::Yes
            } else {
                ReadsOverriding::No
            },
        };
        Ok(RsnApEapol::Keyed)
    }

    fn on_message4<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        engines: &mut E,
    ) -> Result<RsnApEapol, RsnApError<E::Stop>> {
        let Phase::Keyed { ptk, .. } = &self.phase else {
            return Err(RsnApError::Rejected(RsnStateError::UnexpectedMessage));
        };
        if !self.awaited.contains(key.replay_counter()) {
            return Err(RsnApError::Rejected(RsnStateError::ReplayCounterMismatch));
        }
        match key.check_mic(ptk, engines) {
            Ok(()) => Ok(RsnApEapol::Authorized),
            // A forged Message 4 is ignored; a valid repeat still authorizes.
            Err(MicFailure::Mismatch) => Ok(RsnApEapol::None),
            Err(MicFailure::Engine(error)) => Err(RsnApError::Engine(error)),
        }
    }
}

/// Take the counter after `last`: spent from here on, whether or not the
/// frame it is taken for is built.
const fn take_counter(last: &mut ReplayCounter) -> ReplayCounter {
    *last = last.next();
    *last
}

impl Message1<'_> {
    /// Write it into the front of `place` under the next replay counter: the message. A Message 2
    /// may answer it or any earlier one of the window.
    ///
    /// # Errors
    ///
    /// `place` has no room for it: its counter stays spent and is not awaited.
    pub fn write(self, place: &mut [u8]) -> Result<&mut [u8], EapolEncodeError> {
        let Self { handshake } = self;
        let counter = take_counter(&mut handshake.last_counter);
        // SOURCE: ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
        // `components/wpa_supplicant/src/ap/wpa_auth.c`
        // (`SM_STATE(WPA_PTK, PTKSTART)`: the PMKID KDE of an SAE
        // association, and none of a PSK's).
        let kde = match &handshake.suite {
            RsnApSuite::Psk | RsnApSuite::PskSha256 => None,
            RsnApSuite::Sae(pmkid) => Some(pmkid_kde(pmkid)),
        };
        let message = message1(
            handshake.suite.akm(),
            counter,
            handshake.authenticator_nonce,
            kde.as_ref().map_or(&[], |kde| &kde[..]),
        )
        .encode(place)?;
        handshake.awaited.record(counter);
        Ok(message)
    }
}

impl Message3<'_> {
    /// By which the client joins.
    pub const fn akm(&self) -> Akm {
        self.akm
    }

    /// Whether the message is to have every element of the access point's RSN parameters: a client that
    /// does not read those that override may stumble over them (Wi-Fi Alliance, WPA3 Specification 4.0,
    /// 15.3).
    pub const fn reads_overriding(&self) -> ReadsOverriding {
        self.overriding
    }

    /// The pairwise key, for its installation, which goes before the
    /// message.
    pub const fn pairwise_key(&self) -> Ccmp128Key {
        self.ptk.install_key()
    }

    /// Write it into the front of `place` under the next replay counter: `material`'s key data
    /// wrapped under the KEK and the message's MIC, both on `engines`. A Message 4 may
    /// answer it or any earlier one of the window.
    ///
    /// # Errors
    ///
    /// It was not built: its counter stays spent and is not awaited, and an
    /// earlier Message 3 stays so.
    pub fn write<'p, const K: usize, E: Engines>(
        self,
        material: &Message3Material<'_, K>,
        place: &'p mut [u8],
        engines: &mut E,
    ) -> Result<&'p mut [u8], RsnApUnbuilt<E::Stop>> {
        let Self {
            akm,
            authenticator_nonce,
            last_counter,
            awaited,
            ptk,
            ..
        } = self;
        let counter = take_counter(last_counter);
        // The step's own place for the key data, lent to the wrap.
        let mut buffer = RsnKeyData::new();
        let wrapped = buffer
            .plaintext(material.key_data.as_bytes())
            .map_err(|_| RsnApUnbuilt::KeyData)?;
        rfc3394::wrap(engines.aes(), ptk.kek().aes_key(), wrapped)?;
        let message = RsnSigned {
            fields: message3(
                akm,
                counter,
                authenticator_nonce,
                material.group_packet_number.receive_sequence(),
                wrapped,
            ),
            akm: ptk.akm(),
            kck: ptk.kck(),
        }
        .write(place, engines)?;
        awaited.record(counter);
        Ok(message)
    }
}

/// What an access point keeps of a client whose handshake ended, to tell it of a new group key
/// (IEEE Std 802.11-2024, 12.7.7): the keys that sign and wrap, and the counters. The pairwise key is
/// with who installed it.
pub struct RsnApConnected {
    confirmation: RsnKeyConfirmationKey,
    encryption: Kek,
    /// The last replay counter handed out, the handshake's among them.
    last_counter: ReplayCounter,
    /// The answers awaited to the present exchange's message.
    awaited: AwaitedAnswers,
}

impl RsnApHandshake {
    /// What is kept of it behind its Message 4; `None` before its Message 2.
    pub fn connected(&self) -> Option<RsnApConnected> {
        let (confirmation, encryption) = self.ptk()?.connected_keys();
        Some(RsnApConnected {
            confirmation,
            encryption,
            last_counter: self.last_counter,
            awaited: AwaitedAnswers::NONE,
        })
    }
}

impl RsnApConnected {
    /// Another key is told from here on: no answer to a message that brought the one before is awaited.
    pub const fn begins(&mut self) {
        self.awaited = AwaitedAnswers::NONE;
    }

    /// Write the Group Message 1 that brings `material`'s keys into the front of `place`, under the next replay counter,
    /// each repeat under one of its own: the message. A Group Message 2 may answer it or any earlier one of
    /// the window.
    ///
    /// # Errors
    ///
    /// It was not built: its counter stays spent and is not awaited, and an earlier one stays so.
    pub fn group_message1<'p, const K: usize, E: Engines>(
        &mut self,
        material: &Message3Material<'_, K>,
        place: &'p mut [u8],
        engines: &mut E,
    ) -> Result<&'p mut [u8], RsnApUnbuilt<E::Stop>> {
        let counter = take_counter(&mut self.last_counter);
        let akm = self.confirmation.akm();
        let mut buffer = RsnKeyData::new();
        let wrapped = buffer
            .plaintext(material.key_data.as_bytes())
            .map_err(|_| RsnApUnbuilt::KeyData)?;
        rfc3394::wrap(engines.aes(), self.encryption.aes_key(), wrapped)?;
        let message = RsnSigned {
            fields: group_message1(
                akm,
                counter,
                material.group_packet_number.receive_sequence(),
                wrapped,
            ),
            akm,
            kck: self.confirmation.kck(),
        }
        .write(place, engines)?;
        self.awaited.record(counter);
        Ok(message)
    }

    /// Whether `key`, which the client sent under its pairwise key, answers a Group Message 1 of the present exchange.
    ///
    /// # Errors
    ///
    /// It is none, it answers none that is awaited, or its MIC does not verify; or the engine stopped.
    pub fn on_group_message2<E: Engines>(
        &self,
        key: EapolKeyFrame<'_>,
        engines: &mut E,
    ) -> Result<(), RsnApError<E::Stop>> {
        let refused = |why| Err(RsnApError::Rejected(why));
        if key.key_info().descriptor_version() != self.confirmation.akm().key_descriptor_version() {
            return refused(RsnStateError::UnsupportedDescriptorVersion);
        }
        if key.message() != EapolKeyMessage::GroupMessage2 {
            return refused(RsnStateError::UnsupportedMessage);
        }
        if !self.awaited.contains(key.replay_counter()) {
            return refused(RsnStateError::ReplayCounterMismatch);
        }
        match key.verify_mic_with_confirmation_key(&self.confirmation, engines) {
            Ok(()) => Ok(()),
            Err(MicFailure::Mismatch) => refused(RsnStateError::InvalidMic),
            Err(MicFailure::Engine(stop)) => Err(RsnApError::Engine(stop)),
        }
    }
}

#[cfg(test)]
mod tests;
