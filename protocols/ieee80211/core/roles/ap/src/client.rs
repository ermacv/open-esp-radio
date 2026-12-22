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

use oer_portable_bounded::Index;
use oer_portable_crypto::block::Aes128Engine;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::authenticator::{
    Message1, Message3, RSN_AP_REPLAY_WINDOW, RsnApEapol, RsnApError, RsnApHandshake, RsnApMessage,
};
use oer_protocols_ieee80211_core_security_rsn::{OwnedEapolFrame, Pmk};
use oer_protocols_ieee80211_wire::ap::{ApAssociationKind, ApPeerDisconnectKind};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceControl;
use oer_protocols_ieee80211_wire::status::ReasonCode;

use crate::policy::ApPolicyValues;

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

/// Whether a client listens now, by the Power Management bit of its last
/// frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerState {
    Awake,
    Asleep,
}

/// Whether a link, or the group, carries data or holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carriage {
    Carrying,
    Held,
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

/// State 2 (IEEE Std 802.11-2020, 11.3.1): the client may associate.
///
/// Its authentication is by Open System, the only one this access point
/// serves.
pub(crate) struct Authenticated {
    pub peer: Peer,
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
    pub kind: ApAssociationKind,
    pub facts: ClientFacts,
    pub power: PowerState,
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

/// State 3: associated, the four-way handshake running, the controlled port
/// closed.
pub(crate) struct Handshaking {
    pub peer: Peer,
    pub facts: ClientFacts,
    pub power: PowerState,
    pub handshake: RsnApHandshake,
    pub step: Exchanging,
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

/// Whether the application was told of an authorized client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Announced {
    Owed,
    Told,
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
    pub power: PowerState,
    pub key: PortKey,
    /// What the link's holder was last told.
    pub carriage: Carriage,
    pub announced: Announced,
    pub watch: Watch,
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
    /// SOURCE: inactivity and the access point's stop are a Disassociation
    /// (4 and 2) and then a Deauthentication (2), a handshake's end (15) and
    /// a late association (2) a Deauthentication alone: pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_handle_timer_process`
    /// +0x146..0x164 and +0x1b0..0x1bc, `wifi_softap_stop` +0x16a..0x182;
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
}

/// Where a client's leave stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leave {
    EndLink(PortKey),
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
    /// Let the link's data go or hold it: what its holder is told.
    Carry(&'p mut Carriage, Carriage),
    Joined(Joined<'p>),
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
    pub kind: ApAssociationKind,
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

/// The application is told of an authorized client.
pub(crate) struct Joined<'p>(&'p mut Announced);

impl Joined<'_> {
    pub const fn went(self) {
        *self.0 = Announced::Told;
    }
}

/// A client's silence is asked after.
pub(crate) struct LastHeard<'p>(&'p mut Watch);

impl LastHeard<'_> {
    /// Its last frame came at `at`.
    pub fn heard(self, at: Instant, now: Instant, policy: &ApPolicyValues) {
        let until = at.saturating_add(policy.inactivity);
        // Nothing asks a silent client whether it is there before it goes.
        // SOURCE: pinned `libnet80211.a[ieee80211_hostap.o]::
        // hostap_handle_timer_process` +0xec..0x150.
        *self.0 = if until <= now {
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
    /// What follows it.
    next: Leave,
    step: &'p mut Leave,
    air: &'p mut Air,
}

impl SayFarewell<'_> {
    pub const fn went(self) {
        *self.step = self.next;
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
                    Accepting::EndLink(key) => Holds::Link(key),
                    Accepting::Clear(key) => Holds::Key(key),
                    Accepting::Link => Holds::Key(PortKey::None),
                    Accepting::Respond | Accepting::Responding | Accepting::Unheard => {
                        Holds::Link(PortKey::None)
                    }
                },
            ),
            Client::Handshaking(client) => {
                (client.peer, Stage::Associated, Holds::Link(client.key()))
            }
            Client::Authorized(client) => (client.peer, Stage::Associated, Holds::Link(client.key)),
        };
        let step = match holds {
            Holds::Link(key) => Leave::EndLink(key),
            Holds::Key(key) => Leave::Say(Farewell::of(cause, stage), key),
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
        kind: ApAssociationKind,
        facts: ClientFacts,
        start: Start,
        until: Instant,
    ) {
        let (peer, power, step) = match &self.client {
            Client::Free | Client::Leaving(_) | Client::Left(..) => return,
            Client::Authenticated(client) => (client.peer, PowerState::Awake, Accepting::Link),
            Client::Associating(client) => (
                client.peer,
                client.power,
                match client.step {
                    step @ (Accepting::EndLink(_) | Accepting::Clear(_) | Accepting::Link) => step,
                    // The link was made of the earlier request's facts.
                    Accepting::Respond | Accepting::Responding | Accepting::Unheard => {
                        Accepting::EndLink(PortKey::None)
                    }
                },
            ),
            Client::Handshaking(client) => {
                (client.peer, client.power, Accepting::EndLink(client.key()))
            }
            Client::Authorized(client) => {
                (client.peer, client.power, Accepting::EndLink(client.key))
            }
        };
        self.client = Client::Associating(Associating {
            peer,
            kind,
            facts,
            power,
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
            Client::Free
            | Client::Authenticated(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
        // A leave may begin here and have nothing to do.
        if let Client::Leaving(client) = &mut self.client {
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
                kind,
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
                        kind,
                        format: facts.format,
                        step,
                        air,
                    }))
                }
                Accepting::Clear(PortKey::None | PortKey::Writing | PortKey::Removing)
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
            Client::Authorized(Authorized {
                power,
                carriage: ref mut told,
                ref mut announced,
                ref mut watch,
                ..
            }) => {
                let carriage = match power {
                    PowerState::Awake => Carriage::Carrying,
                    PowerState::Asleep => Carriage::Held,
                };
                if *told != carriage {
                    Some(Owes::Carry(told, carriage))
                } else if *announced == Announced::Owed {
                    Some(Owes::Joined(Joined(announced)))
                } else {
                    match *watch {
                        Watch::Until(until) if until <= now => {
                            Some(Owes::LastHeard(LastHeard(watch)))
                        }
                        Watch::Until(_) | Watch::Silent => None,
                    }
                }
            }
            Client::Leaving(Leaving {
                stage,
                cause,
                ref mut step,
                ..
            }) => match *step {
                Leave::EndLink(key) => Some(Owes::EndLink(EndLink::Leaving(
                    step,
                    Farewell::of(cause, stage),
                    key,
                ))),
                Leave::Say(Farewell::Disassociation(reason), key) if quiet => {
                    Some(Owes::Farewell(SayFarewell {
                        kind: ApPeerDisconnectKind::Disassociation,
                        reason,
                        next: Leave::Say(
                            Farewell::Deauthentication(ReasonCode::PREVIOUS_AUTHENTICATION_INVALID),
                            key,
                        ),
                        step,
                        air,
                    }))
                }
                Leave::Say(Farewell::Deauthentication(reason), key) if quiet => {
                    Some(Owes::Farewell(SayFarewell {
                        kind: ApPeerDisconnectKind::Deauthentication,
                        reason,
                        next: Leave::Clear(key),
                        step,
                        air,
                    }))
                }
                Leave::Clear(PortKey::Installed) if quiet => {
                    Some(Owes::RemoveKey(RemoveKey::Leaving(step)))
                }
                Leave::Say(..) | Leave::Clear(_) => None,
            },
        }?;
        Some((address, owes))
    }

    /// The place's frame ended.
    pub fn frame_ended(&mut self, end: ApFrameEnd, now: Instant, policy: &ApPolicyValues) {
        self.air = Air::Quiet;
        match &mut self.client {
            Client::Authenticated(client) if client.response == Answer::Out => {
                client.response = Answer::Given;
                if end == ApFrameEnd::Acknowledged {
                    client.until = now.saturating_add(policy.association);
                }
            }
            Client::Associating(client) if client.step == Accepting::Responding => {
                if end == ApFrameEnd::Acknowledged {
                    // The client has its response: an RSN association starts
                    // its handshake, an open one is authorized.
                    let (peer, facts, power) = (client.peer, client.facts, client.power);
                    // The start moves into the client's next state, and what
                    // is borrowed gives a value up only for another:
                    // `Start::Open` holds nothing and lies there until the
                    // assignment that this expression ends in.
                    self.client = match core::mem::replace(&mut client.start, Start::Open) {
                        Start::Open => Client::Authorized(Authorized::new(
                            peer,
                            facts,
                            power,
                            PortKey::None,
                            now.saturating_add(policy.inactivity),
                        )),
                        Start::Rsn(handshake) => Client::Handshaking(Handshaking {
                            peer,
                            facts,
                            power,
                            handshake,
                            step: Exchanging::Begin,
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
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
    }

    /// Take `frame`, the EAPOL of the client, with the network's `pmk` lent to
    /// the step.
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
            Ok(RsnApEapol::Keyed) => client.step = Exchanging::Begin,
            // Its Message 4 verified: the controlled port opens.
            Ok(RsnApEapol::Authorized) => {
                self.client = Client::Authorized(Authorized::new(
                    client.peer,
                    client.facts,
                    client.power,
                    PortKey::Installed,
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
                step: Leave::EndLink(key) | Leave::Say(_, key) | Leave::Clear(key),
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
            | Client::Left(..) => {}
        }
    }

    /// The client's last frame said `power`.
    pub const fn power(&mut self, said: PowerState) {
        match &mut self.client {
            Client::Associating(Associating { power, .. })
            | Client::Handshaking(Handshaking { power, .. })
            | Client::Authorized(Authorized { power, .. }) => *power = said,
            Client::Free | Client::Authenticated(_) | Client::Leaving(_) | Client::Left(..) => {}
        }
    }

    /// When the client next needs its owner without an input: `None` while
    /// it waits for one, or owes something now.
    pub const fn deadline(&self) -> Option<Instant> {
        match &self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
            | Client::Handshaking(Handshaking {
                step: Exchanging::Await(_, until),
                ..
            })
            | Client::Authorized(Authorized {
                watch: Watch::Until(until),
                ..
            }) => Some(*until),
            Client::Free
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => None,
        }
    }
}

impl Authorized {
    const fn new(
        peer: Peer,
        facts: ClientFacts,
        power: PowerState,
        key: PortKey,
        until: Instant,
    ) -> Self {
        Self {
            peer,
            facts,
            power,
            key,
            // The link was made held.
            carriage: Carriage::Held,
            announced: Announced::Owed,
            watch: Watch::Until(until),
        }
    }
}
