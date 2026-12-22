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
//! The two deadlines bound the access point's silence: 4000 ms from the
//! hand-out of our Commit to the access point's, and 2000 ms from the hand-out
//! of our Confirm to its. A repeated Commit extends nothing. While the station
//! computes no deadline runs, since the engine bounds its own operation: what
//! takes long is ours, and no word about the access point.
//!
//! SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_sta.o]::sta_auth_sae`
//! and the SAE branch of `ieee80211_sta_new_state`; ESP-IDF
//! `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/esp_supplicant/src/esp_wpa3.c`.

use oer_portable_crypto::curve::{Completion, Operation};
use oer_portable_crypto::random::RandomSource;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::{
    Progress, SaeCredential, SaeFailure,
};
use oer_protocols_ieee80211_core_security_rsn::sae::station::{
    SaeCommitted, SaeCommitting, SaeComputing, SaeKeying, StationAsker,
};
use oer_protocols_ieee80211_core_security_rsn::sae::{SaeError, SaeKeys};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::management::AuthenticationTransaction;
use oer_protocols_ieee80211_wire::sae::{
    SAE_COMMIT_LEN, SAE_CONFIRM_LEN, SaeCommitValues, anti_clogging_token,
};
use oer_protocols_ieee80211_wire::security::Pmkid;
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::station::{parse_sae_authentication, parse_sta_disconnect};
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};

pub const STA_SAE_COMMIT_TIMEOUT: Duration = Duration::from_secs(4);
pub const STA_SAE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(2);
pub const STA_SAE_TOKEN_CAPACITY: usize = 64;
pub const STA_SAE_BODY_CAPACITY: usize = SAE_COMMIT_LEN + 3 + STA_SAE_TOKEN_CAPACITY;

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
    DeadlineOverflow,
    PeerDisconnect {
        kind: StaPeerDisconnectKind,
        reason_code: ReasonCode,
    },
    Rejected {
        status_code: StatusCode,
    },
    Protocol(SaeError),
    TokenTooLong,
    /// The curve engine stopped: a fault of the station's own, which says
    /// nothing of the access point or of the password.
    EngineStopped,
    /// The nonces gave no number for the Commit: a fault of the station's
    /// own too.
    NoRandom,
    /// A completion was not of the operation that was asked, which its type
    /// excludes ([`SaeFailure::AnotherAnswer`]).
    AnotherAnswer,
}

impl From<SaeFailure> for StaSaeFailure {
    fn from(failure: SaeFailure) -> Self {
        match failure {
            SaeFailure::EngineStopped => Self::EngineStopped,
            SaeFailure::PointOffCurve => Self::Protocol(SaeError::InvalidElement),
            SaeFailure::InfiniteSecret => Self::Protocol(SaeError::InfiniteSecret),
            SaeFailure::NoPasswordElement => Self::Protocol(SaeError::NoPasswordElement),
            SaeFailure::NoRandom => Self::NoRandom,
            SaeFailure::AnotherAnswer => Self::AnotherAnswer,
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
    /// Our Commit is computed.
    Committing(SaeCommitting),
    Committed(SaeCommitted, CommitFrame),
    /// The access point's Commit came: the keys of both are computed.
    Keying(SaeKeying, Early),
    Confirming(SaeKeys, ConfirmFrame),
    /// The exchange is over while its operation is on its way: it has no
    /// secret, and the completion says nothing.
    Abandoned,
    /// The exchange is over: it owes nothing, takes nothing and has no
    /// secret.
    Over,
}

/// One SAE exchange of the station. It changes where it lies; neither failure
/// nor success leaves a usable one behind.
pub struct StaSaeAuthentication {
    local: OwnAddress,
    bssid: Bssid,
    pwe: SaePwe,
    phase: Phase,
}

impl core::fmt::Debug for StaSaeAuthentication {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StaSaeAuthentication")
            .field("deadline", &self.next_deadline())
            .finish_non_exhaustive()
    }
}

impl StaSaeAuthentication {
    /// Begin the exchange with `bssid`: its first operation is owed.
    ///
    /// # Errors
    ///
    /// The password gives no element.
    pub fn new(
        local: OwnAddress,
        bssid: Bssid,
        credential: &SaeCredential,
        pwe: SaePwe,
    ) -> Result<Self, StaSaeFailure> {
        Ok(Self {
            local,
            bssid,
            pwe,
            phase: Phase::Committing(SaeCommitting::new(
                credential,
                pwe,
                local.get(),
                bssid.get(),
            )?),
        })
    }

    /// Until when the access point's frame is awaited, if one is.
    pub const fn next_deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Committed(_, CommitFrame::Awaited(until) | CommitFrame::Again(until, _))
            | Phase::Confirming(_, ConfirmFrame::Awaited(until)) => Some(*until),
            Phase::Committing(_)
            | Phase::Committed(_, CommitFrame::First)
            | Phase::Keying(..)
            | Phase::Confirming(_, ConfirmFrame::Owed(_) | ConfirmFrame::Answered(_))
            | Phase::Abandoned
            | Phase::Over => None,
        }
    }

    /// Where the exchange's operation stands, while it computes.
    pub fn computing(&self) -> Option<SaeComputing> {
        match &self.phase {
            Phase::Committing(committing) => Some(committing.computing()),
            Phase::Keying(keying, _) => Some(keying.computing()),
            Phase::Abandoned => Some(SaeComputing::Out),
            Phase::Committed(..) | Phase::Confirming(..) | Phase::Over => None,
        }
    }

    /// The next operation, handed out; `None` while one is out and while
    /// nothing is computed.
    pub fn operation<'a>(
        &'a mut self,
        credential: &'a SaeCredential,
    ) -> Option<Operation<'a, StationAsker>> {
        match &mut self.phase {
            Phase::Committing(committing) => committing.operation(credential),
            Phase::Keying(keying, _) => keying.operation(),
            Phase::Committed(..) | Phase::Confirming(..) | Phase::Abandoned | Phase::Over => None,
        }
    }

    /// The operation that was out ended. Our Commit draws its numbers from
    /// `random`.
    pub fn completed<R: RandomSource>(
        &mut self,
        completion: Completion<StationAsker>,
        credential: &SaeCredential,
        random: &mut R,
    ) -> StaSaeEvent {
        let next = match core::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Committing(committing) => committing
                .completed(completion, credential, random)
                .map(|progress| match progress {
                    Progress::Next(committing) => Phase::Committing(committing),
                    Progress::Done(committed) => Phase::Committed(committed, CommitFrame::First),
                }),
            Phase::Keying(keying, early) => {
                keying.completed(completion).map(|progress| match progress {
                    Progress::Next(keying) => Phase::Keying(keying, early),
                    Progress::Done(keys) => Phase::Confirming(keys, ConfirmFrame::Owed(early)),
                })
            }
            Phase::Abandoned => Ok(Phase::Over),
            // Nothing of this exchange was out.
            other @ (Phase::Committed(..) | Phase::Confirming(..) | Phase::Over) => Ok(other),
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
            Phase::Committing(_)
            | Phase::Committed(_, CommitFrame::Awaited(_))
            | Phase::Keying(..)
            | Phase::Confirming(_, ConfirmFrame::Awaited(_) | ConfirmFrame::Answered(_))
            | Phase::Abandoned
            | Phase::Over => false,
        }
    }

    /// The frame that is to go, handed out at `now`; `None` while none is.
    /// Its answer is awaited from here on.
    ///
    /// # Errors
    ///
    /// The exchange is over.
    pub fn transmission(
        &mut self,
        now: Instant,
    ) -> Option<Result<StaSaeTransmission, StaSaeFailure>> {
        let pwe = self.pwe;
        let transmission = match &mut self.phase {
            Phase::Committed(committed, frame) => {
                let (until, token) = match core::mem::replace(frame, CommitFrame::First) {
                    CommitFrame::First => (now.checked_add(STA_SAE_COMMIT_TIMEOUT), None),
                    CommitFrame::Again(until, token) => (Some(until), Some(token)),
                    awaited @ CommitFrame::Awaited(_) => {
                        *frame = awaited;
                        return None;
                    }
                };
                match until {
                    Some(until) => {
                        *frame = CommitFrame::Awaited(until);
                        encode_commit(committed.values(), pwe, token.as_deref())
                    }
                    None => Err(StaSaeFailure::DeadlineOverflow),
                }
            }
            Phase::Confirming(keys, frame @ ConfirmFrame::Owed(Early::None)) => {
                match now.checked_add(STA_SAE_CONFIRM_TIMEOUT) {
                    Some(until) => {
                        *frame = ConfirmFrame::Awaited(until);
                        encode_confirm(keys)
                    }
                    None => Err(StaSaeFailure::DeadlineOverflow),
                }
            }
            Phase::Confirming(keys, frame) => {
                let &mut ConfirmFrame::Owed(Early::Came(theirs)) = frame else {
                    return None;
                };
                *frame = ConfirmFrame::Answered(theirs);
                encode_confirm(keys)
            }
            Phase::Committing(_) | Phase::Keying(..) | Phase::Abandoned | Phase::Over => {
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
    pub fn observe_management_frame(&mut self, frame: &[u8], now: Instant) -> StaSaeEvent {
        if let failed @ StaSaeEvent::Failed(_) = self.on_deadline(now) {
            return failed;
        }
        if matches!(
            self.phase,
            Phase::Committing(_)
                | Phase::Committed(_, CommitFrame::First)
                | Phase::Abandoned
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
                self.receive_commit(frame.status_code, frame.body)
            }
            (
                AuthenticationTransaction::SAE_CONFIRM,
                Phase::Confirming(_, ConfirmFrame::Awaited(_)),
            ) => self.receive_confirm(frame.status_code, frame.body),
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
    pub fn read_early(&mut self) -> StaSaeEvent {
        match self.phase {
            Phase::Confirming(_, ConfirmFrame::Answered(theirs)) => {
                self.receive_confirm(StatusCode::SUCCESS, &theirs)
            }
            Phase::Committing(_)
            | Phase::Committed(..)
            | Phase::Keying(..)
            | Phase::Confirming(..)
            | Phase::Abandoned
            | Phase::Over => StaSaeEvent::Going,
        }
    }

    /// The exchange is over for `reason`; an operation on its way is not.
    fn fail(&mut self, reason: StaSaeFailure) -> StaSaeEvent {
        self.phase = match self.computing() {
            Some(SaeComputing::Out) => Phase::Abandoned,
            Some(SaeComputing::Owed) | None => Phase::Over,
        };
        StaSaeEvent::Failed(reason)
    }

    fn receive_commit(&mut self, status: StatusCode, body: &[u8]) -> StaSaeEvent {
        let (committed, frame) = match core::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Committed(committed, frame) => (committed, frame),
            other @ (Phase::Committing(_)
            | Phase::Keying(..)
            | Phase::Confirming(..)
            | Phase::Abandoned
            | Phase::Over) => {
                self.phase = other;
                return StaSaeEvent::Going;
            }
        };
        if status == StatusCode::ANTI_CLOGGING_TOKEN_REQUIRED {
            let token = match anti_clogging_token(body, self.pwe) {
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
        if status != commit_status(self.pwe) {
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
        let claim = SaeCommitValues::parse(body, self.pwe)
            .map_err(SaeError::from)
            .and_then(|peer| committed.offered(peer));
        match claim {
            Ok(claim) => {
                self.phase = Phase::Keying(committed.keying(claim), Early::None);
                StaSaeEvent::Going
            }
            Err(SaeError::Reflection) => {
                self.phase = Phase::Committed(committed, frame);
                StaSaeEvent::Going
            }
            Err(error) => StaSaeEvent::Failed(StaSaeFailure::Protocol(error)),
        }
    }

    fn receive_confirm(&mut self, status_code: StatusCode, body: &[u8]) -> StaSaeEvent {
        if status_code != StatusCode::SUCCESS {
            return self.fail(StaSaeFailure::Rejected { status_code });
        }
        let Phase::Confirming(keys, _) = &self.phase else {
            return StaSaeEvent::Going;
        };
        let event = match keys.verify_peer_confirm(body) {
            Ok(_) => StaSaeEvent::Authenticated(StaSaePmk {
                pmk: keys.pmk().duplicate(),
                pmkid: keys.pmkid(),
            }),
            Err(error) => StaSaeEvent::Failed(StaSaeFailure::Protocol(error)),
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
    pwe: SaePwe,
    token: Option<&[u8]>,
) -> Result<StaSaeTransmission, StaSaeFailure> {
    let mut bytes = [0; STA_SAE_BODY_CAPACITY];
    let length = commit
        .encode(token, pwe, &mut bytes)
        .map_err(|error| StaSaeFailure::Protocol(error.into()))?;
    let body = heapless::Vec::from_slice(
        bytes
            .split_at_checked(length)
            .ok_or(StaSaeFailure::Protocol(SaeError::Malformed))?
            .0,
    )
    .map_err(|_| StaSaeFailure::Protocol(SaeError::Malformed))?;
    Ok(StaSaeTransmission {
        transaction: AuthenticationTransaction::SAE_COMMIT,
        status_code: commit_status(pwe),
        body,
    })
}

fn encode_confirm(keys: &SaeKeys) -> Result<StaSaeTransmission, StaSaeFailure> {
    Ok(StaSaeTransmission {
        transaction: AuthenticationTransaction::SAE_CONFIRM,
        status_code: StatusCode::SUCCESS,
        body: heapless::Vec::from_slice(&keys.own_confirm(1))
            .map_err(|_| StaSaeFailure::Protocol(SaeError::Malformed))?,
    })
}

#[cfg(test)]
pub(crate) mod peer;
#[cfg(test)]
mod tests;
