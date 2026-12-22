//! One client of the access point: a sum by state, and its steps.
//!
//! A client's place ([`Place`]) holds the client and whether a frame of it is
//! on its way. At most one is, so a frame's end names the place alone. The
//! place is given to another client only when it is free and quiet: no end
//! and no key's write can come late to a later client, and no number has to
//! tell two clients of one place apart.
//!
//! A step changes the client and answers what it owes next
//! ([`Place::owes`]); [`Place::went`] records that the owed thing was handed
//! out. Nothing here encodes a frame or holds one: a frame is made when it
//! goes.

use oer_portable_time::Instant;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_security_rsn::authenticator::RsnApHandshake;
use oer_protocols_ieee80211_wire::ap::ApAssociationKind;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate};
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
    /// The access point could not build its next handshake message.
    Unbuildable,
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

/// Where the handshake's present message stands. Which message it is, the
/// handshake says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Exchanging {
    /// Message 2 verified: the pairwise key goes in before Message 3, so
    /// that a protected Message 4 is readable.
    WriteKey,
    KeyOut,
    /// The message goes, after `sent` earlier transmissions of it.
    Send {
        sent: u8,
    },
    /// Its transmission `sent` is on its way.
    Out {
        sent: u8,
    },
    Await {
        sent: u8,
        until: Instant,
    },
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
        match (self.step, self.handshake.ptk()) {
            (Exchanging::WriteKey, _) | (_, None) => PortKey::None,
            (Exchanging::KeyOut, Some(_)) => PortKey::Writing,
            (
                Exchanging::Send { .. } | Exchanging::Out { .. } | Exchanging::Await { .. },
                Some(_),
            ) => PortKey::Installed,
        }
    }
}

/// Whether the application was told of an authorized client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Announced {
    Owed,
    Told,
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
    /// When the client's silence is asked after.
    pub until: Instant,
}

/// Whether a leaving client was associated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Authenticated,
    Associated,
}

/// The frame a leaving client is told by next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Farewell {
    Disassociation,
    Deauthentication,
    /// Nothing more is said.
    Silent,
}

/// Where a client's leave stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leave {
    EndLink(PortKey),
    Say(Farewell, PortKey),
    /// The last frame's end is awaited, then the key comes off.
    Clear(PortKey),
    /// Nothing of the client is left: the application is told, and the place
    /// is free.
    Tell,
}

/// The client leaves: what is out for it ends, and nothing new begins.
pub(crate) struct Leaving {
    pub peer: Peer,
    pub stage: Stage,
    pub cause: ApLeaveCause,
    pub step: Leave,
}

impl Leaving {
    /// The first frame the cause says to an associated client, or to one
    /// that only authenticated.
    ///
    /// SOURCE: inactivity and the access point's stop are a Disassociation
    /// and then a Deauthentication, a handshake's end and a late association
    /// a Deauthentication alone: pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_handle_timer_process`
    /// +0x146..0x164 and +0x1b0..0x1bc, `wifi_softap_stop` +0x16a..0x182;
    /// ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
    /// `components/wpa_supplicant/src/ap/wpa_auth.c` (`wpa_sta_disconnect`).
    const fn farewell(&self) -> Farewell {
        match (self.cause, self.stage) {
            (ApLeaveCause::Departed, _) => Farewell::Silent,
            (ApLeaveCause::Inactivity | ApLeaveCause::Stopped, Stage::Associated) => {
                Farewell::Disassociation
            }
            (_, Stage::Authenticated | Stage::Associated) => Farewell::Deauthentication,
        }
    }

    /// The Reason Code of a Disassociation it is told by.
    ///
    /// SOURCE: as [`Self::farewell`]: 4 for inactivity, 2 at a stop.
    pub const fn disassociation_reason(&self) -> ReasonCode {
        match self.cause {
            ApLeaveCause::Inactivity => ReasonCode::INACTIVITY,
            ApLeaveCause::Departed
            | ApLeaveCause::AssociationTimeout
            | ApLeaveCause::HandshakeTimeout
            | ApLeaveCause::SecurityMismatch
            | ApLeaveCause::Removed
            | ApLeaveCause::Stopped
            | ApLeaveCause::Unbuildable => ReasonCode::PREVIOUS_AUTHENTICATION_INVALID,
        }
    }

    /// The Reason Code of a Deauthentication it is told by.
    ///
    /// SOURCE: as [`Self::farewell`]; 15 for a handshake's timeout
    /// (`wpa_auth.c`, `WLAN_REASON_4WAY_HANDSHAKE_TIMEOUT`).
    pub const fn deauthentication_reason(&self) -> ReasonCode {
        match self.cause {
            ApLeaveCause::HandshakeTimeout => ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT,
            ApLeaveCause::Unbuildable => ReasonCode::UNSPECIFIED,
            ApLeaveCause::Departed
            | ApLeaveCause::AssociationTimeout
            | ApLeaveCause::SecurityMismatch
            | ApLeaveCause::Inactivity
            | ApLeaveCause::Removed
            | ApLeaveCause::Stopped => ReasonCode::PREVIOUS_AUTHENTICATION_INVALID,
        }
    }
}

/// A client's place, by what exists of the client.
pub(crate) enum Client {
    Free,
    Authenticated(Authenticated),
    Associating(Associating),
    Handshaking(Handshaking),
    Authorized(Authorized),
    Leaving(Leaving),
}

impl Client {
    pub const fn peer(&self) -> Option<&Peer> {
        match self {
            Self::Free => None,
            Self::Authenticated(Authenticated { peer, .. })
            | Self::Associating(Associating { peer, .. })
            | Self::Handshaking(Handshaking { peer, .. })
            | Self::Authorized(Authorized { peer, .. })
            | Self::Leaving(Leaving { peer, .. }) => Some(peer),
        }
    }

    pub const fn peer_mut(&mut self) -> Option<&mut Peer> {
        match self {
            Self::Free => None,
            Self::Authenticated(Authenticated { peer, .. })
            | Self::Associating(Associating { peer, .. })
            | Self::Handshaking(Handshaking { peer, .. })
            | Self::Authorized(Authorized { peer, .. })
            | Self::Leaving(Leaving { peer, .. }) => Some(peer),
        }
    }

    /// The facts of a member of the BSS: a client whose association is
    /// accepted and holds.
    pub const fn member(&self) -> Option<&ClientFacts> {
        match self {
            Self::Associating(Associating { facts, .. })
            | Self::Handshaking(Handshaking { facts, .. })
            | Self::Authorized(Authorized { facts, .. }) => Some(facts),
            Self::Free | Self::Authenticated(_) | Self::Leaving(_) => None,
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

/// What a client owes next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClientOwes {
    AuthenticationResponse,
    Link,
    AssociationResponse,
    InstallKey,
    Message1,
    Message3,
    Carry(Carriage),
    Joined,
    /// Ask when the client was last heard.
    LastHeard,
    EndLink,
    Disassociation,
    Deauthentication,
    RemoveKey,
    Left,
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
            Client::Free | Client::Leaving(_) => return,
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
        let mut leaving = Leaving {
            peer,
            stage,
            cause,
            step: Leave::Tell,
        };
        leaving.step = match holds {
            Holds::Link(key) => Leave::EndLink(key),
            Holds::Key(key) => Leave::Say(leaving.farewell(), key),
        };
        self.client = Client::Leaving(leaving);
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
            Client::Free | Client::Leaving(_) => return,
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

    /// What the client owes at `now`, or `None` while it waits. Its time is
    /// read here: a deadline that passed moves the state first.
    pub fn owes(&mut self, now: Instant, policy: &ApPolicyValues) -> Option<ClientOwes> {
        // Each pass that does not answer moves the state towards an answer
        // or a wait: a passed deadline leaves its state, and a leave has none.
        loop {
            let quiet = self.air == Air::Quiet;
            match &mut self.client {
                Client::Free => return None,
                Client::Authenticated(client) => {
                    if client.until <= now {
                        self.leave(ApLeaveCause::AssociationTimeout);
                        continue;
                    }
                    return (client.response == Answer::Owed && quiet)
                        .then_some(ClientOwes::AuthenticationResponse);
                }
                Client::Associating(client) => {
                    if client.until <= now {
                        self.leave(ApLeaveCause::AssociationTimeout);
                        continue;
                    }
                    return match client.step {
                        Accepting::EndLink(_) => Some(ClientOwes::EndLink),
                        Accepting::Clear(PortKey::None) => {
                            client.step = Accepting::Link;
                            continue;
                        }
                        Accepting::Clear(PortKey::Installed) => Some(ClientOwes::RemoveKey),
                        Accepting::Link => Some(ClientOwes::Link),
                        Accepting::Respond if quiet => Some(ClientOwes::AssociationResponse),
                        Accepting::Clear(PortKey::Writing | PortKey::Removing)
                        | Accepting::Respond
                        | Accepting::Responding
                        | Accepting::Unheard => None,
                    };
                }
                Client::Handshaking(client) => match client.step {
                    Exchanging::WriteKey => return Some(ClientOwes::InstallKey),
                    Exchanging::Send { .. } if quiet => {
                        return Some(match client.handshake.ptk() {
                            None => ClientOwes::Message1,
                            Some(_) => ClientOwes::Message3,
                        });
                    }
                    Exchanging::Await { sent, until } if until <= now => {
                        if sent > policy.handshake_repeats {
                            self.leave(ApLeaveCause::HandshakeTimeout);
                        } else {
                            client.step = Exchanging::Send { sent };
                        }
                    }
                    Exchanging::KeyOut
                    | Exchanging::Send { .. }
                    | Exchanging::Out { .. }
                    | Exchanging::Await { .. } => return None,
                },
                Client::Authorized(client) => {
                    let carriage = match client.power {
                        PowerState::Awake => Carriage::Carrying,
                        PowerState::Asleep => Carriage::Held,
                    };
                    return if client.carriage != carriage {
                        Some(ClientOwes::Carry(carriage))
                    } else if client.announced == Announced::Owed {
                        Some(ClientOwes::Joined)
                    } else if client.until <= now {
                        Some(ClientOwes::LastHeard)
                    } else {
                        None
                    };
                }
                Client::Leaving(client) => match client.step {
                    Leave::EndLink(_) => return Some(ClientOwes::EndLink),
                    Leave::Say(farewell, key) => match farewell {
                        Farewell::Silent => client.step = Leave::Clear(key),
                        Farewell::Disassociation | Farewell::Deauthentication if !quiet => {
                            return None;
                        }
                        Farewell::Disassociation => return Some(ClientOwes::Disassociation),
                        Farewell::Deauthentication => return Some(ClientOwes::Deauthentication),
                    },
                    Leave::Clear(_) if !quiet => return None,
                    Leave::Clear(PortKey::None) => client.step = Leave::Tell,
                    Leave::Clear(PortKey::Installed) => return Some(ClientOwes::RemoveKey),
                    Leave::Clear(PortKey::Writing | PortKey::Removing) => return None,
                    Leave::Tell => match client.stage {
                        Stage::Associated => return Some(ClientOwes::Left),
                        Stage::Authenticated => self.client = Client::Free,
                    },
                },
            }
        }
    }

    /// `owed` was handed out.
    pub fn went(&mut self, owed: ClientOwes) {
        match (owed, &mut self.client) {
            (ClientOwes::AuthenticationResponse, Client::Authenticated(client)) => {
                client.response = Answer::Out;
                self.air = Air::Busy;
            }
            (ClientOwes::EndLink, Client::Associating(client)) => {
                if let Accepting::EndLink(key) = client.step {
                    client.step = Accepting::Clear(key);
                }
            }
            (ClientOwes::EndLink, Client::Leaving(client)) => {
                if let Leave::EndLink(key) = client.step {
                    client.step = Leave::Say(client.farewell(), key);
                }
            }
            (ClientOwes::RemoveKey, Client::Associating(client)) => {
                client.step = Accepting::Clear(PortKey::Removing);
            }
            (ClientOwes::RemoveKey, Client::Leaving(client)) => {
                client.step = Leave::Clear(PortKey::Removing);
            }
            (ClientOwes::Link, Client::Associating(client)) => client.step = Accepting::Respond,
            (ClientOwes::AssociationResponse, Client::Associating(client)) => {
                client.step = Accepting::Responding;
                self.air = Air::Busy;
            }
            (ClientOwes::InstallKey, Client::Handshaking(client)) => {
                client.step = Exchanging::KeyOut;
            }
            (ClientOwes::Message1 | ClientOwes::Message3, Client::Handshaking(client)) => {
                if let Exchanging::Send { sent } = client.step {
                    client.step = Exchanging::Out {
                        sent: sent.saturating_add(1),
                    };
                    self.air = Air::Busy;
                }
            }
            (ClientOwes::Carry(carriage), Client::Authorized(client)) => {
                client.carriage = carriage;
            }
            (ClientOwes::Joined, Client::Authorized(client)) => {
                client.announced = Announced::Told;
            }
            (ClientOwes::Disassociation, Client::Leaving(client)) => {
                if let Leave::Say(_, key) = client.step {
                    client.step = Leave::Say(Farewell::Deauthentication, key);
                    self.air = Air::Busy;
                }
            }
            (ClientOwes::Deauthentication, Client::Leaving(client)) => {
                if let Leave::Say(_, key) = client.step {
                    client.step = Leave::Clear(key);
                    self.air = Air::Busy;
                }
            }
            (ClientOwes::Left, Client::Leaving(_)) => self.client = Client::Free,
            // The client is what it was when it owed this: nothing passes
            // between the two under the one borrow of the machine.
            (_, _) => {}
        }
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
                    self.accepted(now, policy);
                } else {
                    client.step = Accepting::Unheard;
                }
            }
            Client::Handshaking(client) => {
                if let Exchanging::Out { sent } = client.step {
                    // The first transmission's window is the short one, but an
                    // acknowledged Message 1 reached the client and takes the
                    // later one. SOURCE: hostapd
                    // `1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29`
                    // `src/ap/wpa_auth.c` (`eapol_key_timeout_first`,
                    // `wpa_auth_eapol_key_tx_status`).
                    let reached =
                        end == ApFrameEnd::Acknowledged && client.handshake.ptk().is_none();
                    let window = if sent == 1 && !reached {
                        policy.handshake_first
                    } else {
                        policy.handshake_later
                    };
                    client.step = Exchanging::Await {
                        sent,
                        until: now.saturating_add(window),
                    };
                }
            }
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Authorized(_)
            | Client::Leaving(_) => {}
        }
    }

    /// The client has its association's response: an RSN association starts
    /// its handshake, an open one is authorized.
    fn accepted(&mut self, now: Instant, policy: &ApPolicyValues) {
        self.client = match core::mem::replace(&mut self.client, Client::Free) {
            Client::Associating(client) => {
                let Associating {
                    peer,
                    facts,
                    power,
                    start,
                    ..
                } = client;
                match start {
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
                        step: Exchanging::Send { sent: 0 },
                    }),
                }
            }
            client @ (Client::Free
            | Client::Authenticated(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)) => client,
        };
    }

    /// The handshake's Message 4 verified: the controlled port opens.
    pub fn authorize(&mut self, now: Instant, policy: &ApPolicyValues) {
        if let Client::Handshaking(client) = &self.client {
            self.client = Client::Authorized(Authorized::new(
                client.peer,
                client.facts,
                client.power,
                PortKey::Installed,
                now.saturating_add(policy.inactivity),
            ));
        }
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
                client.step = Exchanging::Send { sent: 0 };
            }
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_) => {}
        }
    }

    /// The client was last heard at `at`.
    pub fn heard(&mut self, at: Instant, now: Instant, policy: &ApPolicyValues) {
        let Client::Authorized(client) = &mut self.client else {
            return;
        };
        let until = at.saturating_add(policy.inactivity);
        if until <= now {
            // Nothing asks a silent client whether it is there before it
            // goes. SOURCE: pinned `libnet80211.a[ieee80211_hostap.o]::
            // hostap_handle_timer_process` +0xec..0x150.
            self.leave(ApLeaveCause::Inactivity);
        } else {
            client.until = until;
        }
    }

    /// The client's last frame said `power`.
    pub const fn power(&mut self, said: PowerState) {
        match &mut self.client {
            Client::Associating(Associating { power, .. })
            | Client::Handshaking(Handshaking { power, .. })
            | Client::Authorized(Authorized { power, .. }) => *power = said,
            Client::Free | Client::Authenticated(_) | Client::Leaving(_) => {}
        }
    }

    /// When the client next needs its owner without an input: `None` while
    /// it waits for one, or owes something now.
    pub const fn deadline(&self) -> Option<Instant> {
        match &self.client {
            Client::Authenticated(Authenticated { until, .. })
            | Client::Associating(Associating { until, .. })
            | Client::Handshaking(Handshaking {
                step: Exchanging::Await { until, .. },
                ..
            })
            | Client::Authorized(Authorized { until, .. }) => Some(*until),
            Client::Free | Client::Handshaking(_) | Client::Leaving(_) => None,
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
            until,
        }
    }
}
