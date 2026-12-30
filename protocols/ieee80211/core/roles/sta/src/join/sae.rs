//! SAE Authentication of a WPA3-Personal association.
//!
//! The station computes its SAE Commit, sends it and waits for the access
//! point's; it then computes the keys of both, sends its Confirm and waits
//! for the access point's, which authenticates both peers and yields the PMK.
//! An access point may send its Confirm with its Commit, or before it has ours:
//! such a one is kept, the last that came, and looked at once ours went. An
//! anti-clogging refusal (status 76) makes the station repeat the same
//! Commit with the access point's token. There are no retransmissions inside
//! one exchange.
//!
//! # Computing
//!
//! No step computes a point: the exchange asks a curve engine for one
//! operation at a time ([`StaSaeAuthentication::operation`]) and goes on with
//! its completion. An engine that stops ends the exchange with a reason of its
//! own, [`StaSaeFailure::EngineStopped`], and nothing is asked again.
//!
//! # Time
//!
//! The two deadlines of [`StaSaePolicy`] bound the access point's silence, from the
//! hand-out of our Commit to the access point's, and from the hand-out
//! of our Confirm to its. A repeated Commit extends nothing. While the station
//! computes no deadline runs, since the engine bounds its own operation: what
//! takes long is ours, and no word about the access point.
//!
//! SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_sta.o]::sta_auth_sae`
//! and the SAE branch of `ieee80211_sta_new_state`; ESP-IDF
//! `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/esp_supplicant/src/esp_wpa3.c`.

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::{
    Progress, SaeCredential, SaeFailure, StoppedEngine,
};
use oer_protocols_ieee80211_core_security_rsn::sae::station::{
    SaeCommitted, SaeCommitting, SaeComputing, SaeKeying, StationAsker,
};
use oer_protocols_ieee80211_core_security_rsn::sae::{
    SAE_PASSWORD_IDENTIFIER_MAX_LEN, SaeError, SaeKeys, SaePasswordIdentifier, SaeUnread,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::management::AuthenticationTransaction;
use oer_protocols_ieee80211_wire::sae::{
    SAE_COMMIT_LEN, SAE_CONFIRM_LEN, SaeCommitBeside, SaeCommitValues, SaeOfferedCommit,
    anti_clogging_token,
};
use oer_protocols_ieee80211_wire::security::Pmkid;
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::station::{parse_sae_authentication, parse_sta_disconnect};
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};

/// How long an SAE exchange waits for the access point, the application's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaSaePolicy {
    /// From the hand-out of our Commit to the access point's.
    pub commit: NonZeroDuration,
    /// From the hand-out of our Confirm to the access point's.
    pub confirm: NonZeroDuration,
}

pub const STA_SAE_TOKEN_CAPACITY: usize = 64;
/// Our longest Commit: its values, the identifier of the password and the token that was asked for, each of the two
/// behind the three octets of its element.
pub const STA_SAE_BODY_CAPACITY: usize =
    SAE_COMMIT_LEN + 3 + SAE_PASSWORD_IDENTIFIER_MAX_LEN + 3 + STA_SAE_TOKEN_CAPACITY;

/// The body of one Authentication frame, made when the frame goes.
#[derive(Debug, Eq, PartialEq)]
#[must_use]
pub struct StaSaeTransmission {
    pub transaction: AuthenticationTransaction,
    pub status_code: StatusCode,
    body: heapless::Vec<u8, STA_SAE_BODY_CAPACITY>,
}

impl StaSaeTransmission {
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// Successful authentication transfers the zeroizing PMK to the association.
#[must_use]
pub struct StaSaePmk {
    pub pmk: Pmk,
    pub pmkid: Pmkid,
}

impl core::fmt::Debug for StaSaePmk {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("StaSaePmk(<redacted>)")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaPeerDisconnectKind {
    Disassociation,
    Deauthentication,
}
impl From<oer_protocols_ieee80211_wire::station::StaDisconnectKind> for StaPeerDisconnectKind {
    fn from(value: oer_protocols_ieee80211_wire::station::StaDisconnectKind) -> Self {
        use oer_protocols_ieee80211_wire::station::StaDisconnectKind as C;
        match value {
            C::Disassociation => Self::Disassociation,
            C::Deauthentication => Self::Deauthentication,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaSaeFailure {
    Timeout,
    PeerDisconnect {
        kind: StaPeerDisconnectKind,
        reason_code: ReasonCode,
    },
    Rejected {
        status_code: StatusCode,
    },
    Protocol(SaeError),
    /// The access point's Commit names another password than ours, or none where ours has a name.
    AnotherPassword,
    TokenTooLong,
    /// An engine stopped: a fault of the station's own, which says
    /// nothing of the access point or of the password.
    EngineStopped(StoppedEngine),
    /// The nonces gave no number for the Commit: a fault of the station's
    /// own too.
    NoRandom,
}

impl From<SaeFailure> for StaSaeFailure {
    fn from(failure: SaeFailure) -> Self {
        match failure {
            SaeFailure::EngineStopped(engine) => Self::EngineStopped(engine),
            SaeFailure::PointOffCurve => Self::Protocol(SaeError::InvalidElement),
            SaeFailure::InfiniteSecret => Self::Protocol(SaeError::InfiniteSecret),
            SaeFailure::NoPasswordElement => Self::Protocol(SaeError::NoPasswordElement),
            SaeFailure::NoRandom => Self::NoRandom,
        }
    }
}

impl From<SaeUnread> for StaSaeFailure {
    fn from(unread: SaeUnread) -> Self {
        match unread {
            SaeUnread::Refused(error) => Self::Protocol(error),
            SaeUnread::EngineStopped => Self::EngineStopped(StoppedEngine::Hash),
        }
    }
}

/// What an input made of the exchange.
#[derive(Debug)]
#[must_use]
pub enum StaSaeEvent {
    /// It goes on, changed or not: ask what it owes.
    Going,
    /// Both sides are authenticated, and the exchange is over.
    Authenticated(StaSaePmk),
    /// The exchange is over.
    Failed(StaSaeFailure),
}

/// An access point's anti-clogging token.
type Token = heapless::Vec<u8, STA_SAE_TOKEN_CAPACITY>;

/// Where the frame of our Commit stands.
enum CommitFrame {
    /// The first one goes.
    First,
    /// It went, and the access point's Commit is awaited until then.
    Awaited(Instant),
    /// Another one goes, with the token the access point asked for.
    Again(Instant, Token),
}

/// The access point's Confirm, before ours went.
#[derive(Clone, Copy)]
enum Early {
    None,
    /// It came, the last of them, and is unread: ours goes first.
    Came([u8; SAE_CONFIRM_LEN]),
}

/// Where the frame of our Confirm stands.
#[derive(Clone, Copy)]
enum ConfirmFrame {
    Owed(Early),
    /// It went, and the access point's Confirm is awaited until then.
    Awaited(Instant),
    /// It went, and the access point's is here to be read.
    Answered([u8; SAE_CONFIRM_LEN]),
}

enum Phase {
    /// Nothing is computed yet: the first step that is lent the engines begins with this credential
    /// ([`StaSaeAuthentication::begin`]).
    Begins(SaeCredential),
    /// Our Commit is computed, of the credential: a copy, for it is the exchange's as long as it needs
    /// one, whatever becomes of the profile, and is erased with this phase.
    Committing(SaeCommitting, SaeCredential),
    Committed(SaeCommitted, CommitFrame),
    /// The access point's Commit came: the keys of both are computed.
    Keying(SaeKeying, Early),
    Confirming(SaeKeys, ConfirmFrame),
    /// The exchange is over: it owes nothing, takes nothing and has no
    /// secret. The completion of an operation that was on its way says nothing.
    Over,
}

/// One SAE exchange of the station. It changes where it lies; neither failure
/// nor success leaves a usable one behind.
pub struct StaSaeAuthentication {
    local: OwnAddress,
    bssid: Bssid,
    method: StaSaeMethod,
    phase: Phase,
}

/// By what the password element is made, and what our Commit says of the password.
pub enum StaSaeMethod {
    HuntingAndPecking,
    /// With the identifier of the password, where the network has several.
    HashToElement(Option<SaePasswordIdentifier>),
}

impl StaSaeMethod {
    const fn pwe(&self) -> SaePwe {
        match self {
            Self::HuntingAndPecking => SaePwe::HuntingAndPecking,
            Self::HashToElement(_) => SaePwe::HashToElement,
        }
    }

    fn identifier(&self) -> Option<&[u8]> {
        match self {
            Self::HuntingAndPecking | Self::HashToElement(None) => None,
            Self::HashToElement(Some(identifier)) => Some(identifier.as_bytes()),
        }
    }
}

impl StaSaeAuthentication {
    /// The exchange with `bssid`, which [`Self::begin`] begins.
    pub fn new(
        local: OwnAddress,
        bssid: Bssid,
        credential: &SaeCredential,
        method: StaSaeMethod,
    ) -> Self {
        Self {
            local,
            bssid,
            method,
            phase: Phase::Begins(credential.duplicate()),
        }
    }

    /// Begin our Commit, whose first operation is owed then. One that began is as it was.
    pub fn begin<E: Engines>(&mut self, engines: &mut E) -> StaSaeEvent {
        if !matches!(self.phase, Phase::Begins(_)) {
            return StaSaeEvent::Going;
        }
        let Phase::Begins(credential) = core::mem::replace(&mut self.phase, Phase::Over) else {
            return StaSaeEvent::Going;
        };
        let between = (self.local.get(), self.bssid.get());
        match SaeCommitting::new(&credential, self.method.pwe(), between, engines) {
            Ok(committing) => {
                self.phase = Phase::Committing(committing, credential);
                StaSaeEvent::Going
            }
            Err(failure) => StaSaeEvent::Failed(failure.into()),
        }
    }

    /// Until when the access point's frame is awaited, if one is.
    pub const fn next_deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Committed(_, CommitFrame::Awaited(until) | CommitFrame::Again(until, _))
            | Phase::Confirming(_, ConfirmFrame::Awaited(until)) => Some(*until),
            Phase::Begins(_)
            | Phase::Committing(..)
            | Phase::Committed(_, CommitFrame::First)
            | Phase::Keying(..)
            | Phase::Confirming(_, ConfirmFrame::Owed(_) | ConfirmFrame::Answered(_))
            | Phase::Over => None,
        }
    }

    /// Where the exchange's operation stands, while it computes.
    pub fn computing(&self) -> Option<SaeComputing> {
        match &self.phase {
            Phase::Committing(committing, _) => Some(committing.computing()),
            Phase::Keying(keying, _) => Some(keying.computing()),
            Phase::Begins(_) | Phase::Committed(..) | Phase::Confirming(..) | Phase::Over => None,
        }
    }

    /// The next operation, handed out; `None` while one is out and while
    /// nothing is computed.
    pub fn operation(&mut self) -> Option<Operation<'_, StationAsker>> {
        match &mut self.phase {
            Phase::Committing(committing, credential) => committing.operation(credential),
            Phase::Keying(keying, _) => keying.operation(),
            Phase::Begins(_) | Phase::Committed(..) | Phase::Confirming(..) | Phase::Over => None,
        }
    }

    /// The operation that was out ended. Our Commit draws its numbers from
    /// `random`.
    pub fn completed<E: Engines, R: RandomSource>(
        &mut self,
        completion: Completion<StationAsker>,
        (engines, random): (&mut E, &mut R),
    ) -> StaSaeEvent {
        let next = match core::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Committing(committing, credential) => committing
                .completed(completion, &credential, (engines, random))
                .map(|progress| match progress {
                    Progress::Next(committing) => Phase::Committing(committing, credential),
                    Progress::Done(committed) => Phase::Committed(committed, CommitFrame::First),
                }),
            Phase::Keying(keying, early) => {
                keying
                    .completed(completion, engines)
                    .map(|progress| match progress {
                        Progress::Next(keying) => Phase::Keying(keying, early),
                        Progress::Done(keys) => Phase::Confirming(keys, ConfirmFrame::Owed(early)),
                    })
            }
            // Nothing of this exchange was out.
            other @ (Phase::Begins(_)
            | Phase::Committed(..)
            | Phase::Confirming(..)
            | Phase::Over) => Ok(other),
        };
        match next {
            Ok(phase) => {
                self.phase = phase;
                StaSaeEvent::Going
            }
            Err(failure) => StaSaeEvent::Failed(failure.into()),
        }
    }

    /// Whether a frame of the exchange is to go.
    pub(crate) const fn owes_frame(&self) -> bool {
        match &self.phase {
            Phase::Committed(_, CommitFrame::First | CommitFrame::Again(..))
            | Phase::Confirming(_, ConfirmFrame::Owed(_)) => true,
            Phase::Begins(_)
            | Phase::Committing(..)
            | Phase::Committed(_, CommitFrame::Awaited(_))
            | Phase::Keying(..)
            | Phase::Confirming(_, ConfirmFrame::Awaited(_) | ConfirmFrame::Answered(_))
            | Phase::Over => false,
        }
    }

    /// The frame that is to go, handed out at `now`; `None` while none is.
    /// Its answer is awaited from here on.
    ///
    /// # Errors
    ///
    /// The exchange is over.
    pub fn transmission<E: Engines>(
        &mut self,
        now: Instant,
        policy: &StaSaePolicy,
        engines: &mut E,
    ) -> Option<Result<StaSaeTransmission, StaSaeFailure>> {
        let method = &self.method;
        let transmission = match &mut self.phase {
            Phase::Committed(committed, frame) => {
                let (until, token) = match core::mem::replace(frame, CommitFrame::First) {
                    CommitFrame::First => (now.saturating_add(policy.commit.get()), None),
                    CommitFrame::Again(until, token) => (until, Some(token)),
                    awaited @ CommitFrame::Awaited(_) => {
                        *frame = awaited;
                        return None;
                    }
                };
                *frame = CommitFrame::Awaited(until);
                encode_commit(committed.values(), method, token.as_deref())
            }
            Phase::Confirming(keys, frame @ ConfirmFrame::Owed(Early::None)) => {
                *frame = ConfirmFrame::Awaited(now.saturating_add(policy.confirm.get()));
                encode_confirm(keys, engines)
            }
            Phase::Confirming(keys, frame) => {
                let &mut ConfirmFrame::Owed(Early::Came(theirs)) = frame else {
                    return None;
                };
                *frame = ConfirmFrame::Answered(theirs);
                encode_confirm(keys, engines)
            }
            Phase::Begins(_) | Phase::Committing(..) | Phase::Keying(..) | Phase::Over => {
                return None;
            }
        };
        if transmission.is_err() {
            self.phase = Phase::Over;
        }
        Some(transmission)
    }

    /// Take one received management frame. Until our Commit went the access
    /// point was told nothing, and nothing it sends is of this exchange.
    pub fn observe_management_frame<E: Engines>(
        &mut self,
        frame: &[u8],
        now: Instant,
        engines: &mut E,
    ) -> StaSaeEvent {
        if let failed @ StaSaeEvent::Failed(_) = self.on_deadline(now) {
            return failed;
        }
        if matches!(
            self.phase,
            Phase::Begins(_)
                | Phase::Committing(..)
                | Phase::Committed(_, CommitFrame::First)
                | Phase::Over
        ) {
            return StaSaeEvent::Going;
        }
        if let Some(disconnect) = parse_sta_disconnect(frame, self.local, self.bssid) {
            return self.fail(StaSaeFailure::PeerDisconnect {
                kind: disconnect.kind.into(),
                reason_code: disconnect.reason_code,
            });
        }
        let Some(frame) = parse_sae_authentication(frame, self.local.get(), self.bssid.get())
        else {
            return StaSaeEvent::Going;
        };
        match (frame.transaction, &mut self.phase) {
            (AuthenticationTransaction::SAE_COMMIT, Phase::Committed(..)) => {
                self.receive_commit(frame.status_code, frame.body, engines)
            }
            (
                AuthenticationTransaction::SAE_CONFIRM,
                Phase::Confirming(_, ConfirmFrame::Awaited(_)),
            ) => self.receive_confirm(frame.status_code, frame.body, engines),
            // A refusal of what was not said yet is of another exchange.
            (
                AuthenticationTransaction::SAE_CONFIRM,
                Phase::Keying(_, early) | Phase::Confirming(_, ConfirmFrame::Owed(early)),
            ) if frame.status_code == StatusCode::SUCCESS => {
                match <&[u8; SAE_CONFIRM_LEN]>::try_from(frame.body) {
                    Ok(theirs) => {
                        *early = Early::Came(*theirs);
                        StaSaeEvent::Going
                    }
                    // It is no Confirm, whatever the keys will be.
                    Err(_) => self.fail(StaSaeFailure::Protocol(SaeError::Malformed)),
                }
            }
            _ => StaSaeEvent::Going,
        }
    }

    /// Read the access point's Confirm that came before ours went, now that
    /// it did.
    pub fn read_early<E: Engines>(&mut self, engines: &mut E) -> StaSaeEvent {
        match self.phase {
            Phase::Confirming(_, ConfirmFrame::Answered(theirs)) => {
                self.receive_confirm(StatusCode::SUCCESS, &theirs, engines)
            }
            Phase::Begins(_)
            | Phase::Committing(..)
            | Phase::Committed(..)
            | Phase::Keying(..)
            | Phase::Confirming(..)
            | Phase::Over => StaSaeEvent::Going,
        }
    }

    /// The exchange is over for `reason`.
    fn fail(&mut self, reason: StaSaeFailure) -> StaSaeEvent {
        self.phase = Phase::Over;
        StaSaeEvent::Failed(reason)
    }

    fn receive_commit<E: Engines>(
        &mut self,
        status: StatusCode,
        body: &[u8],
        engines: &mut E,
    ) -> StaSaeEvent {
        let (committed, frame) = match core::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Committed(committed, frame) => (committed, frame),
            other @ (Phase::Begins(_)
            | Phase::Committing(..)
            | Phase::Keying(..)
            | Phase::Confirming(..)
            | Phase::Over) => {
                self.phase = other;
                return StaSaeEvent::Going;
            }
        };
        if status == StatusCode::ANTI_CLOGGING_TOKEN_REQUIRED {
            let token = match anti_clogging_token(body, self.method.pwe()) {
                Ok(token) => token,
                Err(error) => return StaSaeEvent::Failed(StaSaeFailure::Protocol(error.into())),
            };
            let Ok(token) = Token::from_slice(token) else {
                return StaSaeEvent::Failed(StaSaeFailure::TokenTooLong);
            };
            let frame = match frame {
                CommitFrame::First => CommitFrame::First,
                CommitFrame::Awaited(until) | CommitFrame::Again(until, _) => {
                    CommitFrame::Again(until, token)
                }
            };
            self.phase = Phase::Committed(committed, frame);
            return StaSaeEvent::Going;
        }
        if status != commit_status(self.method.pwe()) {
            return StaSaeEvent::Failed(
                if matches!(
                    status,
                    StatusCode::SUCCESS | StatusCode::SAE_HASH_TO_ELEMENT
                ) {
                    StaSaeFailure::Protocol(SaeError::Malformed)
                } else {
                    StaSaeFailure::Rejected {
                        status_code: status,
                    }
                },
            );
        }
        let peer = match SaeOfferedCommit::parse(body, self.method.pwe()) {
            Ok(peer) => peer,
            Err(error) => return StaSaeEvent::Failed(StaSaeFailure::Protocol(error.into())),
        };
        // IEEE Std 802.11-2024, 12.4.8.6.4.
        if peer.identifier != self.method.identifier() {
            return StaSaeEvent::Failed(StaSaeFailure::AnotherPassword);
        }
        let claim = committed.offered(peer, engines);
        match claim {
            Ok(claim) => {
                self.phase = Phase::Keying(committed.keying(claim), Early::None);
                StaSaeEvent::Going
            }
            Err(SaeUnread::Refused(SaeError::Reflection)) => {
                self.phase = Phase::Committed(committed, frame);
                StaSaeEvent::Going
            }
            Err(unread) => StaSaeEvent::Failed(unread.into()),
        }
    }

    fn receive_confirm<E: Engines>(
        &mut self,
        status_code: StatusCode,
        body: &[u8],
        engines: &mut E,
    ) -> StaSaeEvent {
        if status_code != StatusCode::SUCCESS {
            return self.fail(StaSaeFailure::Rejected { status_code });
        }
        let Phase::Confirming(keys, _) = &self.phase else {
            return StaSaeEvent::Going;
        };
        let event = match keys.verify_peer_confirm(body, engines) {
            Ok(_) => StaSaeEvent::Authenticated(StaSaePmk {
                pmk: keys.pmk().duplicate(),
                pmkid: keys.pmkid(),
            }),
            Err(unread) => StaSaeEvent::Failed(unread.into()),
        };
        self.phase = Phase::Over;
        event
    }

    /// The access point did not answer in time, when it is `now`.
    pub fn on_deadline(&mut self, now: Instant) -> StaSaeEvent {
        if self.next_deadline().is_some_and(|until| until <= now) {
            self.fail(StaSaeFailure::Timeout)
        } else {
            StaSaeEvent::Going
        }
    }
}

const fn commit_status(pwe: SaePwe) -> StatusCode {
    match pwe {
        SaePwe::HashToElement => StatusCode::SAE_HASH_TO_ELEMENT,
        SaePwe::HuntingAndPecking => StatusCode::SUCCESS,
    }
}

fn encode_commit(
    commit: &SaeCommitValues,
    method: &StaSaeMethod,
    token: Option<&[u8]>,
) -> Result<StaSaeTransmission, StaSaeFailure> {
    let mut bytes = [0; STA_SAE_BODY_CAPACITY];
    let beside = match method {
        StaSaeMethod::HashToElement(Some(identifier)) => SaeCommitBeside::HashToElement {
            identifier: Some(identifier.as_bytes()),
            token,
        },
        StaSaeMethod::HuntingAndPecking | StaSaeMethod::HashToElement(None) => {
            SaeCommitBeside::nameless(method.pwe(), token)
        }
    };
    let body = commit
        .encode(beside, &mut bytes)
        .map_err(|error| StaSaeFailure::Protocol(error.into()))?;
    let body = heapless::Vec::from_slice(body)
        .map_err(|_| StaSaeFailure::Protocol(SaeError::Malformed))?;
    Ok(StaSaeTransmission {
        transaction: AuthenticationTransaction::SAE_COMMIT,
        status_code: commit_status(method.pwe()),
        body,
    })
}

fn encode_confirm<E: Engines>(
    keys: &SaeKeys,
    engines: &mut E,
) -> Result<StaSaeTransmission, StaSaeFailure> {
    let confirm = keys
        .own_confirm(1, engines)
        .map_err(|_| StaSaeFailure::EngineStopped(StoppedEngine::Hash))?;
    Ok(StaSaeTransmission {
        transaction: AuthenticationTransaction::SAE_CONFIRM,
        status_code: StatusCode::SUCCESS,
        body: heapless::Vec::from_slice(&confirm)
            .map_err(|_| StaSaeFailure::Protocol(SaeError::Malformed))?,
    })
}

#[cfg(test)]
pub(crate) mod peer;
#[cfg(test)]
mod tests;
