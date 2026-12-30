//! An access point's side of SAE: the exchanges of its stations.
//!
//! [`SaeResponder`] is a sans-IO part of the access point's core. It takes
//! received SAE Authentication frames, completions of a curve engine and time,
//! and gives replies and operations; who a station is to the network is its
//! owner's. Each of `EXCHANGES` places holds one exchange ([`Exchange`]), a
//! sum by how far it is.
//!
//! # What a flood of Commits costs
//!
//! - One operation of the engine at a time, of one exchange, whatever comes.
//! - A Commit without a place: a comparison or two, and a token's two HMACs.
//!   From the policy's number of open exchanges on, or without a free place, a
//!   Commit needs a token, so its sender receives at its address.
//! - A Commit with a place: first the check of its point, before any
//!   multiplication.
//! - Places are given in the order of arrival, and the present exchange goes
//!   to its end before the next one begins.
//!
//! # A Confirm that comes early
//!
//! DEPARTURE: our Commit goes when the keys of both are there. A station
//! answers it with its Confirm as soon as its own keys are, and repeats
//! nothing: one that met our computation would be lost, and the exchange with
//! it. It costs the time both sides would compute side by side. SOURCE: the
//! vendor sends its Commit first and computes then, and a Confirm waits in its
//! task's queue meanwhile (`components/wpa_supplicant/src/ap/ieee802_11.c`,
//! `sae_sm_step`; `esp_supplicant/src/esp_wpa3.c`, `esp_wpa3_hostap_task`, of
//! the revision below). The owner's word, 2026-12-26.
//!
//! One station has our Commit before we have the keys all the same: the one that begins anew within its exchange,
//! for which the same Commit of ours serves again. The first copy may still be on its way, and the station answers it.
//! Its Confirm is kept until the keys are there and is read then ([`SaeResponder::read_early`]). One is kept,
//! the last that came. Anybody can send one, so one that does not verify says nothing to the station: the exchange
//! goes on as if none had come, and ends by its time when the station's own was the one that lost its place.
//!
//! # An engine that stops
//!
//! An operation that ends in a stop ends its exchange with status 1. Nothing
//! is computed again by itself and nothing in software: the station repeats
//! its Commit. The same where the hashes behind an operation stop. A received frame whose hash was not
//! computed is dropped ([`SaeDrop::Engine`]), and the exchange is as it was. A client that is associated keeps its association, which is
//! not an exchange's.
//!
//! An exchange that is given up while its operation is on its way
//! ([`SaeResponder::stop`]) is gone, and its place is free. The completion
//! still comes. It finds no exchange with an operation out and says nothing:
//! whoever asks the engine has the right to until then, so no exchange that
//! began since has one out.
//!
//! SOURCE: ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/src/ap/ieee802_11.c` (`handle_auth_sae`,
//! `sae_sm_step`, `use_sae_anti_clogging`) and
//! `esp_supplicant/src/esp_wpa3.c`, whose answers these are but for the
//! departures marked below.

use core::mem::MaybeUninit;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::management::AuthenticationTransaction;
use oer_protocols_ieee80211_wire::sae::access_point::{
    SaeBody, SaeCommitRefusal, SaeReceivedCommit,
};
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::sequence::SequenceControl;
use oer_protocols_ieee80211_wire::status::StatusCode;

use super::anti_clogging::{SaeTokenKey, SaeTokenPeriod, SaeTokenRefused};
use super::computation::{
    Asking, Claimed, Commits, ElementPart, KeysPart, OwnCommit, OwnPart, PeerCommit, Progress,
    SaeCredential, SaeFailure,
};
use super::{
    Eui48, Likeness, Pmk, Pmkid, SAE_CONFIRM_LEN, SAE_PRIME_LEN, SaeError, SaeKeys, SaeUnread,
    likeness,
};

/// The Send-Confirm of this side's one Confirm of an exchange.
///
/// SOURCE: IEEE Std 802.11-2024, 12.4.7.4: a counter of the Confirms sent,
/// from 1.
const SEND_CONFIRM: u16 = 1;

/// The application's numbers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaePolicy {
    /// From how many open exchanges on a Commit needs a token. The vendor's
    /// is 2, hostapd's 5.
    pub open: u8,
    /// How long an exchange awaits its Confirm, and how long an accepted one
    /// answers a repeated Confirm. The vendor keeps a station's node 15 s.
    pub kept: NonZeroDuration,
    /// A token is good in its period and in the next one.
    pub token_period: SaeTokenPeriod,
}

/// What a step is lent: the network's credential, the engines and the random source.
pub struct SaeLent<'l, E, R> {
    pub credential: &'l SaeCredential,
    pub engines: &'l mut E,
    pub random: &'l mut R,
}

/// The asker of an access point's operations.
pub struct ResponderAsker(());

/// Where the first operation of an exchange stands: whether the station's
/// element is a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Turn {
    /// The Commit came at this moment and waits for its turn.
    Since(Instant),
    Out,
}

/// Whether a frame of the exchange is still to be handed out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Say {
    Owed,
    Said,
}

/// A station's Commit that was admitted.
struct Admitted {
    peer: IndividualAddress,
    method: SaePwe,
    commit: Claimed,
    /// Our Commit, when the station has it already and repeated its own: it
    /// serves again.
    sent: Option<Sent>,
}

/// Our Commit that a station may have, while the keys with its new one are still to come.
struct Sent {
    own: OwnCommit,
    confirm: Option<EarlyConfirm>,
}

/// A station's Confirm that waits for the keys.
#[derive(Clone, Copy)]
struct EarlyConfirm {
    body: [u8; SAE_CONFIRM_LEN],
    heard: SequenceControl,
}

/// Whether a Confirm may come before the keys.
enum Early {
    /// The station has no Commit of ours, so none of its Confirms answers one.
    Never,
    /// It may have one, and none came yet.
    Awaited,
    Came(EarlyConfirm),
}

/// What is computed of an exchange whose station's element is a point.
enum Computing {
    /// Our Commit.
    Own {
        peer: IndividualAddress,
        method: SaePwe,
        commit: PeerCommit,
        part: OwnPart,
    },
    /// The keys. Our Commit is there and waits for them: a station that has
    /// it may answer at once, and its Confirm needs them.
    Keys {
        peer: IndividualAddress,
        method: SaePwe,
        commit: PeerCommit,
        own: OwnCommit,
        early: Early,
        part: KeysPart,
    },
}

impl Computing {
    const fn peer(&self) -> IndividualAddress {
        match self {
            Self::Own { peer, .. } | Self::Keys { peer, .. } => *peer,
        }
    }
}

/// What came of the Confirms of a station that is answered.
#[derive(Clone, Copy)]
enum Confirms {
    Awaited,
    /// One came before the keys and is to be read.
    Early(EarlyConfirm),
    /// One came and did not verify.
    Wrong,
}

/// One exchange, by what exists of it.
enum Exchange {
    Free,
    /// A Commit was admitted: its element is to be checked.
    Checking(Admitted, Turn),
    /// One of the later operations is owed or out.
    Computing(Computing, Asking),
    /// Both Commits and the keys are there: the Confirm is awaited.
    Committed {
        peer: IndividualAddress,
        method: SaePwe,
        own: OwnCommit,
        keys: SaeKeys,
        say: Say,
        confirms: Confirms,
        until: Instant,
    },
    /// The Confirm verified. Ours answers it again when it was not heard.
    Accepted {
        peer: IndividualAddress,
        scalar: [u8; SAE_PRIME_LEN],
        confirm: [u8; SAE_CONFIRM_LEN],
        say: Say,
        until: Instant,
    },
    /// It ended without a client: the station is told why, and the place is
    /// free.
    Refused(IndividualAddress, Refused),
}

/// Why an exchange that was admitted ended without a client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refused {
    /// Something was not computed, or its Commit repeats a value of ours: status 1 to its Commit.
    Failed,
    /// Its Confirm verified, and the access point has no place for the
    /// station: status 17 to its Confirm.
    NoPlace,
}

impl Exchange {
    const fn peer(&self) -> Option<IndividualAddress> {
        match self {
            Self::Free => None,
            Self::Checking(Admitted { peer, .. }, _)
            | Self::Committed { peer, .. }
            | Self::Accepted { peer, .. }
            | Self::Refused(peer, _) => Some(*peer),
            Self::Computing(computing, _) => Some(computing.peer()),
        }
    }

    /// Whether the exchange counts as open: it costs or cost an operation and
    /// has not ended. One whose Confirm did not verify has, for all but its own station
    /// ([`SaeResponder::receive_confirm`]).
    const fn open(&self) -> bool {
        match self {
            Self::Checking(..)
            | Self::Computing(..)
            | Self::Committed {
                confirms: Confirms::Awaited | Confirms::Early(_),
                ..
            } => true,
            Self::Free
            | Self::Committed {
                confirms: Confirms::Wrong,
                ..
            }
            | Self::Accepted { .. }
            | Self::Refused(..) => false,
        }
    }

    /// Give the exchange up.
    fn give_up(&mut self) {
        *self = Self::Free;
    }
}

/// One SAE Authentication frame to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeReply {
    pub peer: IndividualAddress,
    pub transaction: AuthenticationTransaction,
    pub status: StatusCode,
    pub body: SaeBody,
}

impl SaeReply {
    /// The refusal of the frame `transaction`, which says no more than its
    /// status.
    const fn refusal_of(
        peer: IndividualAddress,
        transaction: AuthenticationTransaction,
        status: StatusCode,
    ) -> Self {
        Self {
            peer,
            transaction,
            status,
            body: SaeBody::EMPTY,
        }
    }

    /// The refusal of a Commit.
    const fn refusal(peer: IndividualAddress, status: StatusCode, body: SaeBody) -> Self {
        Self {
            peer,
            transaction: AuthenticationTransaction::SAE_COMMIT,
            status,
            body,
        }
    }
}

/// A reply to a station that has no exchange: one at a time, a newer one is
/// dropped and its station asks again.
enum Refusal {
    None,
    Owed(SaeReply),
}

impl Refusal {
    fn owe<'r>(&mut self, reply: SaeReply) -> SaeReceived<'r> {
        match self {
            Self::Owed(_) => SaeReceived::Dropped(SaeDrop::ReplyBusy),
            Self::None => {
                *self = Self::Owed(reply);
                SaeReceived::Taken
            }
        }
    }
}

/// What ended exchanges, counted from the responder's making. Neither a stop
/// nor a wrong point says anything of a password.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SaeCounts {
    /// An engine stopped.
    pub engine_stops: u32,
    /// The station's element was no point, or one that makes no secret.
    pub bad_points: u32,
    /// The station's Confirm did not verify: another password, most often.
    pub wrong_confirms: u32,
    /// The random source gave nothing for our Commit: a fault of ours, not
    /// of the station.
    pub no_random: u32,
}

/// A station's Confirm verified: it knows the password. Its answer is the
/// owner's, who has a place for it or not. Let go, it answers nothing: the
/// station repeats its Confirm.
#[must_use = "admit the station, or say that it has no place"]
pub struct SaeProven<'r> {
    accepted: SaeAccepted,
    heard: SequenceControl,
    exchange: &'r mut Exchange,
    scalar: [u8; SAE_PRIME_LEN],
    confirm: [u8; SAE_CONFIRM_LEN],
    until: Instant,
}

impl SaeProven<'_> {
    /// The station.
    pub const fn peer(&self) -> IndividualAddress {
        self.accepted.peer
    }

    /// The Sequence Control of the frame that brought its Confirm.
    pub const fn heard(&self) -> SequenceControl {
        self.heard
    }

    /// The station is authenticated: our Confirm is owed.
    pub fn admitted(self) -> SaeAccepted {
        let Self {
            accepted,
            heard: _,
            exchange,
            scalar,
            confirm,
            until,
        } = self;
        *exchange = Exchange::Accepted {
            peer: accepted.peer,
            scalar,
            confirm,
            say: Say::Owed,
            until,
        };
        accepted
    }

    /// There is no place for the station: its exchange ends with status 17,
    /// and its keys are erased.
    pub fn no_place(self) {
        *self.exchange = Exchange::Refused(self.accepted.peer, Refused::NoPlace);
    }
}

/// What an authenticated station and the access point share now.
pub struct SaeAccepted {
    pub peer: IndividualAddress,
    pub method: SaePwe,
    pub pmk: Pmk,
    pub pmkid: Pmkid,
}

/// A received SAE Authentication frame.
#[derive(Clone, Copy, Debug)]
pub struct SaeFrame<'a> {
    pub peer: IndividualAddress,
    pub heard: SequenceControl,
    pub transaction: AuthenticationTransaction,
    pub status: StatusCode,
    pub body: &'a [u8],
}

/// What became of a received frame.
pub enum SaeReceived<'r> {
    /// It changed the exchanges, or a reply to it is owed.
    Taken,
    /// Its Confirm verified.
    Proven(SaeProven<'r>),
    Dropped(SaeDrop),
}

/// Why a received frame changed nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeDrop {
    /// It is neither a Commit nor a Confirm that proposes something: another
    /// transaction, or a refusal's status.
    NotServed,
    /// Its token is not the one its station was given.
    Token,
    /// Our own Commit came back.
    Reflected,
    /// The exchange has no use for it now.
    State,
    /// A reply to another station is owed; the sender asks again.
    ReplyBusy,
    /// The hash engine stopped: nothing is known of it, and its station repeats it.
    Engine,
}

/// The place of `EXCHANGES` exchanges, lent to a [`SaeResponder`].
pub struct SaeRoom<const EXCHANGES: usize>(MaybeUninit<[Exchange; EXCHANGES]>);

impl<const EXCHANGES: usize> SaeRoom<EXCHANGES> {
    /// The room with nothing in it.
    pub const EMPTY: Self = Self(MaybeUninit::uninit());
}

/// The exchanges of one access point.
pub struct SaeResponder<'r, const EXCHANGES: usize> {
    local: IndividualAddress,
    policy: SaePolicy,
    exchanges: Occupied<'r, [Exchange; EXCHANGES]>,
    refusal: Refusal,
    counts: SaeCounts,
    asker: ResponderAsker,
}

impl<'r, const EXCHANGES: usize> SaeResponder<'r, EXCHANGES> {
    /// The exchanges of the access point `local`, none begun, in `room`.
    pub fn new(
        room: &'r mut SaeRoom<EXCHANGES>,
        local: IndividualAddress,
        policy: SaePolicy,
    ) -> Self {
        const {
            if EXCHANGES == 0 {
                panic!("an access point that serves SAE has a place for an exchange");
            }
        }
        Self {
            local,
            policy,
            exchanges: Occupied::fill(&mut room.0, const { [const { Exchange::Free }; EXCHANGES] }),
            refusal: Refusal::None,
            counts: SaeCounts {
                engine_stops: 0,
                bad_points: 0,
                wrong_confirms: 0,
                no_random: 0,
            },
            asker: ResponderAsker(()),
        }
    }

    /// What ended exchanges until now.
    pub const fn counts(&self) -> SaeCounts {
        self.counts
    }

    /// Take one received SAE Authentication `frame`, with the key of
    /// the run's tokens.
    pub fn receive<E: Engines>(
        &mut self,
        now: Instant,
        frame: SaeFrame<'_>,
        tokens: &SaeTokenKey,
        engines: &mut E,
    ) -> SaeReceived<'_> {
        let SaeFrame {
            peer,
            heard,
            transaction,
            status,
            body,
        } = frame;
        match (transaction, status) {
            (AuthenticationTransaction::SAE_COMMIT, StatusCode::SUCCESS) => self.receive_commit(
                now,
                peer,
                SaePwe::HuntingAndPecking,
                body,
                (tokens, engines),
            ),
            (AuthenticationTransaction::SAE_COMMIT, StatusCode::SAE_HASH_TO_ELEMENT) => {
                self.receive_commit(now, peer, SaePwe::HashToElement, body, (tokens, engines))
            }
            (AuthenticationTransaction::SAE_CONFIRM, StatusCode::SUCCESS) => {
                self.receive_confirm(now, (peer, heard), body, engines)
            }
            _ => SaeReceived::Dropped(SaeDrop::NotServed),
        }
    }

    fn place_of(&self, peer: IndividualAddress) -> Option<Index<EXCHANGES>> {
        Index::every().find(|place| place.entry(&self.exchanges).peer() == Some(peer))
    }

    fn receive_commit<E: Engines>(
        &mut self,
        now: Instant,
        peer: IndividualAddress,
        method: SaePwe,
        body: &[u8],
        (tokens, engines): (&SaeTokenKey, &mut E),
    ) -> SaeReceived<'_> {
        // DEPARTURE: IEEE Std 802.11-2024, 12.4.8.6.3 has a Commit whose validation fails discarded silently,
        // where 12.4.5.4 has the authentication rejected. Ours is refused with status 1, here and where the check
        // of its point ends (`Refused::Failed`): the station learns at once that this attempt is over and does
        // not wait for its timeout. SOURCE: the vendor answers so (ESP-IDF
        // `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe` `components/wpa_supplicant/src/ap/ieee802_11.c`,
        // `handle_auth_sae`). The owner's word, 2026-12-28.
        let unspecified = SaeReply::refusal(peer, StatusCode::UNSPECIFIED_FAILURE, SaeBody::EMPTY);
        let received = match SaeReceivedCommit::parse(body, method) {
            Ok(received) => received,
            Err(SaeCommitRefusal::UnsupportedGroup(group)) => {
                return self.refusal.owe(SaeReply::refusal(
                    peer,
                    StatusCode::UNSUPPORTED_FINITE_CYCLIC_GROUP,
                    SaeBody::unsupported_group(group),
                ));
            }
            Err(SaeCommitRefusal::Unspecified) => return self.refusal.owe(unspecified),
        };
        // Ours is one password without a name (IEEE Std 802.11-2024, 12.4.5.4 and 12.4.8.6.3).
        if received.identifier.is_some() {
            return self.refusal.owe(SaeReply::refusal(
                peer,
                StatusCode::UNKNOWN_PASSWORD_IDENTIFIER,
                SaeBody::EMPTY,
            ));
        }
        let commit = match Claimed::new(received.values, received.rejected_groups, engines) {
            Ok(commit) => commit,
            Err(SaeUnread::Refused(_)) => return self.refusal.owe(unspecified),
            Err(SaeUnread::EngineStopped) => return SaeReceived::Dropped(SaeDrop::Engine),
        };
        let present = self.place_of(peer);
        // The station repeats its Commit because it did not hear ours: the
        // keys of both are there, and a Confirm to ours may be on its way.
        if let Some(place) = present
            && let Exchange::Committed {
                method: answered,
                keys,
                say,
                ..
            } = place.slot(&mut self.exchanges)
            && *answered == method
            && keys.peer == received.values
        {
            *say = Say::Owed;
            return SaeReceived::Taken;
        }
        // Our Commit that it answers, or would be answered with.
        let ours = present.and_then(|place| match place.entry(&self.exchanges) {
            Exchange::Committed { own, .. }
            | Exchange::Checking(
                Admitted {
                    sent: Some(Sent { own, .. }),
                    ..
                },
                Turn::Since(_),
            ) => Some((place, likeness(&received.values, &own.values))),
            _ => None,
        });
        match ours {
            Some((_, Likeness::Same)) => return SaeReceived::Dropped(SaeDrop::Reflected),
            // One value of the two is ours: the exchange fails. The station is told so from the
            // exchange's own place, whoever else's reply is owed.
            Some((place, Likeness::Half)) => {
                *place.slot(&mut self.exchanges) = Exchange::Refused(peer, Refused::Failed);
                return SaeReceived::Taken;
            }
            Some((_, Likeness::Another)) | None => {}
        }
        // Whether the station needs no token: it was answered already, or its
        // earlier Commit waits in the place this one takes.
        let known = match present.map(|place| place.entry(&self.exchanges)) {
            Some(Exchange::Computing(..)) => return SaeReceived::Dropped(SaeDrop::State),
            Some(Exchange::Accepted { scalar, .. }) if *scalar == received.values.scalar => {
                return self.refusal.owe(unspecified);
            }
            Some(Exchange::Checking(_, Turn::Out)) => {
                return SaeReceived::Dropped(SaeDrop::State);
            }
            Some(Exchange::Checking(_, Turn::Since(_)) | Exchange::Committed { .. }) => true,
            Some(Exchange::Accepted { .. } | Exchange::Refused(..) | Exchange::Free) | None => {
                false
            }
        };
        let period = self.policy.token_period;
        let proven = match received.token {
            Some(token) => match tokens.check(peer.get(), token, now, period, engines) {
                Ok(()) => true,
                Err(SaeTokenRefused::Wrong) => return SaeReceived::Dropped(SaeDrop::Token),
                Err(SaeTokenRefused::Engine(_)) => return SaeReceived::Dropped(SaeDrop::Engine),
            },
            None => false,
        };
        let vacant = present.or_else(|| {
            Index::every().find(|place| matches!(place.entry(&self.exchanges), Exchange::Free))
        });
        let open = self
            .exchanges
            .iter()
            .filter(|exchange| exchange.open())
            .count();
        if !known && !proven && (open >= usize::from(self.policy.open) || vacant.is_none()) {
            let Ok(token) = tokens.issue(peer.get(), now, period, engines) else {
                return SaeReceived::Dropped(SaeDrop::Engine);
            };
            return self.refusal.owe(SaeReply::refusal(
                peer,
                StatusCode::ANTI_CLOGGING_TOKEN_REQUIRED,
                SaeBody::token(&token, method),
            ));
        }
        let Some(place) = vacant.or_else(|| self.giving_way()) else {
            return self.refusal.owe(SaeReply::refusal(
                peer,
                StatusCode::DENIED_NO_MORE_STAS,
                SaeBody::EMPTY,
            ));
        };
        let exchange = place.slot(&mut self.exchanges);
        // Our Commit stands on the password element of its method.
        let sent = match core::mem::replace(exchange, Exchange::Free) {
            Exchange::Committed {
                method: earlier,
                own,
                peer: answered,
                ..
            } if earlier == method && answered == peer => Some(own),
            Exchange::Checking(earlier, _) if earlier.method == method => {
                earlier.sent.map(|sent| sent.own)
            }
            Exchange::Free
            | Exchange::Checking(..)
            | Exchange::Computing(..)
            | Exchange::Committed { .. }
            | Exchange::Accepted { .. }
            | Exchange::Refused(..) => None,
        };
        *exchange = Exchange::Checking(
            Admitted {
                peer,
                method,
                commit,
                // A Confirm to the pair before this one is of no use.
                sent: sent.map(|own| Sent { own, confirm: None }),
            },
            Turn::Since(now),
        );
        SaeReceived::Taken
    }

    /// The place a Commit with a valid token takes when none is free: that of
    /// the exchange which awaits its Confirm longest.
    ///
    /// DEPARTURE: an exchange that was answered and does not go on gives way
    /// to a station that proved its address. Otherwise as many stations as
    /// there are places keep every other one out by a Commit each. SOURCE: the
    /// vendor refuses the newcomer while its station table is full (ESP-IDF
    /// `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
    /// `components/wpa_supplicant/esp_supplicant/src/esp_wpa3.c`,
    /// `wpa3_process_rx_commit`). The owner's word, 2026-12-22.
    fn giving_way(&self) -> Option<Index<EXCHANGES>> {
        Index::every()
            .filter_map(|place| match place.entry(&self.exchanges) {
                Exchange::Committed { until, .. } => Some((*until, place)),
                Exchange::Free
                | Exchange::Checking(..)
                | Exchange::Computing(..)
                | Exchange::Accepted { .. }
                | Exchange::Refused(..) => None,
            })
            .min_by_key(|(until, _)| *until)
            .map(|(_, place)| place)
    }

    fn receive_confirm<E: Engines>(
        &mut self,
        now: Instant,
        (peer, heard): (IndividualAddress, SequenceControl),
        body: &[u8],
        engines: &mut E,
    ) -> SaeReceived<'_> {
        let Some(place) = self.place_of(peer) else {
            return SaeReceived::Dropped(SaeDrop::State);
        };
        let Self {
            policy,
            exchanges,
            refusal,
            counts,
            ..
        } = self;
        let exchange = place.slot(exchanges);
        let refused =
            |status| SaeReply::refusal_of(peer, AuthenticationTransaction::SAE_CONFIRM, status);
        match exchange {
            Exchange::Committed {
                peer,
                method,
                keys,
                confirms,
                ..
            } => match Verified::of(*peer, *method, keys, body, engines) {
                Ok(verified) => {
                    let until = now.saturating_add(policy.kept.get());
                    SaeReceived::Proven(verified.proven(exchange, heard, until))
                }
                // DEPARTURE: IEEE Std 802.11-2024, 12.4.8.6.5 ends an exchange whose Confirm does not
                // verify. Ours keeps it, and no longer counts it among the open ones. Anybody can send a
                // Confirm in the station's name, and the station's own that comes behind it still
                // verifies; and two wrong passwords do not make every newcomer ask for a token.
                // The place is kept no longer than the policy says, and with none free a newcomer needs
                // a token all the same. The owner's word, 2026-12-24.
                Err(SaeUnread::Refused(SaeError::ConfirmMismatch)) => {
                    *confirms = Confirms::Wrong;
                    counts.wrong_confirms = counts.wrong_confirms.saturating_add(1);
                    refusal.owe(refused(StatusCode::CHALLENGE_FAILURE))
                }
                // A body that is no Confirm.
                Err(SaeUnread::Refused(_)) => refusal.owe(refused(StatusCode::UNSPECIFIED_FAILURE)),
                Err(SaeUnread::EngineStopped) => SaeReceived::Dropped(SaeDrop::Engine),
            },
            // DEPARTURE: the Confirm that was sent answers every later one,
            // which is not checked and changes nothing: a station repeats its
            // Confirm because it did not hear ours. SOURCE: the vendor builds
            // another Confirm for a higher counter (ESP-IDF
            // `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
            // `components/wpa_supplicant/src/ap/ieee802_11.c`, `sae_sm_step`,
            // `SAE_ACCEPTED`). The owner's word, 2026-12-22.
            Exchange::Accepted { say, .. } => {
                *say = Say::Owed;
                SaeReceived::Taken
            }
            // The station may have our Commit, which serves again: what it answers waits for the keys.
            Exchange::Checking(
                Admitted {
                    sent: Some(Sent { confirm, .. }),
                    ..
                },
                _,
            ) => match EarlyConfirm::of(body, heard) {
                Some(came) => {
                    *confirm = Some(came);
                    SaeReceived::Taken
                }
                None => SaeReceived::Dropped(SaeDrop::State),
            },
            Exchange::Computing(
                Computing::Keys {
                    early: early @ (Early::Awaited | Early::Came(_)),
                    ..
                },
                _,
            ) => match EarlyConfirm::of(body, heard) {
                Some(came) => {
                    *early = Early::Came(came);
                    SaeReceived::Taken
                }
                None => SaeReceived::Dropped(SaeDrop::State),
            },
            // DEPARTURE: a Confirm is dropped where the station has no Commit of ours that it could answer:
            // while its first Commit is checked, while ours or the keys with it are computed, and after an
            // exchange that failed or was given up. SOURCE: the vendor
            // answers 15 to a Confirm it has no keys for (the same file,
            // `handle_auth_sae`). The owner's word, 2026-12-22.
            Exchange::Free
            | Exchange::Checking(Admitted { sent: None, .. }, _)
            | Exchange::Computing(
                Computing::Own { .. }
                | Computing::Keys {
                    early: Early::Never,
                    ..
                },
                _,
            )
            | Exchange::Refused(..) => SaeReceived::Dropped(SaeDrop::State),
        }
    }

    /// Read the Confirm that came before the keys, now that they are there: the station that it proves.
    /// One that does not verify is counted and says nothing, and so does one that a stopped engine did
    /// not read: it is as if it had not come, and the station repeats it.
    pub fn read_early<E: Engines>(
        &mut self,
        now: Instant,
        engines: &mut E,
    ) -> Option<SaeProven<'_>> {
        let place = Index::every().find(|place| {
            matches!(
                place.entry(&self.exchanges),
                Exchange::Committed {
                    confirms: Confirms::Early(_),
                    ..
                }
            )
        })?;
        let exchange = place.slot(&mut self.exchanges);
        let Exchange::Committed {
            peer,
            method,
            keys,
            confirms,
            ..
        } = exchange
        else {
            return None;
        };
        let Confirms::Early(EarlyConfirm { body, heard }) =
            core::mem::replace(confirms, Confirms::Awaited)
        else {
            return None;
        };
        match Verified::of(*peer, *method, keys, &body, engines) {
            Ok(verified) => {
                let until = now.saturating_add(self.policy.kept.get());
                Some(verified.proven(exchange, heard, until))
            }
            Err(SaeUnread::Refused(_)) => {
                self.counts.wrong_confirms = self.counts.wrong_confirms.saturating_add(1);
                None
            }
            Err(SaeUnread::EngineStopped) => {
                self.counts.engine_stops = self.counts.engine_stops.saturating_add(1);
                None
            }
        }
    }

    /// Do what time does at `now`: an exchange whose Confirm did not come
    /// ends, and so does an accepted one.
    pub fn settle(&mut self, now: Instant) {
        for exchange in self.exchanges.iter_mut() {
            if let Exchange::Committed { until, .. } | Exchange::Accepted { until, .. } = exchange
                && *until <= now
            {
                *exchange = Exchange::Free;
            }
        }
    }

    /// When [`Self::settle`] is next due.
    pub fn deadline(&self) -> Option<Instant> {
        self.exchanges
            .iter()
            .filter_map(|exchange| match exchange {
                Exchange::Committed { until, .. } | Exchange::Accepted { until, .. } => {
                    Some(*until)
                }
                Exchange::Free
                | Exchange::Checking(..)
                | Exchange::Computing(..)
                | Exchange::Refused(..) => None,
            })
            .min()
    }

    /// The next frame to send. It is said from here on: a station that does
    /// not hear it repeats its own.
    pub fn reply(&mut self) -> Option<SaeReply> {
        for exchange in self.exchanges.iter_mut() {
            match exchange {
                &mut Exchange::Refused(peer, why) => {
                    *exchange = Exchange::Free;
                    let (transaction, status) = match why {
                        Refused::Failed => (
                            AuthenticationTransaction::SAE_COMMIT,
                            StatusCode::UNSPECIFIED_FAILURE,
                        ),
                        // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::
                        // hostap_auth_open` +0x94..0xd4: 17 to an address
                        // the access point has no place for.
                        Refused::NoPlace => (
                            AuthenticationTransaction::SAE_CONFIRM,
                            StatusCode::DENIED_NO_MORE_STAS,
                        ),
                    };
                    return Some(SaeReply::refusal_of(peer, transaction, status));
                }
                Exchange::Committed {
                    peer,
                    method,
                    own,
                    say: say @ Say::Owed,
                    ..
                } => {
                    *say = Say::Said;
                    return Some(SaeReply {
                        peer: *peer,
                        transaction: AuthenticationTransaction::SAE_COMMIT,
                        // A Commit names its method by its status.
                        status: match method {
                            SaePwe::HashToElement => StatusCode::SAE_HASH_TO_ELEMENT,
                            SaePwe::HuntingAndPecking => StatusCode::SUCCESS,
                        },
                        body: SaeBody::commit(&own.values),
                    });
                }
                Exchange::Accepted {
                    peer,
                    confirm,
                    say: say @ Say::Owed,
                    ..
                } => {
                    *say = Say::Said;
                    return Some(SaeReply {
                        peer: *peer,
                        transaction: AuthenticationTransaction::SAE_CONFIRM,
                        status: StatusCode::SUCCESS,
                        body: SaeBody::confirm(confirm),
                    });
                }
                Exchange::Free
                | Exchange::Checking(..)
                | Exchange::Computing(..)
                | Exchange::Committed { .. }
                | Exchange::Accepted { .. } => {}
            }
        }
        match core::mem::replace(&mut self.refusal, Refusal::None) {
            Refusal::None => None,
            Refusal::Owed(reply) => Some(reply),
        }
    }

    /// Whether an operation of an exchange is on its way.
    pub fn computing(&self) -> bool {
        self.exchanges.iter().any(|exchange| {
            matches!(
                exchange,
                Exchange::Checking(_, Turn::Out) | Exchange::Computing(_, Asking::Out)
            )
        })
    }

    /// The moment of the Commit whose turn is next: the earliest that waits,
    /// and none while another exchange computes.
    fn turn(&self) -> Option<Instant> {
        if self
            .exchanges
            .iter()
            .any(|exchange| matches!(exchange, Exchange::Computing(..)))
        {
            return None;
        }
        self.exchanges
            .iter()
            .filter_map(|exchange| match exchange {
                Exchange::Checking(_, Turn::Since(since)) => Some(*since),
                Exchange::Free
                | Exchange::Checking(_, Turn::Out)
                | Exchange::Computing(..)
                | Exchange::Committed { .. }
                | Exchange::Accepted { .. }
                | Exchange::Refused(..) => None,
            })
            .min()
    }

    /// The next operation, `None` while one is on its way and while nobody
    /// waits. The exchange that computes goes on; without one, the Commit that
    /// waits longest begins. Whoever calls this has the right to ask the engine: the completion of an exchange
    /// that was given up has come.
    pub fn operation<'a>(
        &'a mut self,
        credential: &'a SaeCredential,
    ) -> Option<Operation<'a, ResponderAsker>> {
        if self.computing() {
            return None;
        }
        let next = self.turn();
        let Self {
            exchanges, asker, ..
        } = self;
        let asker = &*asker;
        exchanges.iter_mut().find_map(|exchange| match exchange {
            Exchange::Checking(admitted, turn) if next.map(Turn::Since) == Some(*turn) => {
                *turn = Turn::Out;
                Some(admitted.commit.operation(asker))
            }
            Exchange::Computing(computing, asking @ Asking::Owed) => {
                *asking = Asking::Out;
                Some(match computing {
                    Computing::Own { part, .. } => part.operation(asker, credential),
                    Computing::Keys {
                        part, own, commit, ..
                    } => part.operation(asker, Commits { own, peer: commit }),
                })
            }
            Exchange::Free
            | Exchange::Checking(..)
            | Exchange::Computing(..)
            | Exchange::Committed { .. }
            | Exchange::Accepted { .. }
            | Exchange::Refused(..) => None,
        })
    }

    /// The operation on its way ended: that of an exchange which was given up says nothing. Behind it a
    /// Confirm that waited for the keys is read ([`Self::read_early`]).
    pub fn completed<E: Engines, R: RandomSource>(
        &mut self,
        completion: Completion<ResponderAsker>,
        now: Instant,
        lent: SaeLent<'_, E, R>,
    ) {
        let until = now.saturating_add(self.policy.kept.get());
        let local = self.local.get();
        for exchange in self.exchanges.iter_mut() {
            let peer = exchange.peer();
            let next = match core::mem::replace(exchange, Exchange::Free) {
                Exchange::Checking(admitted, Turn::Out) => {
                    admitted.completed(completion, local, lent.credential, lent.engines)
                }
                Exchange::Computing(computing, Asking::Out) => {
                    computing.completed(completion, local, until, lent)
                }
                other => {
                    *exchange = other;
                    continue;
                }
            };
            *exchange = match next {
                Ok(next) => next,
                Err(failure) => {
                    self.counts.count(failure);
                    peer.map_or(Exchange::Free, |peer| {
                        Exchange::Refused(peer, Refused::Failed)
                    })
                }
            };
            return;
        }
    }

    /// The client `peer` is associated: it heard our Confirm, and its accepted
    /// exchange is over. Another one that it began since goes on.
    pub fn associated(&mut self, peer: IndividualAddress) {
        if let Some(place) = self.place_of(peer) {
            let exchange = place.slot(&mut self.exchanges);
            if matches!(exchange, Exchange::Accepted { .. }) {
                *exchange = Exchange::Free;
            }
        }
    }

    /// Give every exchange up, with the replies that are owed.
    pub fn stop(&mut self) {
        for exchange in self.exchanges.iter_mut() {
            exchange.give_up();
        }
        self.refusal = Refusal::None;
    }
}

impl EarlyConfirm {
    /// The Confirm `body`; `None` of what is none.
    fn of(body: &[u8], heard: SequenceControl) -> Option<Self> {
        let body = body.try_into().ok()?;
        Some(Self { body, heard })
    }
}

/// What a Confirm that verified shows.
struct Verified {
    accepted: SaeAccepted,
    scalar: [u8; SAE_PRIME_LEN],
    confirm: [u8; SAE_CONFIRM_LEN],
}

impl Verified {
    /// Read the Confirm `body` of `peer` under the `keys` of both Commits.
    fn of<E: Engines>(
        peer: IndividualAddress,
        method: SaePwe,
        keys: &SaeKeys,
        body: &[u8],
        engines: &mut E,
    ) -> Result<Self, SaeUnread> {
        keys.verify_peer_confirm(body, engines)?;
        Ok(Self {
            accepted: SaeAccepted {
                peer,
                method,
                pmk: keys.pmk().duplicate(),
                pmkid: keys.pmkid(),
            },
            scalar: keys.peer.scalar,
            confirm: keys
                .own_confirm(SEND_CONFIRM, engines)
                .map_err(|_| SaeUnread::EngineStopped)?,
        })
    }

    /// The station that it is of `exchange`, by a frame `heard`; accepted, it is kept `until`.
    fn proven(
        self,
        exchange: &mut Exchange,
        heard: SequenceControl,
        until: Instant,
    ) -> SaeProven<'_> {
        let Self {
            accepted,
            scalar,
            confirm,
        } = self;
        SaeProven {
            accepted,
            heard,
            exchange,
            scalar,
            confirm,
            until,
        }
    }
}

impl SaeCounts {
    const fn count(&mut self, failure: SaeFailure) {
        match failure {
            SaeFailure::EngineStopped(_) => {
                self.engine_stops = self.engine_stops.saturating_add(1);
            }
            SaeFailure::PointOffCurve | SaeFailure::InfiniteSecret => {
                self.bad_points = self.bad_points.saturating_add(1);
            }
            SaeFailure::NoRandom => self.no_random = self.no_random.saturating_add(1),
            SaeFailure::NoPasswordElement => {}
        }
    }
}

impl Admitted {
    /// The check of its element ended: our Commit is next, or the keys when
    /// the station has it already.
    fn completed<E: Engines>(
        self,
        completion: Completion<ResponderAsker>,
        local: Eui48,
        credential: &SaeCredential,
        engines: &mut E,
    ) -> Result<Exchange, SaeFailure> {
        let Self {
            peer,
            method,
            commit,
            sent,
        } = self;
        let commit = commit.completed(completion)?;
        Ok(Exchange::Computing(
            match sent {
                Some(Sent { own, confirm }) => Computing::Keys {
                    peer,
                    method,
                    commit,
                    own,
                    early: confirm.map_or(Early::Awaited, Early::Came),
                    part: KeysPart::new(),
                },
                None => Computing::Own {
                    peer,
                    method,
                    commit,
                    part: OwnPart::Element(ElementPart::new(
                        method,
                        credential,
                        local,
                        peer.get(),
                        engines,
                    )?),
                },
            },
            Asking::Owed,
        ))
    }
}

impl Computing {
    /// Its operation ended: what the exchange is then. `until` bounds the
    /// wait for the Confirm.
    fn completed<E: Engines, R: RandomSource>(
        self,
        completion: Completion<ResponderAsker>,
        local: Eui48,
        until: Instant,
        lent: SaeLent<'_, E, R>,
    ) -> Result<Exchange, SaeFailure> {
        let next = match self {
            Self::Own {
                peer,
                method,
                commit,
                part,
            } => {
                match part.completed(
                    completion,
                    lent.credential,
                    (local, peer.get()),
                    (lent.engines, lent.random),
                )? {
                    Progress::Next(part) => Self::Own {
                        peer,
                        method,
                        commit,
                        part,
                    },
                    Progress::Done(own) => Self::Keys {
                        peer,
                        method,
                        commit,
                        own,
                        early: Early::Never,
                        part: KeysPart::new(),
                    },
                }
            }
            Self::Keys {
                peer,
                method,
                commit,
                own,
                early,
                part,
            } => match part.completed(
                completion,
                Commits {
                    own: &own,
                    peer: &commit,
                },
                lent.engines,
            )? {
                Progress::Next(part) => Self::Keys {
                    peer,
                    method,
                    commit,
                    own,
                    early,
                    part,
                },
                Progress::Done(keys) => {
                    return Ok(Exchange::Committed {
                        peer,
                        method,
                        own,
                        keys,
                        say: Say::Owed,
                        confirms: match early {
                            Early::Never | Early::Awaited => Confirms::Awaited,
                            Early::Came(confirm) => Confirms::Early(confirm),
                        },
                        until,
                    });
                }
            },
        };
        Ok(Exchange::Computing(next, Asking::Owed))
    }
}

#[cfg(test)]
mod tests;
