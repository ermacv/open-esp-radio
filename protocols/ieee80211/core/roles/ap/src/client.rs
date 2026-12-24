//! One client of the access point: a sum by state, and its steps.
//!
//! A client's place ([`Place`]) holds the client and whether a frame of it is
//! on its way. At most one is, so a frame's end names the place alone. The
//! place is given to another client only when it is free and quiet: no end
//! and no key's write can come late to a later client, and no number has to
//! tell two clients of one place apart.
//!
//! An input changes the client. [`Place::settle`] then does what time and the
//! finished steps do, the one function in which a state follows another
//! without an input. [`Place::owes`] answers what the client owes: a view of
//! the state that owes it ([`Owes`]), which borrows the step it moves and
//! says what the action needs. Its `went` is the transition, so nothing is
//! matched again. Nothing here encodes a frame or holds one: a frame is made
//! when it goes.

use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::authenticator::{
    Message1, Message3, RSN_AP_REPLAY_WINDOW, RsnApEapol, RsnApError, RsnApHandshake, RsnApMessage,
};
use oer_protocols_ieee80211_core_security_rsn::management_ccmp::ManagementCcmpReceiver;
use oer_protocols_ieee80211_core_security_rsn::{OwnedEapolFrame, Pmk};
use oer_protocols_ieee80211_wire::ap::{ApAssociationAsked, ApPeerDisconnectKind};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::management_protection::SaQuery;
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate};
use oer_protocols_ieee80211_wire::security::{LinkProtection, rsn::Akm};
use oer_protocols_ieee80211_wire::sequence::SequenceControl;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::status::ReasonCode;

use crate::policy::ApPolicyValues;

pub(crate) mod protection;
use protection::{Management, NoUse, OwedSaQuery, Passage, Protection};

/// The formats a client receives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientFormat {
    NonHt,
    Ht(HtPeerCapabilities),
}

/// What a client's association request made known of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientFacts {
    /// The highest legacy rate the client and the BSS share.
    pub legacy_rate: LegacyRate,
    /// The shortest DSSS preamble the client receives.
    pub preamble: DsssPreamble,
    pub format: ClientFormat,
    pub qos: PeerQos,
}

/// Why a client's association ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApLeaveCause {
    /// The client said so.
    Departed,
    /// It did not associate, or its association's response was not heard, in
    /// time.
    AssociationTimeout,
    /// It did not answer a handshake message or any of its repeats.
    HandshakeTimeout,
    /// Its Message 2 named other security elements than its association.
    SecurityMismatch,
    /// It was not heard for the policy's inactivity.
    Inactivity,
    /// The application removed it.
    Removed,
    /// The access point stops.
    Stopped,
}

/// The owner of a client's place: its address and the Sequence Control of
/// the last management frame it sent, by which a retransmission of that
/// frame is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Peer {
    pub address: IndividualAddress,
    pub heard: SequenceControl,
}

/// A response the client waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    Owed,
    Out,
    Given,
}

/// The pairwise key's place in the port, while its client is not the one
/// that uses it any more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PortKey {
    None,
    /// Its write was asked and has not ended.
    Writing,
    Installed,
    /// Its removal was asked and has not ended.
    Removing,
}

impl PortKey {
    /// The key's write or removal ended.
    pub const fn ended(self) -> Self {
        match self {
            Self::Writing | Self::Installed => Self::Installed,
            Self::Removing | Self::None => Self::None,
        }
    }
}

/// What a client's authentication proved, the lesser first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Proof {
    /// Nothing: Open System, whose frame anybody can forge.
    Open,
    /// That it knows the network's password, by SAE. Its PMK is the
    /// network's PMKSA of its address.
    Sae,
}

/// State 2 (IEEE Std 802.11-2020, 11.3.1): the client may associate.
pub(crate) struct Authenticated {
    pub peer: Peer,
    pub proof: Proof,
    /// The response to an Open System request; SAE's frames are the
    /// exchange's.
    pub response: Answer,
    pub until: Instant,
}

/// How the accepted association goes on.
pub(crate) enum Start {
    /// The BSS is open: its response's acknowledgement authorizes.
    Open,
    /// Its response's acknowledgement starts the handshake.
    Rsn(RsnApHandshake),
}

/// Where the acceptance of an association stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Accepting {
    /// The client did not answer whether it holds its earlier association, whose management
    /// frames its key protects: it is told under that key that the association ends, since the
    /// request that ends it may be forged (IEEE Std 802.11-2020, 11.3.5.3, j) and 11.3.5.5,
    /// i)). One that sent the request has no key any more and ignores it.
    Tell,
    /// The end of that frame, which the link numbers, is awaited.
    Told,
    /// The client's earlier link ends first.
    EndLink(PortKey),
    /// Then its key comes off.
    Clear(PortKey),
    /// The link of this association is made, held: it passes the
    /// handshake's EAPOL and no data.
    Link,
    Respond,
    Responding,
    /// The response went and was not acknowledged: the client asks again, or
    /// its time runs out.
    Unheard,
}

/// Between State 2 and State 3: the association is accepted and its response
/// has not been acknowledged.
pub(crate) struct Associating {
    pub peer: Peer,
    pub asked: ApAssociationAsked,
    pub facts: ClientFacts,
    pub start: Start,
    pub step: Accepting,
    pub until: Instant,
}

/// Which transmission of a handshake's message one is, the first and its
/// repeats: a handshake awaits the answers to as many.
pub(crate) type Attempt = Index<RSN_AP_REPLAY_WINDOW>;

/// Where the handshake's present message stands. Which message it is, the
/// handshake says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Exchanging {
    /// Nothing of it was done. Message 3 begins with the write of the
    /// pairwise key, so that a protected Message 4 is readable.
    Begin,
    KeyOut,
    /// The message goes.
    Send(Attempt),
    /// It is on its way.
    Out(Attempt),
    Await(Attempt, Instant),
}

/// What protects a client's robust management frames while its handshake
/// runs.
pub(crate) enum Shield {
    /// Nothing: the association protects none, or has no key yet.
    Open,
    /// The pairwise key of the verified Message 2.
    Ccmp(ManagementCcmpReceiver),
}

/// State 3: associated, the four-way handshake running, the controlled port
/// closed.
pub(crate) struct Handshaking {
    pub peer: Peer,
    pub facts: ClientFacts,
    pub handshake: RsnApHandshake,
    pub step: Exchanging,
    pub shield: Shield,
}

impl Handshaking {
    /// The pairwise key as the port holds it.
    const fn key(&self) -> PortKey {
        match self.step {
            Exchanging::Begin => PortKey::None,
            Exchanging::KeyOut => PortKey::Writing,
            Exchanging::Send(_) | Exchanging::Out(_) | Exchanging::Await(..) => {
                match self.handshake.ptk() {
                    None => PortKey::None,
                    Some(_) => PortKey::Installed,
                }
            }
        }
    }
}

/// Who was told that a client is authorized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Announced {
    /// Nobody: the holder of its link, made held, lets the data go first.
    Nobody,
    /// The link's holder. The application is next.
    Holder,
    Everyone,
}

/// When an authorized client's silence is asked after.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Watch {
    Until(Instant),
    /// It was asked after and not heard: the client leaves.
    Silent,
}

/// State 4: the controlled port is open.
pub(crate) struct Authorized {
    pub peer: Peer,
    pub facts: ClientFacts,
    pub key: PortKey,
    pub announced: Announced,
    pub watch: Watch,
    pub management: Management,
}

/// Whether a leaving client was associated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Authenticated,
    Associated,
}

/// What a leaving client is told next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Farewell {
    /// A Disassociation, then a Deauthentication for the reason 2.
    Disassociation(ReasonCode),
    Deauthentication(ReasonCode),
    /// Nothing more is said.
    Silent,
}

impl Farewell {
    /// What a client that leaves for `cause` is told.
    ///
    /// SOURCE(esp32s31): inactivity and the access point's stop are a Disassociation
    /// (4 and 2) and then a Deauthentication (2), a handshake's end (15) and
    /// a late association (2) a Deauthentication alone: pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_handle_timer_process`
    /// +0x132..0x150 and +0x1b4..0x1c0, `wifi_softap_stop` +0x16a..0x182;
    /// ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
    /// `components/wpa_supplicant/src/ap/wpa_auth.c` (`wpa_sta_disconnect`,
    /// `WLAN_REASON_4WAY_HANDSHAKE_TIMEOUT`).
    const fn of(cause: ApLeaveCause, stage: Stage) -> Self {
        match (cause, stage) {
            (ApLeaveCause::Departed, _) => Self::Silent,
            (ApLeaveCause::Inactivity, _) => Self::Disassociation(ReasonCode::INACTIVITY),
            (ApLeaveCause::Stopped, Stage::Associated) => {
                Self::Disassociation(ReasonCode::PREVIOUS_AUTHENTICATION_INVALID)
            }
            (ApLeaveCause::HandshakeTimeout, _) => {
                Self::Deauthentication(ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT)
            }
            (
                ApLeaveCause::Stopped
                | ApLeaveCause::AssociationTimeout
                | ApLeaveCause::SecurityMismatch
                | ApLeaveCause::Removed,
                _,
            ) => Self::Deauthentication(ReasonCode::PREVIOUS_AUTHENTICATION_INVALID),
        }
    }

    /// The next frame, its reason and what is said after it.
    const fn frame(self) -> Option<(ApPeerDisconnectKind, ReasonCode, Self)> {
        match self {
            Self::Disassociation(reason) => Some((
                ApPeerDisconnectKind::Disassociation,
                reason,
                Self::Deauthentication(ReasonCode::PREVIOUS_AUTHENTICATION_INVALID),
            )),
            Self::Deauthentication(reason) => {
                Some((ApPeerDisconnectKind::Deauthentication, reason, Self::Silent))
            }
            Self::Silent => None,
        }
    }
}

/// Where a client's leave stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leave {
    /// A client whose management frames are protected is told under its key,
    /// which its link numbers: so the link ends after the last frame did.
    Tell(Farewell),
    /// The link ends; what is still to be said is said openly.
    EndLink(Farewell, PortKey),
    Say(Farewell, PortKey),
    /// The last frame's end is awaited, then the key comes off.
    Clear(PortKey),
}

/// The client leaves: what is out for it ends, and nothing new begins.
pub(crate) struct Leaving {
    pub peer: Peer,
    pub stage: Stage,
    pub cause: ApLeaveCause,
    pub step: Leave,
}

/// A client's place, by what exists of the client.
pub(crate) enum Client {
    Free,
    Authenticated(Authenticated),
    Associating(Associating),
    Handshaking(Handshaking),
    Authorized(Authorized),
    Leaving(Leaving),
    /// Nothing of the associated client is left: the application is told, and
    /// the place is free.
    Left(Peer, ApLeaveCause),
}

impl Client {
    /// The receiver of the client's protected management frames, once its key
    /// is known.
    pub const fn receiver(&mut self) -> Option<&mut ManagementCcmpReceiver> {
        match self {
            Self::Handshaking(Handshaking {
                shield: Shield::Ccmp(receiver),
                ..
            })
            | Self::Authorized(Authorized {
                management: Management::Ccmp(Protection { receiver, .. }),
                ..
            }) => Some(receiver),
            Self::Free
            | Self::Authenticated(_)
            | Self::Associating(_)
            | Self::Handshaking(_)
            | Self::Authorized(_)
            | Self::Leaving(_)
            | Self::Left(..) => None,
        }
    }

    pub const fn peer(&self) -> Option<&Peer> {
        match self {
            Self::Free => None,
            Self::Authenticated(Authenticated { peer, .. })
            | Self::Associating(Associating { peer, .. })
            | Self::Handshaking(Handshaking { peer, .. })
            | Self::Authorized(Authorized { peer, .. })
            | Self::Leaving(Leaving { peer, .. })
            | Self::Left(peer, _) => Some(peer),
        }
    }

    pub const fn peer_mut(&mut self) -> Option<&mut Peer> {
        match self {
            Self::Free => None,
            Self::Authenticated(Authenticated { peer, .. })
            | Self::Associating(Associating { peer, .. })
            | Self::Handshaking(Handshaking { peer, .. })
            | Self::Authorized(Authorized { peer, .. })
            | Self::Leaving(Leaving { peer, .. })
            | Self::Left(peer, _) => Some(peer),
        }
    }

    /// Whether the client is on its way out.
    pub const fn leaves(&self) -> bool {
        match self {
            Self::Leaving(_) | Self::Left(..) => true,
            Self::Free
            | Self::Authenticated(_)
            | Self::Associating(_)
            | Self::Handshaking(_)
            | Self::Authorized(_) => false,
        }
    }

    /// The facts of a member of the BSS: a client whose association is
    /// accepted and holds.
    pub const fn member(&self) -> Option<&ClientFacts> {
        match self {
            Self::Associating(Associating { facts, .. })
            | Self::Handshaking(Handshaking { facts, .. })
            | Self::Authorized(Authorized { facts, .. }) => Some(facts),
            Self::Free | Self::Authenticated(_) | Self::Leaving(_) | Self::Left(..) => None,
        }
    }
}

/// Whether a frame of the place's client is on its way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Air {
    Quiet,
    Busy,
}

/// How a frame ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApFrameEnd {
    /// Its receiver acknowledged it.
    Acknowledged,
    /// It went and no acknowledgement came, or none was solicited.
    Unacknowledged,
    /// It did not go.
    NotSent,
}

/// What a client owes, as the view of the state that owes it.
pub(crate) enum Owes<'p> {
    AuthenticationResponse(Response<'p>),
    /// Make the link of an accepted association, held.
    Link(MakeLink<'p>),
    AssociationResponse(AssociationResponse<'p>),
    /// Write the pairwise key.
    InstallKey(InstallKey<'p>),
    Message1(Message1<'p>, Sending<'p>),
    /// The group key's last packet number is asked first.
    Message3(Message3<'p>, Sending<'p>),
    /// Let the link's data go.
    Carry(Carry<'p>),
    Joined(Joined<'p>),
    /// An SA Query frame under the client's key.
    SaQuery(OwedSaQuery<'p>),
    LastHeard(LastHeard<'p>),
    EndLink(EndLink<'p>),
    Farewell(SayFarewell<'p>),
    RemoveKey(RemoveKey<'p>),
    Left(Left<'p>),
}

/// The response to an Authentication.
pub(crate) struct Response<'p> {
    answer: &'p mut Answer,
    air: &'p mut Air,
}

impl Response<'_> {
    pub const fn went(self) {
        *self.answer = Answer::Out;
        *self.air = Air::Busy;
    }
}

/// The link of an accepted association.
pub(crate) struct MakeLink<'p> {
    pub protection: LinkProtection,
    pub facts: ClientFacts,
    step: &'p mut Accepting,
}

impl MakeLink<'_> {
    pub const fn went(self) {
        *self.step = Accepting::Respond;
    }
}

/// The response that accepts an association.
pub(crate) struct AssociationResponse<'p> {
    pub asked: ApAssociationAsked,
    pub format: ClientFormat,
    step: &'p mut Accepting,
    air: &'p mut Air,
}

impl AssociationResponse<'_> {
    pub const fn went(self) {
        *self.step = Accepting::Responding;
        *self.air = Air::Busy;
    }
}

/// The write of the pairwise key.
pub(crate) struct InstallKey<'p> {
    key: Ccmp128Key,
    step: &'p mut Exchanging,
}

impl InstallKey<'_> {
    /// The key to write.
    pub fn went(self) -> Ccmp128Key {
        *self.step = Exchanging::KeyOut;
        self.key
    }
}

/// One transmission of a handshake's message, apart from the message.
pub(crate) struct Sending<'p> {
    attempt: Attempt,
    step: &'p mut Exchanging,
    air: &'p mut Air,
}

impl Sending<'_> {
    pub const fn went(self) {
        *self.step = Exchanging::Out(self.attempt);
        *self.air = Air::Busy;
    }

    /// The message was not built: it ends as one that did not go, and its
    /// window opens. A client whose messages are never built leaves by its
    /// attempts.
    pub fn unsent(self, now: Instant, policy: &ApPolicyValues) {
        *self.step = Exchanging::Await(
            self.attempt,
            now.saturating_add(window(self.attempt, Reached::No, policy)),
        );
    }
}

/// The holder of an authorized client's link lets its data go.
pub(crate) struct Carry<'p>(&'p mut Announced);

impl Carry<'_> {
    pub const fn went(self) {
        *self.0 = Announced::Holder;
    }
}

/// The application is told of an authorized client.
pub(crate) struct Joined<'p>(&'p mut Announced);

impl Joined<'_> {
    pub const fn went(self) {
        *self.0 = Announced::Everyone;
    }
}

/// When a client was last heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApLastHeard {
    /// By any frame in its name, which anybody can send.
    pub frame: Instant,
    /// By a data frame that its key verified and that was not played back.
    pub verified: Instant,
}

/// A client's silence is asked after, or whether it was there while it answered no SA Query.
pub(crate) struct LastHeard<'p>(&'p mut Authorized);

impl LastHeard<'_> {
    /// It was heard at `last`, which answers both.
    pub fn heard(self, last: ApLastHeard, now: Instant, policy: &ApPolicyValues) {
        let Self(client) = self;
        if let Management::Ccmp(protection) = &mut client.management {
            protection.last_verified(last.verified, now, policy);
        }
        let until = last.frame.saturating_add(policy.inactivity);
        // Nothing asks a silent client whether it is there before it goes.
        // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::
        // hostap_handle_timer_process` +0xd8..0x13c.
        client.watch = if until <= now {
            Watch::Silent
        } else {
            Watch::Until(until)
        };
    }
}

/// The link ends in two states, and each names its next step.
pub(crate) enum EndLink<'p> {
    Associating(&'p mut Accepting, PortKey),
    Leaving(&'p mut Leave, Farewell, PortKey),
}

impl EndLink<'_> {
    pub const fn went(self) {
        match self {
            Self::Associating(step, key) => *step = Accepting::Clear(key),
            Self::Leaving(step, farewell, key) => *step = Leave::Say(farewell, key),
        }
    }
}

/// A frame that tells a leaving client.
pub(crate) struct SayFarewell<'p> {
    pub kind: ApPeerDisconnectKind,
    pub reason: ReasonCode,
    pub protection: FrameProtection,
    step: Saying<'p>,
    air: &'p mut Air,
}

/// The states that tell a client of an end.
enum Saying<'p> {
    Associating(&'p mut Accepting),
    /// With what follows it.
    Leaving(&'p mut Leave, Leave),
}

impl SayFarewell<'_> {
    pub const fn went(self) {
        match self.step {
            Saying::Associating(step) => *step = Accepting::Told,
            Saying::Leaving(step, next) => *step = next,
        }
        *self.air = Air::Busy;
    }
}

/// The pairwise key comes off, in two states.
pub(crate) enum RemoveKey<'p> {
    Associating(&'p mut Accepting),
    Leaving(&'p mut Leave),
}

impl RemoveKey<'_> {
    pub const fn went(self) {
        match self {
            Self::Associating(step) => *step = Accepting::Clear(PortKey::Removing),
            Self::Leaving(step) => *step = Leave::Clear(PortKey::Removing),
        }
    }
}

/// The application is told that an associated client left.
pub(crate) struct Left<'p> {
    cause: ApLeaveCause,
    client: &'p mut Client,
}

impl Left<'_> {
    /// Why it left.
    pub fn went(self) -> ApLeaveCause {
        *self.client = Client::Free;
        self.cause
    }
}

/// Whether a transmission reached its client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reached {
    Yes,
    No,
}

/// How long the transmission `attempt` awaits its answer: the first one's
/// window is the short one, unless it reached the client.
const fn window(attempt: Attempt, reached: Reached, policy: &ApPolicyValues) -> Duration {
    match (attempt.get(), reached) {
        (0, Reached::No) => policy.handshake_first,
        (_, Reached::Yes | Reached::No) => policy.handshake_later,
    }
}

/// Why a client's EAPOL changed nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EapolRefused {
    /// No handshake runs.
    State,
    /// The handshake refused it.
    Handshake,
}

/// One client's place.
pub(crate) struct Place {
    pub client: Client,
    pub air: Air,
}

impl Place {
    pub const fn new() -> Self {
        Self {
            client: Client::Free,
            air: Air::Quiet,
        }
    }

    /// Whether the place may be given to a client.
    pub const fn vacant(&self) -> bool {
        matches!(
            self,
            Self {
                client: Client::Free,
                air: Air::Quiet
            }
        )
    }

    /// End the client for `cause`: its link, its frames and its key, in that
    /// order. A free place and a leaving client stay as they are.
    pub fn leave(&mut self, cause: ApLeaveCause) {
        /// What the leave starts with.
        enum Holds {
            /// A link whose client's management frames are protected by the
            /// key in the port.
            Shielded,
            Link(PortKey),
            Key(PortKey),
        }
        let (peer, stage, holds) = match &self.client {
            Client::Free | Client::Leaving(_) | Client::Left(..) => return,
            Client::Authenticated(client) => {
                (client.peer, Stage::Authenticated, Holds::Key(PortKey::None))
            }
            Client::Associating(client) => (
                client.peer,
                Stage::Associated,
                match client.step {
                    Accepting::Tell | Accepting::Told => Holds::Shielded,
                    Accepting::EndLink(key) => Holds::Link(key),
                    Accepting::Clear(key) => Holds::Key(key),
                    Accepting::Link => Holds::Key(PortKey::None),
                    Accepting::Respond | Accepting::Responding | Accepting::Unheard => {
                        Holds::Link(PortKey::None)
                    }
                },
            ),
            Client::Handshaking(client) => (
                client.peer,
                Stage::Associated,
                match (&client.shield, client.key()) {
                    (Shield::Ccmp(_), PortKey::Installed) => Holds::Shielded,
                    (_, key) => Holds::Link(key),
                },
            ),
            Client::Authorized(client) => (
                client.peer,
                Stage::Associated,
                match client.management {
                    Management::Ccmp(_) => Holds::Shielded,
                    Management::Open => Holds::Link(client.key),
                },
            ),
        };
        let farewell = Farewell::of(cause, stage);
        let step = match (holds, farewell) {
            (Holds::Shielded, Farewell::Silent) => {
                Leave::EndLink(Farewell::Silent, PortKey::Installed)
            }
            (Holds::Shielded, _) => Leave::Tell(farewell),
            (Holds::Link(key), _) => Leave::EndLink(farewell, key),
            (Holds::Key(key), _) => Leave::Say(farewell, key),
        };
        self.client = Client::Leaving(Leaving {
            peer,
            stage,
            cause,
            step,
        });
    }

    /// The client's accepted association begins: what an earlier one of it
    /// holds in the port ends first. A free place and a leaving client stay
    /// as they are.
    pub fn associate(
        &mut self,
        asked: ApAssociationAsked,
        facts: ClientFacts,
        start: Start,
        until: Instant,
    ) {
        let (peer, step) = match &self.client {
            Client::Free | Client::Leaving(_) | Client::Left(..) => return,
            Client::Authenticated(client) => (client.peer, Accepting::Link),
            Client::Associating(client) => (
                client.peer,
                match client.step {
                    step @ (Accepting::Tell
                    | Accepting::Told
                    | Accepting::EndLink(_)
                    | Accepting::Clear(_)
                    | Accepting::Link) => step,
                    // The link was made of the earlier request's facts.
                    Accepting::Respond | Accepting::Responding | Accepting::Unheard => {
                        Accepting::EndLink(PortKey::None)
                    }
                },
            ),
            Client::Handshaking(client) => (client.peer, Accepting::EndLink(client.key())),
            Client::Authorized(client) => (
                client.peer,
                match client.management {
                    // It was asked and did not answer (`Self::passage`).
                    Management::Ccmp(_) => Accepting::Tell,
                    Management::Open => Accepting::EndLink(client.key),
                },
            ),
        };
        self.client = Client::Associating(Associating {
            peer,
            asked,
            facts,
            start,
            step,
            until,
        });
    }

    /// Do what time and the finished steps do at `now`: a passed deadline
    /// ends its state, and a step with nothing left to do gives way to the
    /// next. After it the client owes something or waits.
    pub fn settle(&mut self, now: Instant, policy: &ApPolicyValues) {
        match &mut self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
                if *until <= now =>
            {
                self.leave(ApLeaveCause::AssociationTimeout);
            }
            Client::Associating(client) => {
                if client.step == Accepting::Told && self.air == Air::Quiet {
                    client.step = Accepting::EndLink(PortKey::Installed);
                }
                if client.step == Accepting::Clear(PortKey::None) {
                    client.step = Accepting::Link;
                }
            }
            Client::Handshaking(client) => {
                if let Exchanging::Await(attempt, until) = client.step
                    && until <= now
                {
                    match attempt
                        .next()
                        .filter(|next| next.get() <= policy.handshake_repeats.get())
                    {
                        Some(next) => client.step = Exchanging::Send(next),
                        None => self.leave(ApLeaveCause::HandshakeTimeout),
                    }
                }
            }
            Client::Authorized(Authorized {
                watch: Watch::Silent,
                ..
            }) => self.leave(ApLeaveCause::Inactivity),
            Client::Authorized(Authorized {
                management: Management::Ccmp(protection),
                ..
            }) => protection.settle(now, policy),
            Client::Free
            | Client::Authenticated(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
        // A leave may begin here and have nothing to do.
        if let Client::Leaving(client) = &mut self.client {
            if client.step == Leave::Tell(Farewell::Silent) && self.air == Air::Quiet {
                client.step = Leave::EndLink(Farewell::Silent, PortKey::Installed);
            }
            if let Leave::Say(Farewell::Silent, key) = client.step {
                client.step = Leave::Clear(key);
            }
            if client.step == Leave::Clear(PortKey::None) && self.air == Air::Quiet {
                self.client = match client.stage {
                    Stage::Associated => Client::Left(client.peer, client.cause),
                    Stage::Authenticated => Client::Free,
                };
            }
        }
    }

    /// What the settled client owes at `now` and to whom, or `None` while it
    /// waits.
    pub fn owes(&mut self, now: Instant) -> Option<(IndividualAddress, Owes<'_>)> {
        let Self { client, air } = self;
        let address = client.peer()?.address;
        let quiet = *air == Air::Quiet;
        let owes = match *client {
            Client::Free => None,
            // It replaces its state: what it says is copied out.
            Client::Left(_, cause) => Some(Owes::Left(Left { cause, client })),
            Client::Authenticated(Authenticated {
                response: ref mut answer,
                ..
            }) => (*answer == Answer::Owed && quiet)
                .then_some(Owes::AuthenticationResponse(Response { answer, air })),
            Client::Associating(Associating {
                asked,
                facts,
                ref start,
                ref mut step,
                ..
            }) => match *step {
                Accepting::EndLink(key) => Some(Owes::EndLink(EndLink::Associating(step, key))),
                Accepting::Clear(PortKey::Installed) => {
                    Some(Owes::RemoveKey(RemoveKey::Associating(step)))
                }
                Accepting::Link => Some(Owes::Link(MakeLink {
                    protection: match start {
                        Start::Open => LinkProtection::Open,
                        Start::Rsn(_) => LinkProtection::Ccmp,
                    },
                    facts,
                    step,
                })),
                Accepting::Respond if quiet => {
                    Some(Owes::AssociationResponse(AssociationResponse {
                        asked,
                        format: facts.format,
                        step,
                        air,
                    }))
                }
                Accepting::Tell if quiet => Some(Owes::Farewell(SayFarewell {
                    kind: ApPeerDisconnectKind::Disassociation,
                    reason: ReasonCode::PREVIOUS_AUTHENTICATION_INVALID,
                    protection: FrameProtection::Protected,
                    step: Saying::Associating(step),
                    air,
                })),
                Accepting::Tell
                | Accepting::Told
                | Accepting::Clear(PortKey::None | PortKey::Writing | PortKey::Removing)
                | Accepting::Respond
                | Accepting::Responding
                | Accepting::Unheard => None,
            },
            Client::Handshaking(Handshaking {
                ref mut handshake,
                ref mut step,
                ..
            }) => match (*step, handshake.message()) {
                (Exchanging::Begin, RsnApMessage::Message3(message)) => {
                    Some(Owes::InstallKey(InstallKey {
                        key: message.pairwise_key(),
                        step,
                    }))
                }
                (Exchanging::Begin, RsnApMessage::Message1(message)) if quiet => {
                    let attempt = Attempt::constant::<0>();
                    Some(Owes::Message1(message, Sending { attempt, step, air }))
                }
                (Exchanging::Send(attempt), message) if quiet => {
                    let sending = Sending { attempt, step, air };
                    Some(match message {
                        RsnApMessage::Message1(message) => Owes::Message1(message, sending),
                        RsnApMessage::Message3(message) => Owes::Message3(message, sending),
                    })
                }
                (
                    Exchanging::Begin
                    | Exchanging::KeyOut
                    | Exchanging::Send(_)
                    | Exchanging::Out(_)
                    | Exchanging::Await(..),
                    _,
                ) => None,
            },
            Client::Authorized(ref mut client) => {
                if client.announced == Announced::Nobody {
                    Some(Owes::Carry(Carry(&mut client.announced)))
                } else if client.announced == Announced::Holder {
                    Some(Owes::Joined(Joined(&mut client.announced)))
                } else if client.asks_last_heard(now) {
                    Some(Owes::LastHeard(LastHeard(client)))
                } else if let Management::Ccmp(protection) = &mut client.management
                    && quiet
                {
                    protection.owes(air).map(Owes::SaQuery)
                } else {
                    None
                }
            }
            Client::Leaving(Leaving { ref mut step, .. }) => {
                let said = match *step {
                    Leave::Tell(farewell) if quiet => {
                        farewell.frame().map(|(kind, reason, next)| {
                            (kind, reason, FrameProtection::Protected, Leave::Tell(next))
                        })
                    }
                    Leave::Say(farewell, key) if quiet => {
                        farewell.frame().map(|(kind, reason, next)| {
                            let next = Leave::Say(next, key);
                            (kind, reason, FrameProtection::Unprotected, next)
                        })
                    }
                    Leave::Tell(_) | Leave::EndLink(..) | Leave::Say(..) | Leave::Clear(_) => None,
                };
                match (*step, said) {
                    (_, Some((kind, reason, protection, next))) => {
                        Some(Owes::Farewell(SayFarewell {
                            kind,
                            reason,
                            protection,
                            step: Saying::Leaving(step, next),
                            air,
                        }))
                    }
                    (Leave::EndLink(farewell, key), None) => {
                        Some(Owes::EndLink(EndLink::Leaving(step, farewell, key)))
                    }
                    (Leave::Clear(PortKey::Installed), None) if quiet => {
                        Some(Owes::RemoveKey(RemoveKey::Leaving(step)))
                    }
                    (Leave::Tell(_) | Leave::Say(..) | Leave::Clear(_), None) => None,
                }
            }
        }?;
        Some((address, owes))
    }

    /// The place's frame ended.
    pub fn frame_ended(&mut self, end: ApFrameEnd, now: Instant, policy: &ApPolicyValues) {
        self.air = Air::Quiet;
        match &mut self.client {
            Client::Authenticated(client) if client.response == Answer::Out => {
                client.response = Answer::Given;
                // The time of a proof by SAE is the proof's: an Open System
                // request, which anybody can forge, does not renew it.
                if end == ApFrameEnd::Acknowledged && client.proof == Proof::Open {
                    client.until = now.saturating_add(policy.association);
                }
            }
            Client::Associating(client) if client.step == Accepting::Responding => {
                if end == ApFrameEnd::Acknowledged {
                    // The client has its response: an RSN association starts
                    // its handshake, an open one is authorized.
                    let (peer, facts) = (client.peer, client.facts);
                    // The start moves into the client's next state, and what
                    // is borrowed gives a value up only for another:
                    // `Start::Open` holds nothing and lies there until the
                    // assignment that this expression ends in.
                    self.client = match core::mem::replace(&mut client.start, Start::Open) {
                        Start::Open => Client::Authorized(Authorized::new(
                            peer,
                            facts,
                            PortKey::None,
                            Management::Open,
                            now.saturating_add(policy.inactivity),
                        )),
                        Start::Rsn(handshake) => Client::Handshaking(Handshaking {
                            peer,
                            facts,
                            handshake,
                            step: Exchanging::Begin,
                            shield: Shield::Open,
                        }),
                    };
                } else {
                    client.step = Accepting::Unheard;
                }
            }
            Client::Handshaking(client) => {
                if let Exchanging::Out(attempt) = client.step {
                    // An acknowledged Message 1 reached the client. SOURCE:
                    // hostapd `1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29`
                    // `src/ap/wpa_auth.c` (`eapol_key_timeout_first`,
                    // `wpa_auth_eapol_key_tx_status`).
                    let reached = match (end, client.handshake.ptk()) {
                        (ApFrameEnd::Acknowledged, None) => Reached::Yes,
                        (ApFrameEnd::Acknowledged, Some(_))
                        | (ApFrameEnd::Unacknowledged | ApFrameEnd::NotSent, _) => Reached::No,
                    };
                    client.step = Exchanging::Await(
                        attempt,
                        now.saturating_add(window(attempt, reached, policy)),
                    );
                }
            }
            Client::Authorized(Authorized {
                management: Management::Ccmp(protection),
                ..
            }) => protection.frame_ended(end),
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
    }

    /// Take `frame`, the EAPOL of the client, with the `pmk` it shares with
    /// the access point lent to the step.
    ///
    /// # Errors
    ///
    /// The client is as it was.
    pub fn on_eapol<const N: usize, E: Aes128Engine>(
        &mut self,
        pmk: &Pmk,
        frame: &OwnedEapolFrame<N>,
        aes: &mut E,
        now: Instant,
        policy: &ApPolicyValues,
    ) -> Result<(), EapolRefused> {
        let Client::Handshaking(client) = &mut self.client else {
            // An authorized client's EAPOL asks nothing that is served: a
            // repeated Message 4 changes nothing, and no key is renewed.
            return Err(EapolRefused::State);
        };
        match client.handshake.on_eapol(pmk, frame, aes) {
            Ok(RsnApEapol::Keyed) => {
                client.step = Exchanging::Begin;
                // An SAE association protects its management frames, from the
                // moment its key is known.
                if let (Akm::Sae, Some(ptk)) = (client.handshake.akm(), client.handshake.ptk()) {
                    client.shield = Shield::Ccmp(ManagementCcmpReceiver::new(ptk.install_key()));
                }
            }
            // Its Message 4 verified: the controlled port opens.
            Ok(RsnApEapol::Authorized) => {
                self.client = Client::Authorized(Authorized::new(
                    client.peer,
                    client.facts,
                    PortKey::Installed,
                    // The receiver, with the numbers it accepted, moves into
                    // the next state: as `Start::Open` above, `Shield::Open`
                    // holds nothing.
                    match core::mem::replace(&mut client.shield, Shield::Open) {
                        Shield::Open => Management::Open,
                        Shield::Ccmp(receiver) => Management::Ccmp(Protection::new(receiver)),
                    },
                    now.saturating_add(policy.inactivity),
                ));
            }
            Ok(RsnApEapol::SecurityIesMismatch) => self.leave(ApLeaveCause::SecurityMismatch),
            Ok(RsnApEapol::None) | Err(RsnApError::Rejected(_) | RsnApError::Engine(_)) => {
                return Err(EapolRefused::Handshake);
            }
        }
        Ok(())
    }

    /// The write or the removal of the place's pairwise key ended.
    pub fn key_ended(&mut self) {
        match &mut self.client {
            Client::Associating(Associating {
                step: Accepting::EndLink(key) | Accepting::Clear(key),
                ..
            })
            | Client::Leaving(Leaving {
                step: Leave::EndLink(_, key) | Leave::Say(_, key) | Leave::Clear(key),
                ..
            }) => *key = key.ended(),
            Client::Handshaking(client) if client.step == Exchanging::KeyOut => {
                client.step = Exchanging::Send(Attempt::constant::<0>());
            }
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
    }

    /// The client woke: what of the machine's waited for it goes.
    pub const fn woke(&mut self) {
        if let Client::Authorized(Authorized {
            management: Management::Ccmp(protection),
            ..
        }) = &mut self.client
        {
            protection.woke();
        }
    }

    /// How an admitted association request of the client goes on: only a
    /// client whose management frames are protected is asked first, since only
    /// it can answer.
    pub fn passage<R: RandomSource>(
        &mut self,
        now: Instant,
        policy: &ApPolicyValues,
        random: &mut R,
    ) -> Passage {
        match &mut self.client {
            Client::Authorized(Authorized {
                management: Management::Ccmp(protection),
                ..
            }) => protection.passage(now, policy, random),
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => Passage::Begins,
        }
    }

    /// The client proved itself by SAE at a moment from which it may
    /// associate until `until`; a later state keeps what it is.
    pub const fn proven(&mut self, until: Instant) {
        if let Client::Authenticated(client) = &mut self.client {
            client.proof = Proof::Sae;
            client.until = until;
        }
    }

    /// A management frame of the client was opened under its key.
    pub const fn heard_protected(&mut self) {
        if let Client::Authorized(Authorized {
            management: Management::Ccmp(protection),
            ..
        }) = &mut self.client
        {
            protection.heard();
        }
    }

    /// Take `query`, opened under the client's key.
    ///
    /// # Errors
    ///
    /// The client's state has no use for it.
    pub fn on_sa_query(&mut self, query: SaQuery) -> Result<(), NoUse> {
        let Client::Authorized(Authorized {
            management: Management::Ccmp(protection),
            ..
        }) = &mut self.client
        else {
            return Err(NoUse);
        };
        protection.on_sa_query(query)
    }

    /// The client asked for one frame by a PS-Poll: whether one of the
    /// machine's waits for it.
    pub const fn polled(&mut self) -> BufferedTraffic {
        match &mut self.client {
            Client::Authorized(Authorized {
                management: Management::Ccmp(protection),
                ..
            }) => protection.polled(),
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => BufferedTraffic::Clear,
        }
    }

    /// When the client next needs its owner without an input: `None` while
    /// it waits for one, or owes something now.
    pub fn deadline(&self) -> Option<Instant> {
        match &self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
            | Client::Handshaking(Handshaking {
                step: Exchanging::Await(_, until),
                ..
            }) => Some(*until),
            Client::Authorized(client) => {
                let watch = match client.watch {
                    Watch::Until(until) => Some(until),
                    Watch::Silent => None,
                };
                let query = match &client.management {
                    Management::Open => None,
                    Management::Ccmp(protection) => protection.deadline(),
                };
                watch.into_iter().chain(query).min()
            }
            Client::Free | Client::Handshaking(_) | Client::Leaving(_) | Client::Left(..) => None,
        }
    }
}

impl Authorized {
    const fn new(
        peer: Peer,
        facts: ClientFacts,
        key: PortKey,
        management: Management,
        until: Instant,
    ) -> Self {
        Self {
            peer,
            facts,
            key,
            announced: Announced::Nobody,
            watch: Watch::Until(until),
            management,
        }
    }

    /// Whether the holder of its data is asked at `now` when it was last heard.
    fn asks_last_heard(&self, now: Instant) -> bool {
        let silent = match self.watch {
            Watch::Until(until) => until <= now,
            Watch::Silent => false,
        };
        silent
            || match &self.management {
                Management::Open => false,
                Management::Ccmp(protection) => protection.asks_last_heard(),
            }
    }

    /// Whether a frame of the machine's waits until the client, which
    /// sleeps, is awake or asks for it.
    pub const fn waiting(&self) -> BufferedTraffic {
        match &self.management {
            Management::Open => BufferedTraffic::Clear,
            Management::Ccmp(protection) => protection.waiting(),
        }
    }
}
