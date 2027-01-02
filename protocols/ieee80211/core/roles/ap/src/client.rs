//! One client of the access point: a sum by state, and its steps.
//!
//! A client's place ([`Place`]) holds the client. What of it is on its way the machine's courier
//! knows, which holds the client's tickets, and says so to each step ([`Ready`]): at most one frame
//! is, one word of its lane and one question, so an end names the place alone. The place is given
//! to another client only when it is free and nothing of it is on its way: no end can come late to
//! a later client, and no number has to tell two clients of one place apart.
//!
//! No order holds between two lanes. So a frame that needs the client's link goes once the link's
//! making ended, and a word waits for the end of the last one.
//!
//! An input changes the client. [`Place::settle`] then does what time and the
//! finished steps do, the one function in which a state follows another
//! without an input. [`Place::owes`] answers what the client owes: a view of
//! the state that owes it ([`Owes`]), which borrows the step it moves and
//! says what the action needs. Its `went` is the transition, so nothing is
//! matched again. Nothing here encodes a frame or holds one: a frame is made
//! when it goes.

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{LinkMetric, Width};
use oer_protocols_ieee80211_core_datapath::engine::{
    ClientReading, Done, FrameEnd, LastHeard, Then, Unsent, Watched,
};
use oer_protocols_ieee80211_core_datapath::plane::LinkRates;
use oer_protocols_ieee80211_core_security_rsn::authenticator::{
    Message1, Message3, RSN_AP_REPLAY_WINDOW, RsnApConnected, RsnApEapol, RsnApError,
    RsnApHandshake, RsnApMessage,
};
use oer_protocols_ieee80211_core_security_rsn::{EapolKeyFrame, Pmk};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    Agreed, AgreementAsk, BlockAckAdmission, Negotiator, OwedDelba, RequestEnd,
};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::{HePeer, PeerFormat};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{NegotiatedLegacyRates, RatePeer};
use oer_protocols_ieee80211_wire::ap::{ApAssociationAsked, ApPeerDisconnectKind};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::he::{HeCapabilities, HeNetwork};
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::management_protection::SaQuery;
use oer_protocols_ieee80211_wire::phy::DsssPreamble;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::{LinkSecurity, rsn::Akm};
use oer_protocols_ieee80211_wire::sequence::SequenceControl;
use oer_protocols_ieee80211_wire::status::ReasonCode;

use crate::policy::{ApPolicyValues, ClientAgreements};

pub(crate) mod protection;
use protection::{Management, NoUse, OwedSaQuery, Passage, Protection};

/// Where something is that goes with a command and comes back with its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lies {
    Here,
    /// The engine has it.
    Away,
}

impl Lies {
    const fn here(self) -> bool {
        matches!(self, Self::Here)
    }
}

/// What may be done for a client now, as its tickets and the frames' blocks say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Ready {
    /// A block for a frame.
    pub block: Lies,
    /// The last frame of the client.
    pub frame: Lies,
    /// The last word of its lane.
    pub word: Lies,
    /// The last question to it.
    pub query: Lies,
    /// The last watch of its TIDs.
    pub watch: Lies,
}

impl Ready {
    /// Of an access point that gave its tickets back.
    pub const NOTHING: Self = Self {
        block: Lies::Away,
        frame: Lies::Away,
        word: Lies::Away,
        query: Lies::Away,
        watch: Lies::Away,
    };

    /// Whether a block is here.
    const fn block(self) -> bool {
        self.block.here()
    }

    /// Whether no frame of the client is on its way.
    const fn quiet(self) -> bool {
        self.frame.here()
    }

    /// Whether no word of its lane is.
    const fn word(self) -> bool {
        self.word.here()
    }

    /// Whether no question to it is.
    const fn query(self) -> bool {
        self.query.here()
    }

    /// Whether its TIDs are not watched.
    const fn watch(self) -> bool {
        self.watch.here()
    }

    /// Whether a frame of the client may go.
    const fn frame(self) -> bool {
        self.block() && self.quiet()
    }

    /// Whether a frame that needs the client's link may go: nothing that makes the link or ends it
    /// is on its way.
    const fn on_link(self) -> bool {
        self.frame() && self.word()
    }

    /// Whether nothing of the client is on its way.
    pub const fn rests(self) -> bool {
        self.quiet() && self.word() && self.query() && self.watch()
    }
}

/// What a word of the client's lane came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Told {
    Linked(Done),
    Read(Option<ClientReading>),
    /// What nobody waits for but the next word.
    Nothing,
}

/// The formats a client receives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientFormat {
    NonHt,
    Ht(HtPeerCapabilities),
    /// HE at 20 MHz, of a network that has it.
    He(HtPeerCapabilities, HeCapabilities),
}

impl ClientFormat {
    /// What a client that said `ht` and `he` of itself receives of a network, which `serves` HE or has none. An HE client has
    /// HT too in 2.4 GHz, and HE-MCS 0 to 7 of one stream both ways (IEEE Std 802.11-2024, 26.17.1 and 27.1.1): one that says
    /// less is served without HE.
    pub(crate) fn of(
        ht: Option<HtPeerCapabilities>,
        he: Option<HeCapabilities>,
        serves: Option<&HeNetwork>,
    ) -> Self {
        match (ht, he.filter(|he| he.has_one_stream()), serves) {
            (None, _, _) => Self::NonHt,
            (Some(ht), Some(he), Some(_)) => Self::He(ht, he),
            (Some(ht), None, _) | (Some(ht), _, None) => Self::Ht(ht),
        }
    }

    /// Its HT capabilities; none of one without HT.
    pub(crate) const fn ht(self) -> Option<HtPeerCapabilities> {
        match self {
            Self::NonHt => None,
            Self::Ht(ht) | Self::He(ht, _) => Some(ht),
        }
    }
}

/// What a client's association request made known of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientFacts {
    /// The legacy rates that the client and the BSS share.
    pub legacy_rates: NegotiatedLegacyRates,
    /// The shortest DSSS preamble the client receives.
    pub preamble: DsssPreamble,
    pub format: ClientFormat,
    pub qos: PeerQos,
    /// Its signal over the noise floor in the request.
    pub link_metric: LinkMetric,
    /// How long it may sleep before it listens to a beacon: its Listen Interval.
    pub sleeps: Duration,
}

impl ClientFacts {
    /// What the rate controller of its link is made of. It is as wide as it receives: the port's
    /// channel says how wide a frame goes.
    pub(crate) fn rates(&self) -> LinkRates {
        LinkRates {
            peer: RatePeer {
                legacy_rates: self.legacy_rates,
                format: match self.format {
                    ClientFormat::NonHt => PeerFormat::NonHt,
                    ClientFormat::Ht(ht) => PeerFormat::Ht {
                        width: if ht.supports_40_mhz() {
                            Width::Mhz40
                        } else {
                            Width::Mhz20
                        },
                        ht,
                    },
                    ClientFormat::He(ht, capabilities) => PeerFormat::He {
                        ht,
                        he: HePeer {
                            capabilities,
                            extended_range_single_user_permitted: true,
                        },
                    },
                },
            },
            metric: self.link_metric,
        }
    }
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
    /// It did not answer a message that brought it the group's new key, or any of its repeats.
    GroupKeyTimeout,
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

/// What a client's authentication proved, the lesser first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Proof {
    /// Nothing: Open System, whose frame anybody can forge.
    Open,
    /// That it knows the network's password, by SAE. Its PMK is the
    /// network's PMKSA of its address.
    Sae,
}

/// State 2 (IEEE Std 802.11-2024, 11.3.1): the client may associate.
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
    Rsn {
        handshake: RsnApHandshake,
        /// Whether the association protects its robust management frames: both sides are able to
        /// (IEEE Std 802.11-2024, 12.6.3).
        management: FrameProtection,
    },
}

/// Where the acceptance of an association stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Accepting {
    /// The client did not answer whether it holds its earlier association, whose management
    /// frames its key protects: it is told under that key that the association ends, since the
    /// request that ends it may be forged (IEEE Std 802.11-2024, 11.3.5.3, k) and 11.3.5.5,
    /// j)). One that sent the request has no key any more and ignores it.
    Tell,
    /// The end of that frame is awaited.
    Told,
    /// The client's earlier link ends first, and its key with it.
    Unlink,
    /// The rates of its frames begin from what its request made known.
    Announce,
    /// The link of this association is made, held: it passes the
    /// handshake's EAPOL and no data.
    Link,
    /// The response goes, once the link is made.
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
    /// The message goes. A Message 3 names the last packet number of the group's key as it goes
    /// (IEEE Std 802.11-2024, 12.7.2), first or repeated: the engine is asked for it before each.
    Send(Attempt),
    /// It was asked.
    Asked(Attempt),
    /// This is the number: the Message 3 goes with it at once.
    Numbered(Attempt, CcmpPacketNumber),
    /// The message is on its way.
    Out(Attempt),
    Await(Attempt, Instant),
}

/// Which of the group's keys a client was told of, against the newest that there are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Names {
    Newest,
    Older,
    /// One of its messages named these and one those, and which the client took is not asked.
    Either,
}

impl Names {
    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Newest, Self::Newest) => Self::Newest,
            (Self::Older, Self::Older) => Self::Older,
            (Self::Newest | Self::Older | Self::Either, _) => Self::Either,
        }
    }

    /// Whether who was told so may know the newest.
    const fn ends(self) -> Ended {
        match self {
            Self::Newest | Self::Either => Ended::Knowing,
            Self::Older => Ended::Nobody,
        }
    }
}

/// Whether an association ended that had been told of the group's newest key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ended {
    Nobody,
    Knowing,
}

impl Ended {
    pub const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nobody, Self::Nobody) => Self::Nobody,
            (Self::Knowing, _) | (_, Self::Knowing) => Self::Knowing,
        }
    }
}

/// Whether the clients that are open know the group's newest key, and none is being told of the one in use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Knows {
    All,
    NotYet,
}

/// Where the last packet number under the group's newest key is from, which a client is told with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Numbers {
    /// No frame went under it.
    None,
    /// The engine changes to it at this moment, and nobody is told until it has.
    Unsettled,
    /// The engine says it.
    Engines,
}

/// How the clients may be told of the group's newest key at a step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Telling {
    pub numbers: Numbers,
    /// Whether another client may be: its message lies in the engine with a block until a client that sleeps wakes.
    pub another: Lies,
}

/// Who has a client's pairwise key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pairwise {
    /// The handshake alone: it goes before the next Message 3.
    Ours,
    /// The engine too: it went with a Message 3, before the message, so that a protected
    /// Message 4 is readable. Those that went named this key of the group's.
    Given(Names),
}

impl Pairwise {
    /// A Message 3 went that named this key of the group's.
    pub const fn given(self, names: Names) -> Self {
        Self::Given(match self {
            Self::Ours => names,
            Self::Given(before) => before.and(names),
        })
    }
}

/// What an open client of a protected network knows of the group's keys.
pub(crate) struct OfGroup {
    /// By which it is told.
    connected: RsnApConnected,
    told: ToldOfGroup,
}

/// Whether an open client knows the newest key of its group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToldOfGroup {
    Knows,
    /// It is told, as far as this.
    Hears(Exchanging),
}

impl ToldOfGroup {
    /// Nothing went yet.
    const BEGINS: Self = Self::Hears(Exchanging::Send(Attempt::constant::<0>()));

    /// Whether the client may know the key.
    const fn ends(self) -> Ended {
        match self {
            Self::Hears(
                Exchanging::Send(attempt)
                | Exchanging::Asked(attempt)
                | Exchanging::Numbered(attempt, _),
            ) if attempt.get() == 0 => Ended::Nobody,
            Self::Knows | Self::Hears(_) => Ended::Knowing,
        }
    }
}

/// State 3: associated, the four-way handshake running, the controlled port
/// closed.
pub(crate) struct Handshaking {
    pub peer: Peer,
    pub facts: ClientFacts,
    pub handshake: RsnApHandshake,
    /// Whether the association protects its robust management frames, as its start said.
    pub management: FrameProtection,
    pub step: Exchanging,
    pub key: Pairwise,
}

impl Handshaking {
    /// Whether the client's robust management frames are protected: those of an association that
    /// protects them, from the moment its key is known.
    const fn shielded(&self) -> bool {
        matches!(self.management, FrameProtection::Protected) && self.handshake.ptk().is_some()
    }

    /// How the client is told of its end: under its key once the engine has it.
    const fn farewells(&self) -> FrameProtection {
        match self.key {
            Pairwise::Given(_) if self.shielded() => FrameProtection::Protected,
            Pairwise::Given(_) | Pairwise::Ours => FrameProtection::Unprotected,
        }
    }
}

/// Who was told that a client is authorized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Announced {
    /// Nobody: the engine, which has its link held, lets the data go first.
    Nobody,
    /// The engine. The application is next.
    Engine,
    Everyone,
}

/// When an authorized client's silence is asked after.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Watch {
    Until(Instant),
    /// It was asked after and not heard: the client leaves.
    Silent,
}

/// Whether the engine is asked when a client was last heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reading {
    Idle,
    Asked,
}

/// State 4: the controlled port is open.
pub(crate) struct Authorized {
    pub peer: Peer,
    pub facts: ClientFacts,
    pub announced: Announced,
    pub watch: Watch,
    pub reading: Reading,
    /// By which its keys were made; an open network's client has none.
    akm: Option<Akm>,
    /// Of a protected network.
    group: Option<OfGroup>,
    pub management: Management,
    pub agreements: Agreements,
}

/// The agreements for what is sent to an authorized client.
pub(crate) enum Agreements {
    /// The policy negotiates none.
    Nothing,
    Negotiated(Negotiator),
}

impl Agreements {
    const fn get(&self) -> Option<&Negotiator> {
        match self {
            Self::Nothing => None,
            Self::Negotiated(agreements) => Some(agreements),
        }
    }

    const fn get_mut(&mut self) -> Option<&mut Negotiator> {
        match self {
            Self::Nothing => None,
            Self::Negotiated(agreements) => Some(agreements),
        }
    }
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
    /// A Disassociation, then a Deauthentication for the second reason.
    Disassociation(ReasonCode, ReasonCode),
    Deauthentication(ReasonCode),
    /// Nothing more is said.
    Silent,
}

impl Farewell {
    /// What a client that leaves for `cause` is told.
    ///
    /// SOURCE(esp32s31): the vendor's: inactivity and the access point's stop are a Disassociation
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
            (ApLeaveCause::Inactivity, _) => Self::Disassociation(
                ReasonCode::INACTIVITY,
                ReasonCode::PREVIOUS_AUTHENTICATION_INVALID,
            ),
            // An access point that stops leaves its BSS: IEEE Std 802.11-2024, Table 9-79, has 8 for the
            // Disassociation and 3 for the Deauthentication of a station that leaves. The vendor says 2 in
            // both (the source above), that the previous authentication is no longer valid, which a client
            // may take for a refusal. Ours departs from the vendor here.
            (ApLeaveCause::Stopped, Stage::Associated) => {
                Self::Disassociation(ReasonCode::DISASSOC_LEAVING, ReasonCode::DEAUTH_LEAVING)
            }
            (ApLeaveCause::Stopped, Stage::Authenticated) => {
                Self::Deauthentication(ReasonCode::DEAUTH_LEAVING)
            }
            (ApLeaveCause::HandshakeTimeout, _) => {
                Self::Deauthentication(ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT)
            }
            // SOURCE: IEEE Std 802.11-2024, 12.7.7.4; hostapd 2.12, `src/ap/wpa_auth.c`,
            // `SM_STATE(WPA_PTK_GROUP, KEYERROR)`.
            (ApLeaveCause::GroupKeyTimeout, _) => {
                Self::Deauthentication(ReasonCode::GROUP_KEY_HANDSHAKE_TIMEOUT)
            }
            (
                ApLeaveCause::AssociationTimeout
                | ApLeaveCause::SecurityMismatch
                | ApLeaveCause::Removed,
                _,
            ) => Self::Deauthentication(ReasonCode::PREVIOUS_AUTHENTICATION_INVALID),
        }
    }

    /// The next frame, its reason and what is said after it.
    const fn frame(self) -> Option<(ApPeerDisconnectKind, ReasonCode, Self)> {
        match self {
            Self::Disassociation(reason, then) => Some((
                ApPeerDisconnectKind::Disassociation,
                reason,
                Self::Deauthentication(then),
            )),
            Self::Deauthentication(reason) => {
                Some((ApPeerDisconnectKind::Deauthentication, reason, Self::Silent))
            }
            Self::Silent => None,
        }
    }
}

/// Where a client is told that it leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Under {
    /// At its address: it has no link.
    Nobody,
    /// Over its link, which ends behind the last word. A client whose management frames are
    /// protected is told under its key.
    Link(FrameProtection),
}

/// Where a client's leave stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leave {
    Say(Farewell, Under),
    /// The second of two farewells, behind the first: if that one waited in vain for a client that sleeps, nobody listens.
    Behind(Farewell, Under),
    /// The link of a client that is told nothing ends.
    Unlink,
    /// What is on its way ends.
    Clear,
}

/// The client leaves: what is out for it ends, and nothing new begins.
pub(crate) struct Leaving {
    pub peer: Peer,
    pub stage: Stage,
    pub cause: ApLeaveCause,
    /// How long it may sleep: each farewell waits for it as long.
    pub sleeps: Duration,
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
    /// Whether SAE proved it for the association that it asks for or makes: not one that is authorized.
    pub const fn proves_itself_by_sae(&self) -> bool {
        match self {
            Self::Authenticated(client) => matches!(client.proof, Proof::Sae),
            Self::Associating(Associating {
                start: Start::Rsn { handshake, .. },
                ..
            })
            | Self::Handshaking(Handshaking { handshake, .. }) => {
                matches!(handshake.akm(), Akm::Sae)
            }
            Self::Free
            | Self::Associating(_)
            | Self::Authorized(_)
            | Self::Leaving(_)
            | Self::Left(..) => false,
        }
    }

    /// Whether the client's robust management frames are protected, its key known.
    pub const fn shielded(&self) -> bool {
        match self {
            Self::Handshaking(client) => client.shielded(),
            Self::Authorized(client) => matches!(client.management, Management::Ccmp(_)),
            Self::Free
            | Self::Authenticated(_)
            | Self::Associating(_)
            | Self::Leaving(_)
            | Self::Left(..) => false,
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

/// What a client owes, as the view of the state that owes it.
pub(crate) enum Owes<'p> {
    AuthenticationResponse(Response<'p>),
    /// Tell what the accepted association made known of the client.
    Announce(Announce<'p>),
    /// Make the link of an accepted association, held.
    Link(MakeLink<'p>),
    AssociationResponse(AssociationResponse<'p>),
    Message1(Message1<'p>, Sending<'p>),
    /// With the group's last packet number.
    Message3(Message3<'p>, Sending<'p>, CcmpPacketNumber),
    /// The group's newest key, for a client whose port is open, with its last packet number.
    GroupMessage1(TellsKey<'p>, CcmpPacketNumber),
    /// Ask the engine what it knows of the client and of the group.
    Read(Read<'p>),
    /// Let the link's data go.
    Release(Release<'p>),
    Joined(Joined<'p>),
    /// An SA Query frame under the client's key.
    SaQuery(OwedSaQuery<'p>),
    /// Something of the agreements for what is sent to it.
    Agreements(Settles),
    Unlink(EndLink<'p>),
    Farewell(SayFarewell<'p>),
    Left(Left<'p>),
}

/// The response to an Authentication.
pub(crate) struct Response<'p>(&'p mut Answer);

impl Response<'_> {
    pub const fn went(self) {
        *self.0 = Answer::Out;
    }
}

/// What an accepted association made known of its client.
pub(crate) struct Announce<'p> {
    pub facts: ClientFacts,
    step: &'p mut Accepting,
}

impl Announce<'_> {
    pub const fn went(self) {
        *self.step = Accepting::Link;
    }
}

/// The link of an accepted association.
pub(crate) struct MakeLink<'p> {
    /// Whether the client's robust management frames are protected.
    pub management: FrameProtection,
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
    /// Its delivery authorizes the client of an open network, whose data goes then.
    pub then: Then,
    step: &'p mut Accepting,
}

impl AssociationResponse<'_> {
    pub fn went(self) {
        *self.step = Accepting::Responding;
    }
}

/// One transmission of a handshake's message, apart from the message.
pub(crate) struct Sending<'p> {
    attempt: Attempt,
    step: &'p mut Exchanging,
    pub key: &'p mut Pairwise,
    /// Whether the client has QoS, as its link says.
    pub qos: PeerQos,
    /// Whether the client protects its management frames: its Message 3 has the IGTK then.
    pub management: FrameProtection,
}

impl Sending<'_> {
    pub const fn went(self) {
        *self.step = Exchanging::Out(self.attempt);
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

/// A Group Message 1 that goes, and what it takes.
pub(crate) struct TellsKey<'p> {
    pub connected: &'p mut RsnApConnected,
    attempt: Attempt,
    told: &'p mut ToldOfGroup,
    pub qos: PeerQos,
    /// How long the client may sleep: the message waits for it as long.
    pub sleeps: Duration,
    /// Whether it has the IGTK too: where the client protects its management frames.
    pub management: FrameProtection,
}

impl TellsKey<'_> {
    pub const fn went(self) {
        *self.told = ToldOfGroup::Hears(Exchanging::Out(self.attempt));
    }

    /// As [`Sending::unsent`].
    pub fn unsent(self, now: Instant, policy: &ApPolicyValues) {
        let until = now.saturating_add(window(self.attempt, Reached::No, policy));
        *self.told = ToldOfGroup::Hears(Exchanging::Await(self.attempt, until));
    }
}

/// The engine is asked, in two states.
pub(crate) enum Read<'p> {
    /// For the number that a Message 3 names.
    Handshaking(&'p mut Exchanging, Attempt),
    /// When the client was last heard.
    Authorized(&'p mut Reading),
    /// For the number that a Group Message 1 names.
    Group(&'p mut Reading, &'p mut ToldOfGroup, Attempt),
}

impl Read<'_> {
    pub const fn went(self) {
        match self {
            Self::Handshaking(step, attempt) => *step = Exchanging::Asked(attempt),
            Self::Authorized(reading) => *reading = Reading::Asked,
            Self::Group(reading, told, attempt) => {
                *reading = Reading::Asked;
                *told = ToldOfGroup::Hears(Exchanging::Asked(attempt));
            }
        }
    }
}

/// The engine lets an authorized client's data go.
pub(crate) struct Release<'p>(&'p mut Announced);

impl Release<'_> {
    pub const fn went(self) {
        *self.0 = Announced::Engine;
    }
}

/// The application is told of an authorized client.
pub(crate) struct Joined<'p> {
    /// How its link is protected.
    pub security: LinkSecurity,
    announced: &'p mut Announced,
}

impl Joined<'_> {
    pub const fn went(self) {
        *self.announced = Announced::Everyone;
    }
}

/// A step of the agreements for what is sent to a client: of a [`Negotiator`], which moved as it was asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Settles {
    /// The engine hears what the TID has.
    Tells(WmmUserPriority, Agreed),
    /// The client is told of an end.
    Ends(OwedDelba),
    /// The client is asked.
    Asks(AgreementAsk),
    /// The engine watches these.
    Watches(Priorities),
}

/// The link ends, in two states.
pub(crate) enum EndLink<'p> {
    Associating(&'p mut Accepting),
    Leaving(&'p mut Leave),
}

impl EndLink<'_> {
    pub const fn went(self) {
        match self {
            Self::Associating(step) => *step = Accepting::Announce,
            Self::Leaving(step) => *step = Leave::Clear,
        }
    }
}

/// A frame that tells a leaving client.
pub(crate) struct SayFarewell<'p> {
    pub kind: ApPeerDisconnectKind,
    pub reason: ReasonCode,
    pub under: Under,
    /// How long the client may sleep: the frame waits for it as long.
    pub sleeps: Duration,
    step: Saying<'p>,
}

/// The states that tell a client of an end.
enum Saying<'p> {
    Associating(&'p mut Accepting),
    /// With what follows it.
    Leaving(&'p mut Leave, Leave),
}

impl SayFarewell<'_> {
    /// What follows the frame: the client's link ends behind the last one.
    pub const fn then(&self) -> Then {
        match (&self.step, self.under) {
            (_, Under::Nobody) => Then::Nothing,
            (Saying::Leaving(_, Leave::Clear), Under::Link(_)) => Then::Unlink,
            (Saying::Associating(_) | Saying::Leaving(..), Under::Link(_)) => Then::Farewell,
        }
    }

    pub const fn went(self) {
        match self.step {
            Saying::Associating(step) => *step = Accepting::Told,
            Saying::Leaving(step, next) => *step = next,
        }
    }

    /// The frame was not made: nothing more is said, and the link ends by itself.
    pub const fn unsaid(self) {
        match (self.step, self.under) {
            (Saying::Associating(step), _) => *step = Accepting::Unlink,
            (Saying::Leaving(step, _), Under::Link(_)) => *step = Leave::Unlink,
            (Saying::Leaving(step, _), Under::Nobody) => *step = Leave::Clear,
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
        (0, Reached::No) => policy.handshake_first.get(),
        (_, Reached::Yes | Reached::No) => policy.handshake_later.get(),
    }
}

/// The repeat behind the transmission `attempt`, as many as the policy has.
fn next_attempt(attempt: Attempt, policy: &ApPolicyValues) -> Option<Attempt> {
    attempt
        .next()
        .filter(|next| next.get() <= policy.handshake_repeats.get())
}

/// Why a client's EAPOL changed nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EapolRefused {
    /// No handshake runs, or the network has no PMK of it any more.
    State,
    /// The handshake refused it.
    Handshake,
}

/// One client's place.
pub(crate) struct Place {
    pub client: Client,
    /// What became here since the run asked last ([`Self::take_ended`]).
    ended: Ended,
}

impl Place {
    pub const fn new() -> Self {
        Self {
            client: Client::Free,
            ended: Ended::Nobody,
        }
    }

    /// Whether an association ended here since this was asked last, that had been told of the group's newest key.
    pub const fn take_ended(&mut self) -> Ended {
        core::mem::replace(&mut self.ended, Ended::Nobody)
    }

    /// Whether the engine may change the group's key, as far as this client goes.
    pub const fn knows(&self) -> Knows {
        match &self.client {
            Client::Authorized(Authorized {
                group:
                    Some(OfGroup {
                        told: ToldOfGroup::Hears(_),
                        ..
                    }),
                ..
            }) => Knows::NotYet,
            // The number that it is to be told with the key in use: under the next one it would be of another.
            Client::Handshaking(Handshaking {
                step: Exchanging::Asked(_) | Exchanging::Numbered(..),
                ..
            }) => Knows::NotYet,
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => Knows::All,
        }
    }

    /// Whether a frame for the client may wait in the engine for its waking: a message of the group's newest key, or its
    /// number is on its way, or a farewell.
    pub const fn may_wait(&self, ready: Ready) -> bool {
        matches!(self.client, Client::Leaving(_)) && !ready.frame() || self.is_told()
    }

    /// Whether it is being told of the group's newest key.
    const fn is_told(&self) -> bool {
        matches!(
            self.client,
            Client::Authorized(Authorized {
                group: Some(OfGroup {
                    told: ToldOfGroup::Hears(
                        Exchanging::Asked(_) | Exchanging::Numbered(..) | Exchanging::Out(_)
                    ),
                    ..
                }),
                ..
            })
        )
    }

    /// There is a newer key of the group's than the client was told of: it is told from here on. One whose handshake runs is
    /// told once its port is open.
    pub const fn renews(&mut self) {
        match &mut self.client {
            Client::Authorized(Authorized {
                group: Some(group), ..
            }) => {
                group.connected.begins();
                group.told = ToldOfGroup::BEGINS;
            }
            Client::Handshaking(Handshaking {
                key: Pairwise::Given(names),
                ..
            }) => *names = Names::Older,
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
    }

    /// The association that is here ends.
    const fn ends(&mut self) {
        let ended = match &self.client {
            Client::Authorized(Authorized {
                group: Some(group), ..
            }) => group.told.ends(),
            Client::Handshaking(Handshaking {
                key: Pairwise::Given(names),
                ..
            }) => names.ends(),
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => Ended::Nobody,
        };
        self.ended = self.ended.and(ended);
    }

    /// Whether the place may be given to a client.
    pub const fn vacant(&self, ready: Ready) -> bool {
        matches!(self.client, Client::Free) && ready.rests()
    }

    /// End the client for `cause`: it is told, then its link ends. A free place and a leaving
    /// client stay as they are.
    pub fn leave(&mut self, cause: ApLeaveCause) {
        // One whose port is open may sleep. Another asks to be taken in, and listens.
        let sleeps = match &self.client {
            // A network that stops waits for nobody.
            Client::Authorized(client) if cause != ApLeaveCause::Stopped => client.facts.sleeps,
            Client::Authorized(_)
            | Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Leaving(_)
            | Client::Left(..) => Duration::ZERO,
        };
        let (peer, stage, under) = match &self.client {
            Client::Free | Client::Leaving(_) | Client::Left(..) => return,
            Client::Authenticated(client) => (client.peer, Stage::Authenticated, Under::Nobody),
            Client::Associating(client) => (
                client.peer,
                Stage::Associated,
                match client.step {
                    Accepting::Tell | Accepting::Told => Under::Link(FrameProtection::Protected),
                    Accepting::Announce | Accepting::Link => Under::Nobody,
                    Accepting::Unlink
                    | Accepting::Respond
                    | Accepting::Responding
                    | Accepting::Unheard => Under::Link(FrameProtection::Unprotected),
                },
            ),
            Client::Handshaking(client) => (
                client.peer,
                Stage::Associated,
                Under::Link(client.farewells()),
            ),
            Client::Authorized(client) => (
                client.peer,
                Stage::Associated,
                Under::Link(match client.management {
                    Management::Ccmp(_) => FrameProtection::Protected,
                    Management::Open => FrameProtection::Unprotected,
                }),
            ),
        };
        let step = match (Farewell::of(cause, stage), under) {
            (Farewell::Silent, Under::Link(_)) => Leave::Unlink,
            (Farewell::Silent, Under::Nobody) => Leave::Clear,
            (farewell, _) => Leave::Say(farewell, under),
        };
        self.ends();
        self.client = Client::Leaving(Leaving {
            peer,
            stage,
            cause,
            sleeps,
            step,
        });
    }

    /// The client's accepted association begins: an earlier one's link ends first. A free place and a leaving client stay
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
            Client::Authenticated(client) => (client.peer, Accepting::Announce),
            Client::Associating(client) => (
                client.peer,
                match client.step {
                    step @ (Accepting::Tell | Accepting::Told | Accepting::Unlink) => step,
                    // The rates begin from this request's facts.
                    Accepting::Announce | Accepting::Link => Accepting::Announce,
                    // The link was made of the earlier request's facts.
                    Accepting::Respond | Accepting::Responding | Accepting::Unheard => {
                        Accepting::Unlink
                    }
                },
            ),
            Client::Handshaking(client) => (client.peer, Accepting::Unlink),
            Client::Authorized(client) => (
                client.peer,
                match client.management {
                    // It was asked and did not answer (`Self::passage`).
                    Management::Ccmp(_) => Accepting::Tell,
                    Management::Open => Accepting::Unlink,
                },
            ),
        };
        self.ends();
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
    pub fn settle(&mut self, now: Instant, ready: Ready, policy: &ApPolicyValues) {
        match &mut self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
                if *until <= now =>
            {
                self.leave(ApLeaveCause::AssociationTimeout);
            }
            Client::Associating(client) => {
                if client.step == Accepting::Told && ready.quiet() {
                    client.step = Accepting::Unlink;
                }
            }
            Client::Handshaking(client) => {
                if let Exchanging::Await(attempt, until) = client.step
                    && until <= now
                {
                    match next_attempt(attempt, policy) {
                        Some(next) => client.step = Exchanging::Send(next),
                        None => self.leave(ApLeaveCause::HandshakeTimeout),
                    }
                }
                // Another frame took the last block, and the group's numbers go on: the engine is
                // asked again.
                if let Client::Handshaking(client) = &mut self.client
                    && let Exchanging::Numbered(attempt, _) = client.step
                    && !ready.block()
                {
                    client.step = Exchanging::Send(attempt);
                }
            }
            Client::Authorized(Authorized {
                watch: Watch::Silent,
                ..
            }) => self.leave(ApLeaveCause::Inactivity),
            Client::Authorized(client) => {
                if let Some(OfGroup { told, .. }) = &mut client.group {
                    match *told {
                        ToldOfGroup::Hears(Exchanging::Await(attempt, until)) if until <= now => {
                            match next_attempt(attempt, policy) {
                                Some(next) => {
                                    *told = ToldOfGroup::Hears(Exchanging::Send(next));
                                }
                                None => return self.leave(ApLeaveCause::GroupKeyTimeout),
                            }
                        }
                        // As of a Message 3 below.
                        ToldOfGroup::Hears(Exchanging::Numbered(attempt, _)) if !ready.block() => {
                            *told = ToldOfGroup::Hears(Exchanging::Send(attempt));
                        }
                        ToldOfGroup::Hears(_) | ToldOfGroup::Knows => {}
                    }
                }
                if let Management::Ccmp(protection) = &mut client.management {
                    protection.settle(now, policy);
                }
                if let Some(agreements) = client.agreements.get_mut() {
                    agreements.tick(now);
                }
            }
            Client::Free | Client::Authenticated(_) | Client::Leaving(_) | Client::Left(..) => {}
        }
        // A leave may begin here and have nothing to do.
        if let Client::Leaving(client) = &mut self.client
            && client.step == Leave::Clear
            && ready.rests()
        {
            self.client = match client.stage {
                Stage::Associated => Client::Left(client.peer, client.cause),
                Stage::Authenticated => Client::Free,
            };
        }
    }

    /// What the settled client owes at `now` and to whom, as far as it is `ready`; `None` while it
    /// waits. `telling` is of the group's newest key.
    pub fn owes(
        &mut self,
        now: Instant,
        ready: Ready,
        telling: Telling,
    ) -> Option<(IndividualAddress, Owes<'_>)> {
        let Self { client, .. } = self;
        let address = client.peer()?.address;
        let owes = match *client {
            Client::Free => None,
            // It replaces its state: what it says is copied out.
            Client::Left(_, cause) => Some(Owes::Left(Left { cause, client })),
            Client::Authenticated(Authenticated {
                response: ref mut answer,
                ..
            }) => (*answer == Answer::Owed && ready.frame())
                .then_some(Owes::AuthenticationResponse(Response(answer))),
            Client::Associating(ref mut client) => client.owes(ready),
            Client::Handshaking(Handshaking {
                ref facts,
                ref mut handshake,
                management,
                ref mut step,
                ref mut key,
                ..
            }) => match (*step, handshake.message()) {
                (Exchanging::Send(attempt), RsnApMessage::Message1(message)) if ready.on_link() => {
                    let qos = facts.qos;
                    let sending = Sending { attempt, step, key, qos, management };
                    Some(Owes::Message1(message, sending))
                }
                (Exchanging::Send(attempt), RsnApMessage::Message3(_))
                    if ready.on_link() && telling.numbers != Numbers::Unsettled =>
                {
                    Some(Owes::Read(Read::Handshaking(step, attempt)))
                }
                (Exchanging::Numbered(attempt, number), RsnApMessage::Message3(message))
                    if ready.on_link() =>
                {
                    let qos = facts.qos;
                    let sending = Sending { attempt, step, key, qos, management };
                    Some(Owes::Message3(message, sending, number))
                }
                (
                    Exchanging::Send(_)
                    | Exchanging::Asked(_)
                    // Only a Message 3 has a number.
                    | Exchanging::Numbered(..)
                    | Exchanging::Out(_)
                    | Exchanging::Await(..),
                    _,
                ) => None,
            },
            Client::Authorized(ref mut client) => client.owes(now, ready, telling),
            Client::Leaving(Leaving {
                sleeps,
                ref mut step,
                ..
            }) => match *step {
                Leave::Unlink => ready.word().then_some(Owes::Unlink(EndLink::Leaving(step))),
                Leave::Say(farewell, under) | Leave::Behind(farewell, under) => {
                    let goes = match under {
                        Under::Nobody => ready.frame(),
                        // It may wait in the engine, with its block.
                        Under::Link(_) => ready.on_link() && telling.another.here(),
                    };
                    let (kind, reason, next) = farewell.frame().filter(|_| goes)?;
                    let next = match next {
                        Farewell::Silent => Leave::Clear,
                        next @ (Farewell::Disassociation(..) | Farewell::Deauthentication(_)) => {
                            Leave::Behind(next, under)
                        }
                    };
                    Some(Owes::Farewell(SayFarewell {
                        kind,
                        reason,
                        under,
                        sleeps,
                        step: Saying::Leaving(step, next),
                    }))
                }
                Leave::Clear => None,
            },
        }?;
        Some((address, owes))
    }

    /// The place's frame ended.
    pub fn frame_ended(&mut self, end: FrameEnd, now: Instant, policy: &ApPolicyValues) {
        match &mut self.client {
            Client::Authenticated(client) if client.response == Answer::Out => {
                client.response = Answer::Given;
                // The time of a proof by SAE is the proof's: an Open System
                // request, which anybody can forge, does not renew it.
                if end == FrameEnd::Delivered && client.proof == Proof::Open {
                    client.until = now.saturating_add(policy.association.get());
                }
            }
            Client::Associating(client) if client.step == Accepting::Responding => {
                if end == FrameEnd::Delivered {
                    // The client has its response: an RSN association starts
                    // its handshake, an open one is authorized.
                    let (peer, facts) = (client.peer, client.facts);
                    // The start moves into the client's next state, and what
                    // is borrowed gives a value up only for another:
                    // `Start::Open` holds nothing and lies there until the
                    // assignment that this expression ends in.
                    self.client = match core::mem::replace(&mut client.start, Start::Open) {
                        // Its data goes since the delivery of the response.
                        Start::Open => Client::Authorized(Authorized::new(
                            (peer, facts),
                            Announced::Engine,
                            (None, Management::Open),
                            now,
                            policy,
                        )),
                        Start::Rsn {
                            handshake,
                            management,
                        } => Client::Handshaking(Handshaking {
                            peer,
                            facts,
                            handshake,
                            management,
                            step: Exchanging::Send(Attempt::constant::<0>()),
                            key: Pairwise::Ours,
                        }),
                    };
                    if let Client::Authorized(client) = &mut self.client {
                        client.begins(None, policy);
                    }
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
                        (FrameEnd::Delivered, None) => Reached::Yes,
                        (FrameEnd::Delivered, Some(_))
                        | (FrameEnd::NotAcknowledged | FrameEnd::NotSent(_), _) => Reached::No,
                    };
                    client.step = Exchanging::Await(
                        attempt,
                        now.saturating_add(window(attempt, reached, policy)),
                    );
                }
            }
            // There is one frame at a time, so it is this exchange's where that waits for one.
            Client::Authorized(Authorized {
                group:
                    Some(OfGroup {
                        told: told @ ToldOfGroup::Hears(Exchanging::Out(_)),
                        ..
                    }),
                ..
            }) => {
                let ToldOfGroup::Hears(Exchanging::Out(attempt)) = *told else {
                    return;
                };
                let reached = match end {
                    FrameEnd::Delivered => Reached::Yes,
                    // One that waited for its whole time for a client that sleeps had its chance: the beacons of a Listen
                    // Interval said that it is there.
                    FrameEnd::NotAcknowledged | FrameEnd::NotSent(_) => Reached::No,
                };
                let until = now.saturating_add(window(attempt, reached, policy));
                *told = ToldOfGroup::Hears(Exchanging::Await(attempt, until));
            }
            Client::Authorized(Authorized {
                management: Management::Ccmp(protection),
                ..
            }) => protection.frame_ended(end),
            Client::Leaving(Leaving {
                step: step @ Leave::Behind(_, Under::Link(_)),
                sleeps,
                ..
            }) if end == FrameEnd::NotSent(Unsent::Over) && *sleeps != Duration::ZERO => {
                *step = Leave::Unlink
            }
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => {}
        }
    }

    /// The question to the client ended at `now`: there is one at a time, and whoever asked it waits for
    /// it. Nobody waits for the end of a DELBA.
    pub fn question_ended(&mut self, end: FrameEnd, now: Instant) {
        let Client::Authorized(client) = &mut self.client else {
            return;
        };
        if let Management::Ccmp(protection) = &mut client.management {
            protection.question_ended(end);
        }
        if let Some(agreements) = client.agreements.get_mut() {
            agreements.asked(
                match end {
                    FrameEnd::Delivered => RequestEnd::Delivered,
                    FrameEnd::NotAcknowledged => RequestEnd::Unanswered,
                    FrameEnd::NotSent(_) => RequestEnd::NotSent,
                },
                now,
            );
        }
    }

    /// The client's TIDs that were watched say `what` at `now`.
    pub fn watched(&mut self, what: Watched, now: Instant) {
        if let Client::Authorized(Authorized {
            agreements: Agreements::Negotiated(agreements),
            ..
        }) = &mut self.client
        {
            match what {
                Watched::Wants(tids) => agreements.wants(tids, now),
                Watched::Idle(tids) => agreements.idle(tids),
                // The engine has no link of it, and nothing comes of any agreement.
                Watched::Over => agreements.associate(BlockAckAdmission::Refused),
            }
        }
    }

    /// Take the Block Ack Action of the client that its key opened, or that came open where the client's
    /// management frames are not protected.
    ///
    /// # Errors
    ///
    /// The client's state has no use for it.
    pub fn on_block_ack(&mut self, action: BlockAckAction) -> Result<(), NoUse> {
        let Client::Authorized(Authorized {
            agreements: Agreements::Negotiated(agreements),
            ..
        }) = &mut self.client
        else {
            return Err(NoUse);
        };
        agreements.heard(action);
        Ok(())
    }

    /// The last word of the client's lane came to `told`.
    pub fn told(&mut self, told: Told, now: Instant, policy: &ApPolicyValues) {
        match (&mut self.client, told) {
            // The radio stopped, and there is no link to answer over: the client asks again.
            (Client::Associating(client), Told::Linked(Done::Stopped))
                if client.step == Accepting::Respond =>
            {
                client.step = Accepting::Unheard;
            }
            (Client::Handshaking(client), Told::Read(reading)) => {
                if let Exchanging::Asked(attempt) = client.step {
                    client.step = match reading {
                        Some(reading) => Exchanging::Numbered(attempt, reading.group),
                        // It has no link, and ends as one whose message did not go.
                        None => Exchanging::Await(
                            attempt,
                            now.saturating_add(window(attempt, Reached::No, policy)),
                        ),
                    };
                }
            }
            (Client::Authorized(client), Told::Read(reading))
                if client.reading == Reading::Asked =>
            {
                client.reading = Reading::Idle;
                if let Some(OfGroup { told, .. }) = &mut client.group
                    && let ToldOfGroup::Hears(Exchanging::Asked(attempt)) = *told
                {
                    *told = ToldOfGroup::Hears(match reading {
                        Some(reading) => Exchanging::Numbered(attempt, reading.group),
                        None => Exchanging::Send(attempt),
                    });
                }
                match reading {
                    Some(reading) => client.last_heard(reading.heard, now, policy),
                    // The engine has no link of it.
                    None => client.watch = Watch::Silent,
                }
            }
            (
                Client::Free
                | Client::Authenticated(_)
                | Client::Associating(_)
                | Client::Authorized(_)
                | Client::Leaving(_)
                | Client::Left(..),
                _,
            )
            | (Client::Handshaking(_), Told::Linked(_) | Told::Nothing) => {}
        }
    }

    /// Take `frame`, the EAPOL of the client, which came `sealed` so. The step is lent the PMK that the client shares with the
    /// access point, which `pmk` finds by the handshake's AKM.
    ///
    /// # Errors
    ///
    /// The client is as it was.
    pub fn on_eapol<'k, E: Engines>(
        &mut self,
        pmk: impl FnOnce(Akm) -> Option<&'k Pmk>,
        (frame, sealed): (EapolKeyFrame<'_>, FrameProtection),
        engines: &mut E,
        now: Instant,
        policy: &ApPolicyValues,
    ) -> Result<(), EapolRefused> {
        let client = match &mut self.client {
            Client::Handshaking(client) => client,
            // Its answer to the group's new key, which is believed under its own key alone. What else an open client
            // sends asks nothing that is served: a repeated Message 4 changes nothing, and a request for a key may
            // be passed over (IEEE Std 802.11-2024, 12.7.7.1, NOTE 2).
            Client::Authorized(Authorized {
                group: Some(OfGroup { connected, told }),
                ..
            }) if sealed == FrameProtection::Protected => {
                connected
                    .on_group_message2(frame, engines)
                    .map_err(|_| EapolRefused::Handshake)?;
                *told = ToldOfGroup::Knows;
                return Ok(());
            }
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => return Err(EapolRefused::State),
        };
        let pmk = pmk(client.handshake.akm()).ok_or(EapolRefused::State)?;
        match client.handshake.on_eapol(pmk, frame, engines) {
            Ok(RsnApEapol::Keyed) => {
                client.step = Exchanging::Send(Attempt::constant::<0>());
            }
            // Its Message 4 verified: the controlled port opens.
            Ok(RsnApEapol::Authorized) => {
                let management = if client.shielded() {
                    Management::Ccmp(Protection::new())
                } else {
                    Management::Open
                };
                let told = match client.key {
                    Pairwise::Given(Names::Newest) => ToldOfGroup::Knows,
                    Pairwise::Given(Names::Older | Names::Either) | Pairwise::Ours => {
                        ToldOfGroup::BEGINS
                    }
                };
                let connected = client.handshake.connected();
                self.client = Client::Authorized(Authorized::new(
                    (client.peer, client.facts),
                    Announced::Nobody,
                    (Some(client.handshake.akm()), management),
                    now,
                    policy,
                ));
                if let Client::Authorized(client) = &mut self.client {
                    let group = connected.map(|connected| OfGroup { connected, told });
                    client.begins(group, policy);
                }
            }
            Ok(RsnApEapol::SecurityIesMismatch) => self.leave(ApLeaveCause::SecurityMismatch),
            Ok(RsnApEapol::None) | Err(RsnApError::Rejected(_) | RsnApError::Engine(_)) => {
                return Err(EapolRefused::Handshake);
            }
        }
        Ok(())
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

    /// When the client next needs its owner without an input: `None` while
    /// it waits for one, or owes something now.
    pub fn deadline(&self, ready: Ready) -> Option<Instant> {
        match &self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
            | Client::Handshaking(Handshaking {
                step: Exchanging::Await(_, until),
                ..
            }) => Some(*until),
            Client::Authorized(client) => {
                let watch = match client.watch {
                    // It is asked after by a word: the end of the present one comes first.
                    Watch::Until(until) => ready.word().then_some(until),
                    Watch::Silent => None,
                };
                let query = match &client.management {
                    Management::Open => None,
                    Management::Ccmp(protection) => protection.deadline(),
                };
                let agreements = client.agreements.get();
                let answer = agreements.and_then(Negotiator::deadline);
                let asks = agreements
                    .filter(|_| client.may_negotiate(ready))
                    .and_then(Negotiator::asks_at);
                let agreements = answer.into_iter().chain(asks);
                let group = match &client.group {
                    Some(OfGroup {
                        told: ToldOfGroup::Hears(Exchanging::Await(_, until)),
                        ..
                    }) => Some(*until),
                    Some(_) | None => None,
                };
                watch
                    .into_iter()
                    .chain(query)
                    .chain(agreements)
                    .chain(group)
                    .min()
            }
            Client::Free | Client::Handshaking(_) | Client::Leaving(_) | Client::Left(..) => None,
        }
    }
}

impl Associating {
    /// See [`Place::owes`].
    fn owes(&mut self, ready: Ready) -> Option<Owes<'_>> {
        let Self {
            asked,
            facts,
            start,
            step,
            ..
        } = self;
        let facts = *facts;
        match *step {
            Accepting::Tell if ready.on_link() => Some(Owes::Farewell(SayFarewell {
                kind: ApPeerDisconnectKind::Disassociation,
                reason: ReasonCode::PREVIOUS_AUTHENTICATION_INVALID,
                under: Under::Link(FrameProtection::Protected),
                // It asks to be taken in, and so it listens.
                sleeps: Duration::ZERO,
                step: Saying::Associating(step),
            })),
            Accepting::Unlink if ready.word() => Some(Owes::Unlink(EndLink::Associating(step))),
            // The last link's end comes first, as the rates are of the link that is.
            Accepting::Announce if ready.word() => Some(Owes::Announce(Announce { facts, step })),
            // The watch of the last link ends with it, and says so before the next one is made.
            Accepting::Link if ready.word() && ready.watch() => {
                let management = match start {
                    Start::Open => FrameProtection::Unprotected,
                    Start::Rsn { management, .. } => *management,
                };
                Some(Owes::Link(MakeLink {
                    management,
                    facts,
                    step,
                }))
            }
            Accepting::Respond if ready.on_link() => {
                Some(Owes::AssociationResponse(AssociationResponse {
                    asked: *asked,
                    format: facts.format,
                    then: match start {
                        Start::Open => Then::Release,
                        Start::Rsn { .. } => Then::Nothing,
                    },
                    step,
                }))
            }
            Accepting::Tell
            | Accepting::Told
            | Accepting::Unlink
            | Accepting::Announce
            | Accepting::Link
            | Accepting::Respond
            | Accepting::Responding
            | Accepting::Unheard => None,
        }
    }
}

/// What is next of the exchange that tells a client of the group's key.
#[derive(Clone, Copy)]
enum GroupGoes {
    /// Its message, with this number.
    Message(CcmpPacketNumber),
    /// The engine is asked for the number.
    Question,
}

impl OfGroup {
    /// What goes now of the exchange, if anything does.
    const fn goes(&self, telling: Telling) -> Option<(Attempt, GroupGoes)> {
        if matches!(self.told, ToldOfGroup::Hears(Exchanging::Send(_))) && !telling.another.here() {
            return None;
        }
        match (self.told, telling.numbers) {
            (ToldOfGroup::Hears(Exchanging::Send(attempt)), Numbers::None) => {
                Some((attempt, GroupGoes::Message(CcmpPacketNumber::ZERO)))
            }
            (ToldOfGroup::Hears(Exchanging::Send(attempt)), Numbers::Engines) => {
                Some((attempt, GroupGoes::Question))
            }
            (ToldOfGroup::Hears(Exchanging::Numbered(attempt, number)), Numbers::Engines) => {
                Some((attempt, GroupGoes::Message(number)))
            }
            (ToldOfGroup::Knows | ToldOfGroup::Hears(_), _) => None,
        }
    }
}

impl Authorized {
    /// The state without what fills most of it, which [`Self::begins`] lays: one value of all that would be made elsewhere
    /// and moved here.
    fn new(
        (peer, facts): (Peer, ClientFacts),
        announced: Announced,
        (akm, management): (Option<Akm>, Management),
        now: Instant,
        policy: &ApPolicyValues,
    ) -> Self {
        Self {
            peer,
            facts,
            announced,
            watch: Watch::Until(now.saturating_add(policy.inactivity.get())),
            reading: Reading::Idle,
            akm,
            group: None,
            management,
            agreements: Agreements::Nothing,
        }
    }

    /// Lay what it knows of the group's keys, and its agreements, of which there is none yet.
    fn begins(&mut self, group: Option<OfGroup>, policy: &ApPolicyValues) {
        self.group = group;
        if let ClientAgreements::By(policy) = policy.agreements {
            let admission = match (self.facts.qos, self.facts.format) {
                (PeerQos::Qos, ClientFormat::Ht(_) | ClientFormat::He(..)) => {
                    BlockAckAdmission::Admitted
                }
                (PeerQos::NonQos, _) | (_, ClientFormat::NonHt) => BlockAckAdmission::Refused,
            };
            self.agreements = Agreements::Negotiated(Negotiator::new(policy));
            if let Some(agreements) = self.agreements.get_mut() {
                agreements.associate(admission);
            }
        }
    }

    /// How its link is protected.
    const fn security(&self) -> LinkSecurity {
        match self.akm {
            None => LinkSecurity::Open,
            Some(akm) => LinkSecurity::Rsn {
                akm,
                management: match self.management {
                    Management::Open => FrameProtection::Unprotected,
                    Management::Ccmp(_) => FrameProtection::Protected,
                },
            },
        }
    }

    /// See [`Place::owes`].
    fn owes(&mut self, now: Instant, ready: Ready, telling: Telling) -> Option<Owes<'_>> {
        match self.announced {
            Announced::Nobody => {
                return ready
                    .word()
                    .then_some(Owes::Release(Release(&mut self.announced)));
            }
            Announced::Engine => {
                return Some(Owes::Joined(Joined {
                    security: self.security(),
                    announced: &mut self.announced,
                }));
            }
            Announced::Everyone => {}
        }
        if self.asks_last_heard(now) && self.reading == Reading::Idle && ready.word() {
            return Some(Owes::Read(Read::Authorized(&mut self.reading)));
        }
        let negotiates = self.may_negotiate(ready);
        let asked = self.reading == Reading::Asked;
        let goes = self.group.as_ref().and_then(|group| group.goes(telling));
        if let Some((attempt, goes)) = goes
            && ready.on_link()
            && !(asked && matches!(goes, GroupGoes::Question))
            && let Some(OfGroup { connected, told }) = &mut self.group
        {
            return Some(match goes {
                GroupGoes::Message(number) => {
                    let tells = TellsKey {
                        connected,
                        attempt,
                        told,
                        qos: self.facts.qos,
                        sleeps: self.facts.sleeps,
                        management: match self.management {
                            Management::Open => FrameProtection::Unprotected,
                            Management::Ccmp(_) => FrameProtection::Protected,
                        },
                    };
                    Owes::GroupMessage1(tells, number)
                }
                GroupGoes::Question => Owes::Read(Read::Group(&mut self.reading, told, attempt)),
            });
        }
        // Whether it stays is asked first.
        if let Management::Ccmp(protection) = &mut self.management
            && let Some(owes) = protection.owes(ready)
        {
            return Some(Owes::SaQuery(owes));
        }
        let agreements = self.agreements.get_mut()?;
        if !ready.word() {
            return None;
        }
        if let Some((tid, agreed)) = agreements.tells() {
            agreements.told(tid);
            return Some(Owes::Agreements(Settles::Tells(tid, agreed)));
        }
        // No order holds between the lanes: what follows waits for the end of that word.
        if negotiates {
            if let Some(delba) = agreements.delba() {
                agreements.delba_went(delba.tid);
                return Some(Owes::Agreements(Settles::Ends(delba)));
            }
            if let Some(ask) = agreements.asks(now) {
                return Some(Owes::Agreements(Settles::Asks(ask)));
            }
        }
        let of = agreements.watch().filter(|_| ready.watch())?;
        Some(Owes::Agreements(Settles::Watches(of)))
    }

    /// Whether the client may be asked for an agreement now, or told of the end of one: the last question
    /// ended, the engine heard what the last negotiation came to, and no SA Query runs, whose next Request
    /// would wait behind it.
    const fn may_negotiate(&self, ready: Ready) -> bool {
        ready.query()
            && ready.word()
            && match &self.management {
                Management::Open => true,
                Management::Ccmp(protection) => !protection.runs(),
            }
    }

    /// The client was heard at `last`, which answers its inactivity and an SA Query that it did not
    /// answer.
    fn last_heard(&mut self, last: LastHeard, now: Instant, policy: &ApPolicyValues) {
        if let Management::Ccmp(protection) = &mut self.management {
            protection.last_verified(last.verified, now, policy);
        }
        let until = last.frame.saturating_add(policy.inactivity.get());
        // Nothing asks a silent client whether it is there before it goes.
        // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::
        // hostap_handle_timer_process` +0xd8..0x13c.
        self.watch = if until <= now {
            Watch::Silent
        } else {
            Watch::Until(until)
        };
    }

    /// Whether the engine is asked at `now` when it was last heard.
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
}
