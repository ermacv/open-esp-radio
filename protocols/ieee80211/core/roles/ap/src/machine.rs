//! The access point's control plane as one sans-IO machine.
//!
//! [`AccessPoint`] decides who is a client, in which state and with which
//! keys. It takes received frames, commands' ends, commands and time
//! as values and gives actions as values; it carries no data, holds no port
//! token and touches no clock. It is built once in its place, with one place
//! a client, and serves any number of runs there.
//!
//! # The loop
//!
//! The owner hands in what came ([`AccessPoint::receive`],
//! [`AccessPoint::bss_ended`], [`AccessPoint::client_ended`],
//! [`AccessPoint::query_ended`], [`AccessPoint::computed`],
//! [`AccessPoint::stranger`], the commands) and then carries out
//! [`AccessPoint::poll_action`] until it answers `None`; it comes back at
//! [`AccessPoint::poll_deadline`] or with the next input.
//!
//! # The engine
//!
//! The access point speaks to its data engine by the commands of four lanes and hears each one's
//! end (`oer-protocols-ieee80211-core-datapath`). It asks the engine nothing else: what the engine
//! knows of a client's sleep, of the data that waits and of packet numbers the engine uses itself,
//! and what the machine decides by comes as the end of a command
//! ([`ClientWord::Reads`](oer_protocols_ieee80211_core_datapath::engine::ClientWord::Reads)).
//!
//! # Order
//!
//! No order holds between two lanes, so each step that needs another waits for its end. Each
//! client's place owes one thing at a time and has at most one frame on
//! its way, so every end names the place alone. The engine has the BSS with its group key
//! before any client is admitted, so Message 3 carries the numbers of one
//! installation; a client's pairwise key goes with its first Message 3, before it.
//! Nothing here is a queue: a frame is encoded when it is handed out, in the block that it goes
//! from.

use core::mem::MaybeUninit;
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_core_upper_mac::rate_control::NegotiatedLegacyRates;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource, draw};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, AccessPointReceive, BssChannel, Ieee80211Capabilities,
    ReceiveRule, SupportedEdca, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    BssCommand, BssEnd, BssFacts, BssSays, BssSwitch, Client as DataClient, ClientCommand,
    ClientEnd, Done, FrameClass, FrameEnd, FrameGoes, FrameOrder, FrameTo, GIVEN_FRAMES, NewKey,
    NotStarted, QueryCommand, QueryEnd, QueryWord, Question, SaysHow, Switches, Then, Unsent,
    WatchCommand, WatchEnd,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, ClientLink, HtLimits, PeerLink};
use oer_protocols_ieee80211_core_security_rsn::{
    EapolKeyFrame,
    authenticator::{Message3, Message3Material, ReadsOverriding},
    frames::{RSN_PLAIN_KEY_DATA_CAPACITY, RsnGtk, RsnIgtk, RsnPlainKeyData},
    pmksa::PmksaCache,
    sae::responder::{
        ResponderAsker, SaeCounts, SaeDrop, SaeFrame, SaeLent, SaeReceived, SaeReply, SaeResponder,
        SaeRoom,
    },
};
use oer_protocols_ieee80211_core_upper_mac::management::unicast;
use oer_protocols_ieee80211_core_upper_mac::protection::{BssProtection, Widest};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::ap::{
    AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationAsked, ApAssociationRefusal,
    ApAssociationResponse, ApAssociationSecurityObservation, ApDataFrame, ApManagementRequest,
    ApManagementSubtype, ApPeerDisconnectKind, ApProtectedManagementFrame,
    parse_ap_management_request,
    profile::{Advertisement, ApChannel},
    write_ap_peer_disconnect, write_open_authentication_response, write_sae_authentication,
};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::data::{
    DataInterfaceRole, DataLinkEnds, IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN, PeerQos,
    decapsulate_data_frames,
};
use oer_protocols_ieee80211_wire::eapol::{GTK_KDE_LEN, IGTK_KDE_LEN};
use oer_protocols_ieee80211_wire::frame::{DecodedHeader, FrameProtection};
use oer_protocols_ieee80211_wire::he::{BssColor, HeNetwork};
use oer_protocols_ieee80211_wire::management::{AssociationId, ReasonCodeField};
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate};
use oer_protocols_ieee80211_wire::protection::{
    ApBssProtection, ErpInformation, ErpProtection, HtOperationProtection, HtProtectionMode,
};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::rsn::Akm;
use oer_protocols_ieee80211_wire::security::transition::{
    PersonalTransition, TRANSITION_DISABLE_KDE_LEN,
};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, LinkSecurity, SaePwe,
};
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;

use crate::client::protection::{NoUse, OwedSaQuery, Passage, SendSaQuery};
use crate::client::{
    Answer, Authenticated, Authorized, Client, EapolRefused, Ended, Knows, Lies, Numbers, Owes,
    Pairwise, Peer, Place, Proof, Sending, Settles, Telling, Under,
};
pub use crate::client::{ApLeaveCause, ClientFacts, ClientFormat};
use crate::policy::{ApPolicy, ClientAgreements};
use crate::profile::{ApClientLimit, ApProfile};
use crate::security_policy::{ApSecurityPolicy, LONGEST_ELEMENTS};

mod admission;
mod courier;
#[cfg(feature = "test-support")]
pub use courier::Apart;
mod renewal;
mod run;

use admission::{Admission, SaeAdmission, admit, admit_proven, place_for_newcomer};
pub use courier::{AccessPointPermits, AccessPointTypes, BssPermits, ClientRooms, ClientTickets};
use courier::{BssTicket, ClientTicket, Courier, Made, NotMade, QueryTicket, TxTag, WatchTicket};
use renewal::{Group, GroupKeys, Renews};
use run::{Air, Cleared, Goes, MayStart, Phase, RunStep, Security};

/// The longest EAPOL frame the access point sends: Message 3 with the
/// longest key data and its wrap.
const EAPOL_CAPACITY: usize = 256;

/// The longest frame that the access point's machine encodes, without its FCS: the least that a
/// block of its frames holds.
pub const AP_FRAME_CAPACITY: usize = {
    /// The IEEE 802.1X header and the EAPOL-Key fields before the Key Data
    /// (IEEE Std 802.11-2024, 12.7.2, with a 16-octet MIC).
    const EAPOL_KEY_LEN: usize = 99;
    /// The octets the key wrap adds (RFC 3394).
    const WRAP_LEN: usize = 8;
    /// What the key data is padded to (IEEE Std 802.11-2024, 12.7.2).
    const BLOCK: usize = 8;
    let key_data = LONGEST_ELEMENTS + GTK_KDE_LEN + IGTK_KDE_LEN + TRANSITION_DISABLE_KDE_LEN;
    // A place of whole blocks has room for the padding of what fits it.
    if !RSN_PLAIN_KEY_DATA_CAPACITY.is_multiple_of(BLOCK) || key_data > RSN_PLAIN_KEY_DATA_CAPACITY
    {
        panic!("the longest key data fits its place");
    }
    if EAPOL_KEY_LEN + RSN_PLAIN_KEY_DATA_CAPACITY + WRAP_LEN > EAPOL_CAPACITY {
        panic!("the longest Message 3 fits the access point's EAPOL frame");
    }
    let capacity = IEEE80211_QOS_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN + EAPOL_CAPACITY;
    if capacity < AP_ASSOCIATION_RESPONSE_LEN {
        panic!("every frame the access point encodes fits its block");
    }
    capacity
};

/// The user priority of the access point's EAPOL, as a station's: the highest.
const EAPOL_PRIORITY: WmmUserPriority = WmmUserPriority::UP7;

/// What a frame has for its Sequence Number: the engine numbers it.
const UNNUMBERED: SequenceNumber = SequenceNumber::ZERO;

/// What an access point's interface receives, which its port must offer: checked as the machine's
/// type is built.
struct Rules<K>(core::marker::PhantomData<fn() -> K>);

impl<K: Ieee80211Capabilities> Rules<K> {
    const BSS: SupportedFilter<K, AccessPointRole> = {
        match SupportedFilter::new(
            ReceiveRule::BSS_MEMBER
                .union(ReceiveRule::ProbeRequests.set())
                .union(ReceiveRule::Keyless.set()),
        ) {
            Some(filter) => filter,
            None => panic!("an access point's port receives its clients and who looks for it"),
        }
    };
}

/// How many addresses are told in a time of [`ApPolicyValues::stranger`](crate::policy::ApPolicyValues::stranger) that they have
/// no link.
///
/// Anybody can write any address. So an answer takes a place of these for that time, its address is not told
/// again in it, and while none is free nobody is told: the clauses let an access point be silent where it suspects an attack
/// (IEEE Std 802.11-2024, 11.3.4.1 and 11.3.5.1, the notes). One that hears nothing asks again with its next frame.
pub const STRANGERS: usize = 4;

/// A place for an address that was told that it has no link.
#[derive(Clone, Copy, Debug)]
enum Stranger {
    Nobody,
    /// Until then.
    Told(Eui48, Instant),
}

impl Stranger {
    /// Whom it still holds at `now`.
    fn holds(self, now: Instant) -> Option<Eui48> {
        match self {
            Self::Told(address, until) if now < until => Some(address),
            Self::Told(..) | Self::Nobody => None,
        }
    }
}

/// What the access point is, for every run.
pub struct ApConfig<K> {
    /// Its address, its BSSID.
    pub address: IndividualAddress,
    /// What it advertises of its radio.
    pub advertisement: &'static Advertisement,
    /// Where its network may be: of the instance's channels ([`BssChannel::country`]).
    pub country: &'static BssCountry,
    /// What its own frames contend by, and how long an MSDU of each access category lives. What the clients contend by is
    /// another set, which the beacon tells them ([`Advertisement::wmm`]).
    pub edca: SupportedEdca<K>,
    /// The application's numbers.
    pub policy: ApPolicy,
}

/// What a step is lent: the engines and the source of random octets.
pub struct ApLent<'l, E, R> {
    pub engines: &'l mut E,
    pub random: &'l mut R,
}

/// The network and its run: what a run needs is in the network it serves.
#[expect(
    clippy::large_enum_variant,
    reason = "the machine is built once in its place, which is sized for the network it serves"
)]
enum Life<const CLIENTS: usize> {
    /// No network was given.
    Bare,
    Given(Network<CLIENTS>, Security),
}

/// What the application chose of the network, its security apart, and its HE.
struct Network<const CLIENTS: usize> {
    /// Of a network that began 20 MHz wide, of an access point that has HE, with the color that it keeps for its life
    /// (IEEE Std 802.11-2024, 26.17.3.2). HE wider than 20 MHz goes by LDPC alone (27.1.1), which our receiver does not take
    /// (the policy's `he_capability`); HT carries more at 40 MHz than HE at 20. One that moves to a wider channel keeps it:
    /// its HE clients are sent 20 MHz.
    he: Option<HeNetwork>,
    ssid: Ssid,
    dtim_period: DtimPeriod,
    limit: ApClientLimit<CLIENTS>,
}

/// A frame to an address that no client's place answers: one at a time, a
/// newer one is dropped and its sender asks again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply<T> {
    None,
    Owed(IndividualAddress, T),
}

/// What the application ordered of the network's channel and the engine was not told.
#[derive(Clone, Copy, Debug)]
enum Moves {
    Nothing,
    Owed(BssSwitch),
}

/// What a switch that the engine was told came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Switched {
    Nothing,
    /// The application is to be told.
    Told(Switches),
}

/// What [`Reply`] says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Say {
    Authentication(StatusCode),
    AssociationRefused(ApAssociationAsked, ApAssociationRefusal),
    Deauthentication(ReasonCode),
    Disassociation(ReasonCode),
}

/// The access point with a place for each of `CLIENTS` clients, and one for
/// each of `EXCHANGES` SAE exchanges at a time.
///
/// `T` names what it shares with its engine, and `K` is what its port can do.
/// `EXCHANGES` is the composition's: how many stations of a WPA3 network may
/// prove their password at once. `CLIENTS` is the composition's too, at most the pairwise keys its chip has
/// for an access point: the layout of its port refuses more. A zero does not
/// build:
///
/// ```compile_fail,E0080
/// # use core::mem::MaybeUninit;
/// # use oer_portable_memory_placement::Occupied;
/// # use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
/// # use oer_protocols_ieee80211_core_roles_ap::machine::{
/// #     AccessPoint, AccessPointPermits, AccessPointRoom, AccessPointTypes, ApConfig,
/// # };
/// fn none<'r, 'p, T: AccessPointTypes, K: Ieee80211Capabilities>(
///     room: &'r mut MaybeUninit<AccessPointRoom<'r, 'p, T, K, 0, 1>>,
///     config: ApConfig<K>,
///     permits: Occupied<'p, AccessPointPermits<T, K, 0>>,
/// ) {
///     let _access_point = AccessPoint::build(room, config, permits);
/// }
/// # use oer_protocols_ieee80211_testing_model::{ModelBlock, ModelCaps};
/// # enum Types {}
/// # impl AccessPointTypes for Types {
/// #     type Tickets = ();
/// #     type Block = ModelBlock;
/// #     type Curve = ();
/// # }
/// # let _built: fn(&'static mut MaybeUninit<AccessPointRoom<'static, 'static, Types, ModelCaps, 0, 1>>, ApConfig<ModelCaps>, Occupied<'static, AccessPointPermits<Types, ModelCaps, 0>>) = none;
/// ```
///
/// Its tables lie in the room it was built in ([`AccessPointRoom`]), and it holds them.
pub struct AccessPoint<
    'r,
    'p,
    T: AccessPointTypes,
    K: 'static,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    config: ApConfig<K>,
    life: Life<CLIENTS>,
    /// What its commands to the engine wait on, and so what is on its way.
    courier: Courier<'p, T, K, CLIENTS>,
    /// What the engine was told last that the members ask of every transmitter.
    protection: ApBssProtection,
    moves: Moves,
    /// What the last one that the engine was told came to, until the application is.
    switched: Switched,
    places: [Occupied<'r, Place>; CLIENTS],
    reply: Reply<Say>,
    /// Whom it told that they have no link.
    strangers: [Stranger; STRANGERS],
    /// The SAE exchanges of a WPA3 network, none for another. They lie beside
    /// the network and not in it: a run's end gives them up.
    exchanges: SaeResponder<'r, EXCHANGES>,
    /// The PMKs of a WPA3 run's clients, each by its SAE exchange and with
    /// the method of it. The table is emptied when a run ends, and stays in
    /// its place.
    pmksa: Occupied<'r, PmksaCache<IndividualAddress, SaePwe>>,
}

/// The places of an [`AccessPoint`] and its tables, made where they stay
/// ([`Ground`](oer_portable_memory_placement::Ground)): safe code writes no field of a value that is
/// not there yet, so each table has a place of its own.
pub struct AccessPointRoom<
    'r,
    'p,
    T: AccessPointTypes,
    K: 'static,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    access_point: MaybeUninit<AccessPoint<'r, 'p, T, K, CLIENTS, EXCHANGES>>,
    places: [MaybeUninit<Place>; CLIENTS],
    exchanges: SaeRoom<EXCHANGES>,
    pmksa: MaybeUninit<PmksaCache<IndividualAddress, SaePwe>>,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize, const EXCHANGES: usize>
    AccessPointRoom<'_, '_, T, K, CLIENTS, EXCHANGES>
{
    /// The room with nothing in it.
    const EMPTY: Self = Self {
        access_point: MaybeUninit::uninit(),
        places: [const { MaybeUninit::uninit() }; CLIENTS],
        exchanges: SaeRoom::EMPTY,
        pmksa: MaybeUninit::uninit(),
    };
}

/// What the application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApNotice<const CLIENTS: usize> {
    /// The network is up. Its TSF counts from `zero` by our clock's rate: a target time of its beacons lies
    /// each interval behind it.
    Started { zero: Instant },
    /// The start that was taken came to nothing: the engine did not begin the network, which is
    /// idle again.
    NotStarted(NotStarted),
    /// A client is authorized. Told again of a client that did not leave, it
    /// is that client's new association.
    Joined {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        security: LinkSecurity,
    },
    /// An associated client left, authorized or not.
    Left {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        cause: ApLeaveCause,
    },
    /// What became of a switch that was taken ([`AccessPoint::switch`]).
    Switches(Switches),
    /// The network is down: no client, no key and no frame of it is left.
    Stopped,
}

/// One action to carry out at once.
#[must_use = "carry out the action"]
pub enum ApAction<'a, T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    /// Give the engine this command of the BSS: [`AccessPoint::bss_ended`] follows.
    Bss(BssCommand<BssTicket<T>, T::Block, K, CLIENTS>),
    /// Of a client: [`AccessPoint::client_ended`] follows.
    Client(ClientCommand<ClientTicket<T>, CLIENTS>),
    /// A question to one: [`AccessPoint::query_ended`] follows.
    Query(QueryCommand<QueryTicket<T>, CLIENTS>),
    /// Its TIDs are watched: [`AccessPoint::watch_ended`] follows as they have something to say, or as its
    /// link ends.
    Watch(WatchCommand<WatchTicket<T>, CLIENTS>),
    /// A client associated: the rates of its frames start from what its request made known. Its
    /// link is made next. No end follows.
    Associated {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        facts: ClientFacts,
    },
    /// Start an operation of an SAE exchange on the curve engine:
    /// [`AccessPoint::computed`] follows. The right to ask goes with it: one is out at a time. It is the
    /// last thing the machine asks for, so that what goes out does not wait for it.
    Compute(Operation<'a, ResponderAsker>, T::Curve),
    /// Tell the application.
    Notify(ApNotice<CLIENTS>),
}

/// What became of a received frame: its caller's to count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApReceived {
    /// It changed the machine, or a response to it is owed.
    Taken,
    Dropped(ApDrop),
}

/// Why a received frame changed nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApDrop {
    /// The access point admits nobody now.
    NotServing,
    /// Its sender was told a moment ago that it has no link.
    ToldBefore,
    /// So many were told that it is not ([`STRANGERS`]).
    ToldEnough,
    /// It is no frame to this access point it acts on: malformed, another
    /// BSS's, or of a kind it does not serve.
    NotServed,
    /// It says it is protected, and it did not verify under a key of its
    /// sender, or it is a replay.
    Unverified,
    /// It would end the association or an agreement of a client whose management
    /// frames are protected, or answer a request to it, and it is not: anybody can have sent it.
    Unprotected,
    /// A retransmission of the client's last frame.
    Duplicate,
    /// Its sender has no client's place, or its state has no use for it.
    State,
    /// The handshake refused it: stale, forged or another message.
    Handshake,
    /// The SAE exchanges had no use for it.
    Sae(SaeDrop),
    /// One reply is on its way or owed; the sender asks again.
    ReplyBusy,
}

/// Why the network does not start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApStartRefused {
    /// The present run has not told that it stopped.
    Serving,
    /// The random source gave no group keys, or no color.
    NoRandom,
    /// The access point gave its permits back ([`AccessPoint::give`]).
    NoPermits,
}

/// The network does not run, or stops already.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApNotServing;

/// Where a frame is made: the access point's own part of it, and the tickets and blocks it goes
/// with. A view of a client borrows the client's place, so this is what is left to the encoder.
struct Desk<'a, 'p, T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    config: &'a ApConfig<K>,
    rate: LegacyRate,
    now: Instant,
    courier: &'a mut Courier<'p, T, K, CLIENTS>,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> Desk<'_, '_, T, K, CLIENTS> {
    const fn access_point(&self) -> Eui48 {
        self.config.address.get()
    }

    /// How a frame to one station goes that has no deadline of its own.
    const fn order(&self, class: FrameClass, sealed: FrameProtection) -> FrameOrder {
        FrameOrder {
            class,
            sealed,
            plan: unicast(self.rate),
            until: self
                .now
                .saturating_add(self.config.policy.values().frame.get()),
            goes: FrameGoes::Home,
        }
    }

    /// The management frame in the clear that `write` writes.
    fn management(
        &mut self,
        whose: (TxTag<CLIENTS>, FrameTo<CLIENTS>),
        write: impl FnOnce(&mut [u8; AP_FRAME_CAPACITY]) -> Length<AP_FRAME_CAPACITY>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        self.kept_management(whose, Duration::ZERO, write)
    }

    /// The same of one that waits for a client that may sleep as long as `sleeps`.
    fn kept_management(
        &mut self,
        whose: (TxTag<CLIENTS>, FrameTo<CLIENTS>),
        sleeps: Duration,
        write: impl FnOnce(&mut [u8; AP_FRAME_CAPACITY]) -> Length<AP_FRAME_CAPACITY>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let order = self.order(FrameClass::Management, FrameProtection::Unprotected);
        let order = order.kept(sleeps);
        self.courier.frame(whose, order, |place| Some(write(place)))
    }

    fn authentication(
        &mut self,
        tag: TxTag<CLIENTS>,
        to: IndividualAddress,
        status: StatusCode,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let access_point = self.access_point();
        self.management((tag, FrameTo::Nobodys), |place| {
            write_open_authentication_response(place, access_point, to.get(), status, UNNUMBERED)
        })
    }

    fn disconnect(
        &mut self,
        whose: (TxTag<CLIENTS>, FrameTo<CLIENTS>),
        to: IndividualAddress,
        (kind, reason, sleeps): (ApPeerDisconnectKind, ReasonCode, Duration),
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let access_point = self.access_point();
        self.kept_management(whose, sleeps, |place| {
            write_ap_peer_disconnect(place, access_point, to.get(), kind, reason, UNNUMBERED)
        })
    }

    /// A frame of an SAE exchange.
    fn sae(&mut self, reply: &SaeReply) -> Result<Made<T, CLIENTS>, NotMade> {
        let access_point = self.access_point();
        self.management((TxTag::Sae, FrameTo::Nobodys), |place| {
            write_sae_authentication(
                place,
                access_point,
                reply.peer.get(),
                reply.transaction,
                reply.status,
                reply.body.bounded(),
                UNNUMBERED,
            )
        })
    }

    /// A management frame under the client's pairwise key, which waits for a client that may sleep as long as `sleeps`.
    fn protected<const B: usize>(
        &mut self,
        client: Index<CLIENTS>,
        (to, sleeps): (IndividualAddress, Duration),
        subtype: ApManagementSubtype,
        body: &[u8; B],
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let order = self.order(FrameClass::Management, FrameProtection::Protected);
        let order = order.kept(sleeps);
        let frame = ApProtectedManagementFrame {
            subtype,
            access_point: self.access_point(),
            peer: to.get(),
            sequence_number: UNNUMBERED,
            ccmp_header: [0; CCMP_HEADER_LEN],
            body,
        };
        self.courier
            .frame(linked(client), order, |place| Some(frame.encode(place)))
    }

    /// A frame that tells a client of its end.
    fn farewell(
        &mut self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        (kind, reason, under, sleeps): (ApPeerDisconnectKind, ReasonCode, Under, Duration),
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let whose = match under {
            Under::Nobody => (TxTag::Client(client), FrameTo::Nobodys),
            Under::Link(FrameProtection::Unprotected) => linked(client),
            Under::Link(FrameProtection::Protected) => {
                let subtype = match kind {
                    ApPeerDisconnectKind::Disassociation => ApManagementSubtype::Disassociation,
                    ApPeerDisconnectKind::Deauthentication => ApManagementSubtype::Deauthentication,
                };
                let reason = ReasonCodeField::of(reason).to_bytes();
                return self.protected(client, (to, sleeps), subtype, &reason);
            }
        };
        self.disconnect(whose, to, (kind, reason, sleeps))
    }

    /// An SA Query frame, which went with this.
    fn sa_query(
        &mut self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        send: SendSaQuery<'_>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let body = send.query.encode();
        send.went();
        self.protected(
            client,
            (to, Duration::ZERO),
            ApManagementSubtype::Action,
            &body,
        )
    }

    /// The message that `write` writes into its place, in an unprotected data frame: QoS Data to a
    /// client with QoS, which is sent no other (IEEE Std 802.11-2024, 10.2.3.2).
    fn eapol(
        &mut self,
        client: Index<CLIENTS>,
        (to, qos): (IndividualAddress, PeerQos),
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let class = FrameClass::Eapol(EAPOL_PRIORITY, qos);
        let order = self.order(class, FrameProtection::Unprotected);
        self.eapol_of(client, (to, qos), order, write)
    }

    /// The same under the client's key, for a client that may sleep as long as `sleeps`: it waits for it.
    fn sealed_eapol(
        &mut self,
        client: Index<CLIENTS>,
        (to, qos): (IndividualAddress, PeerQos),
        sleeps: Duration,
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let class = FrameClass::Eapol(EAPOL_PRIORITY, qos);
        let order = self.order(class, FrameProtection::Protected);
        self.eapol_of(client, (to, qos), order.kept(sleeps), write)
    }

    fn eapol_of(
        &mut self,
        client: Index<CLIENTS>,
        (to, qos): (IndividualAddress, PeerQos),
        order: FrameOrder,
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        // The frame around the message, which is written behind it.
        let around = ApDataFrame {
            access_point: self.access_point(),
            destination: to.get(),
            sequence_number: UNNUMBERED,
            priority: EAPOL_PRIORITY,
            qos,
            protection: order.sealed,
            ether_type: EtherType::EAPOL,
            payload: (&[], Length::ZERO),
        };
        self.courier.frame(linked(client), order, |place| {
            let around = around.encode(place).get();
            let message = write(place.get_mut(around..)?)?.len();
            Length::new(around.saturating_add(message)).ok()
        })
    }
}

/// A frame of `client`'s over its link.
const fn linked<const CLIENTS: usize>(
    client: Index<CLIENTS>,
) -> (TxTag<CLIENTS>, FrameTo<CLIENTS>) {
    (
        TxTag::Client(client),
        FrameTo::Client(DataClient::of_index(client)),
    )
}

/// The least of the present members' channel widths, ordered by the HT
/// protection each needs.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Narrowest {
    /// Every member receives 40 MHz, or there is none.
    Mhz40,
    /// An HT member receives 20 MHz only.
    Mhz20,
    /// A member has no HT.
    NonHt,
}

/// What one walk over the places finds of the present members.
#[derive(Clone, Copy)]
struct Members {
    erp: ErpInformation,
    narrowest: Narrowest,
    non_greenfield_present: bool,
}

impl Members {
    const NOBODY: Self = Self {
        erp: ErpInformation::from_bytes([0]),
        narrowest: Narrowest::Mhz40,
        non_greenfield_present: false,
    };

    /// Count `place` in.
    ///
    /// A member without ERP-OFDM rates is non-ERP and requires ERP
    /// protection; Barker_Preamble_Mode follows a non-ERP member that cannot
    /// receive short preambles. A member without HT places the HT BSS in
    /// non-HT mixed mode; otherwise a 20 MHz member of a 40 MHz BSS selects
    /// 20 MHz protection. Overlapping legacy BSSs are not observed.
    fn count(&mut self, place: &Place) {
        let Some(facts) = place.client.member() else {
            return;
        };
        if !facts.legacy_rates.has_ofdm() {
            self.erp = self.erp.with_use_protection(true);
            if facts.preamble == DsssPreamble::Long {
                self.erp = self.erp.with_barker(true);
            }
        }
        let width = match facts.format.ht() {
            None => Narrowest::NonHt,
            Some(ht) => {
                self.non_greenfield_present |= !ht.supports_greenfield();
                if ht.supports_40_mhz() {
                    Narrowest::Mhz40
                } else {
                    Narrowest::Mhz20
                }
            }
        };
        self.narrowest = self.narrowest.max(width);
    }

    /// The protection the members require of every transmitter of a BSS of
    /// `width`.
    const fn protection(self, width: ChannelWidth) -> ApBssProtection {
        ApBssProtection {
            non_erp_present: self.erp.use_protection(),
            erp: ErpProtection::new(self.erp),
            ht: HtOperationProtection {
                mode: match (self.narrowest, width) {
                    (Narrowest::NonHt, _) => HtProtectionMode::NonHtMixed,
                    (Narrowest::Mhz20, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => {
                        HtProtectionMode::TwentyMhz
                    }
                    (Narrowest::Mhz20, ChannelWidth::Mhz20) | (Narrowest::Mhz40, _) => {
                        HtProtectionMode::None
                    }
                },
                non_greenfield_present: self.non_greenfield_present,
            },
        }
    }
}

/// What an association's response says of the BSS.
struct ResponseFacts<'n> {
    /// Of a network that has HE.
    he: Option<&'n HeNetwork>,
    channel: ApChannel,
    security: LinkProtection,
    elements: BssSecurityElements,
    protection: ApBssProtection,
}

impl ResponseFacts<'_> {
    /// The response `answer` to `to`.
    fn of<'c, K>(
        &'c self,
        config: &'c ApConfig<K>,
        to: IndividualAddress,
        asked: ApAssociationAsked,
        answer: ApAssociationAnswer,
        format: ClientFormat,
    ) -> ApAssociationResponse<'c> {
        ApAssociationResponse {
            advertisement: config.advertisement,
            access_point: config.address.get(),
            peer: to.get(),
            asked,
            answer,
            sequence: UNNUMBERED,
            channel: self.channel.get(),
            country: config.country,
            peer_ht: format.ht(),
            he: match format {
                ClientFormat::He(..) => self.he,
                ClientFormat::NonHt | ClientFormat::Ht(_) => None,
            },
            security: self.security,
            elements: self.elements,
            protection: self.protection,
        }
    }
}

/// What a received frame of a serving network may change.
struct Door<
    'm,
    'r,
    'p,
    T: AccessPointTypes,
    K: 'static,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    config: &'m ApConfig<K>,
    courier: &'m Courier<'p, T, K, CLIENTS>,
    network: &'m Network<CLIENTS>,
    air: Air,
    admission: Admission<'m, 'r, EXCHANGES>,
    places: &'m mut [Occupied<'r, Place>; CLIENTS],
    reply: &'m mut Reply<Say>,
}

impl<
    'r,
    'p,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> AccessPoint<'r, 'p, T, K, CLIENTS, EXCHANGES>
{
    const PLACES: () = {
        if CLIENTS == 0 || CLIENTS > 1 << 8 {
            panic!("an access point has one to 256 clients' places");
        }
        if K::CAPS.max_mpdu_length.get() < AP_FRAME_CAPACITY {
            panic!("a transmit buffer of the port holds the access point's longest frame");
        }
    };

    /// Build the access point in `room`, where it stays: idle, without a
    /// network, with the `permits` of its lanes. Its secrets are erased as its handle is let go, and those of a run at
    /// the run's end ([`Self::finish`]).
    pub fn build(
        room: &'r mut MaybeUninit<AccessPointRoom<'r, 'p, T, K, CLIENTS, EXCHANGES>>,
        config: ApConfig<K>,
        permits: Occupied<'p, AccessPointPermits<T, K, CLIENTS>>,
    ) -> Occupied<'r, Self> {
        const { Self::PLACES };
        let AccessPointRoom {
            access_point,
            places,
            exchanges,
            pmksa,
        } = room.write(AccessPointRoom::EMPTY);
        Occupied::fill(
            access_point,
            Self {
                exchanges: SaeResponder::new(exchanges, config.address, config.policy.values().sae),
                config,
                life: Life::Bare,
                courier: Courier::Holds(permits),
                protection: ApBssProtection::default(),
                moves: Moves::Nothing,
                switched: Switched::Nothing,
                places: places
                    .each_mut()
                    .map(|place| Occupied::fill(place, Place::new())),
                reply: Reply::None,
                strangers: [Stranger::Nobody; STRANGERS],
                pmksa: Occupied::fill(pmksa, PmksaCache::new()),
            },
        )
    }

    /// The permits again, for the lanes' reunion: nothing is started any more. `None` until the
    /// access point is idle and every command of it ended.
    pub fn give(&mut self) -> Option<Occupied<'p, AccessPointPermits<T, K, CLIENTS>>> {
        match self.phase() {
            Phase::Idle => self.courier.give(),
            Phase::Starting | Phase::Serving | Phase::Stopping | Phase::Ended => None,
        }
    }

    /// The access point's address, its BSSID.
    pub const fn address(&self) -> IndividualAddress {
        self.config.address
    }

    /// The clients that are authorized, with their addresses.
    pub fn authorized(&self) -> impl Iterator<Item = (Index<CLIENTS>, IndividualAddress)> + '_ {
        Index::every().filter_map(|client| match &client.entry(&self.places).client {
            Client::Authorized(Authorized { peer, .. }) => Some((client, peer.address)),
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Leaving(_)
            | Client::Left(..) => None,
        })
    }

    /// Where the run is; a machine without a network has none.
    const fn phase(&self) -> Phase {
        match &self.life {
            Life::Bare => Phase::Idle,
            Life::Given(_, security) => security.phase(),
        }
    }

    /// Start `network` on `channel`, where the radio is, with a beacon each `interval`. The access point keeps a copy of it
    /// for the run, and the last one's secrets erase. A protected one
    /// draws its group keys here, so that no run continues another's packet numbers.
    ///
    /// The channel is one that the composition made with this access point's advertisement. No other
    /// says of itself that an access point may be there:
    ///
    /// ```compile_fail,E0308
    /// use oer_protocols_ieee80211_contracts_lower_mac::SupportedChannel;
    /// use oer_protocols_ieee80211_core_roles_ap::machine::{AccessPoint, AccessPointTypes};
    /// # use oer_portable_crypto_contracts_engine::random::RandomSource;
    /// # use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
    /// # use oer_protocols_ieee80211_wire::tsf::BeaconInterval;
    /// # use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
    /// fn starts<T: AccessPointTypes, K: Ieee80211Capabilities, R: RandomSource>(
    ///     access_point: &mut AccessPoint<'_, '_, T, K, 4, 1>,
    ///     (network, channel, interval, random): (&ApProfile<4>, SupportedChannel<K>, BeaconInterval, &mut R),
    /// ) {
    ///     let _started = access_point.start(network, channel, interval, random);
    /// }
    /// ```
    /// ```
    /// use oer_protocols_ieee80211_contracts_lower_mac::BssChannel;
    /// use oer_protocols_ieee80211_core_roles_ap::machine::{AccessPoint, AccessPointTypes};
    /// # use oer_portable_crypto_contracts_engine::random::RandomSource;
    /// # use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
    /// # use oer_protocols_ieee80211_wire::tsf::BeaconInterval;
    /// # use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
    /// fn starts<T: AccessPointTypes, K: Ieee80211Capabilities, R: RandomSource>(
    ///     access_point: &mut AccessPoint<'_, '_, T, K, 4, 1>,
    ///     (network, channel, interval, random): (&ApProfile<4>, BssChannel<K>, BeaconInterval, &mut R),
    /// ) {
    ///     let _started = access_point.start(network, channel, interval, random);
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// No network runs by this.
    pub fn start<R: RandomSource>(
        &mut self,
        network: &ApProfile<CLIENTS>,
        channel: BssChannel<K>,
        interval: BeaconInterval,
        random: &mut R,
    ) -> Result<(), ApStartRefused> {
        if matches!(self.courier, Courier::Empty) {
            return Err(ApStartRefused::NoPermits);
        }
        if self.phase() != Phase::Idle {
            return Err(ApStartRefused::Serving);
        }
        // DEPARTURE: at 40 MHz in 2.4 GHz IEEE Std 802.11-2024, 11.15.3.2 has an access point scan for overlapping
        // networks before it starts, and 11.15.12 has it go to 20 MHz while it serves, when a client or a neighbour
        // says that it does not bear 40 MHz or asks for 20, or when an overlapping network is heard or reported.
        // Ours does neither: the width is the profile's, and it neither listens around itself nor reads such
        // reports. A network whose neighbours are not known is 20 MHz wide by its profile. The owner's word,
        // 2026-12-28.
        let air = Air {
            channel: channel.says(),
            interval,
            goes: Goes::Stays,
        };
        let he = match (self.config.advertisement.he, air.channel.get().width()) {
            (Some(he), ChannelWidth::Mhz20) => {
                let [octet] = draw(random).map_err(|RandomRefused| ApStartRefused::NoRandom)?;
                Some(he.network(BssColor::drawn(octet)))
            }
            (Some(_), ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) | (None, _) => None,
        };
        // The secrets of the last one go first, so that the next ones are made where they stay.
        self.life = Life::Bare;
        self.life = Life::Given(
            Network {
                he,
                ssid: network.ssid,
                dtim_period: network.dtim_period,
                limit: network.limit,
            },
            Security::of(&network.security),
        );
        if let Life::Given(_, security) = &mut self.life {
            security.start(air, random)?;
        }
        self.protection = ApBssProtection::default();
        Ok(())
    }

    /// Stop the network: nobody is admitted from now, every client leaves by
    /// its frames, then the interface is left empty. An operation of the curve engine
    /// that is on its way is not waited for: its answer says nothing any more, and [`Self::give`] waits for
    /// the right that it brings. [`ApNotice::Stopped`] is the end.
    ///
    /// DEPARTURE: IEEE Std 802.11-2024, 11.2.3.6 has an access point keep a bufferable frame for a client that sleeps, and
    /// 11.2.2 has a Deauthentication and a Disassociation among those. Of a network that stops none waits, by the owner's
    /// word: the engine is told first that it closes ([`BssCommand::Closes`]), and the farewells go whether their clients
    /// sleep. To wait would make each stop as long as a sleep.
    ///
    /// # Errors
    ///
    /// No network runs, or it stops already.
    pub fn stop(&mut self) -> Result<(), ApNotServing> {
        let Life::Given(_, security) = &mut self.life else {
            return Err(ApNotServing);
        };
        security.stop()?;
        self.close();
        for place in self.places.iter_mut() {
            place.leave(ApLeaveCause::Stopped);
        }
        Ok(())
    }

    /// Move the network to `target` at the first target time of its beacons that is not before `at`:
    /// until then its beacons and Probe Responses say so, and `mode` whether its clients may
    /// transmit. A later order takes the place of this one, until the switch begins.
    /// [`ApNotice::Switches`] tells when that is, or that it is too late.
    ///
    /// From the switch on the network says nothing, until the radio has moved with it, which is not
    /// this machine's to do, or until [`Self::stop`].
    ///
    /// # Errors
    ///
    /// The network does not serve; nothing changed.
    pub fn switch(
        &mut self,
        target: BssChannel<K>,
        mode: ChannelSwitchMode,
        at: Instant,
    ) -> Result<(), ApNotServing> {
        if self.phase() != Phase::Serving {
            return Err(ApNotServing);
        }
        self.moves = Moves::Owed(BssSwitch {
            target: target.says(),
            mode,
            at,
        });
        Ok(())
    }

    /// Remove the client of `address`.
    ///
    /// # Errors
    ///
    /// No client has the address, or it leaves already.
    pub fn remove(&mut self, address: IndividualAddress) -> Result<(), ApNotServing> {
        match client_of(&self.places, address.get()) {
            Some(client) if !client.entry(&self.places).client.leaves() => {
                client.slot(&mut self.places).leave(ApLeaveCause::Removed);
                Ok(())
            }
            Some(_) | None => Err(ApNotServing),
        }
    }

    /// End this run after the port's stop, in place. The port's stop is the end of the run's keys
    /// and links: no client is told, and every secret of the run is erased. The engine still has the facts of its BSS: once the frames and the
    /// words that are on their way ended it is told to stop it, and that end brings their place back
    /// and [`ApNotice::Stopped`]. An operation on its way is waited for as in [`Self::stop`]: by the
    /// permits alone.
    pub fn finish(&mut self) {
        let Life::Given(_, security) = &mut self.life else {
            return;
        };
        if security.phase() == Phase::Idle {
            return;
        }
        security.finish();
        self.close();
        for place in self.places.iter_mut() {
            place.client = Client::Free;
        }
    }

    /// The run admits nobody more: forget the replies that did not go, give
    /// the SAE exchanges up and erase the PMKs they gave.
    fn close(&mut self) {
        self.exchanges.stop();
        self.pmksa.clear();
        self.moves = Moves::Nothing;
        self.switched = Switched::Nothing;
        self.strangers = [Stranger::Nobody; STRANGERS];
        if let Reply::Owed(..) = self.reply {
            self.reply = Reply::None;
        }
    }

    /// The frame of `tag` ended.
    fn frame_ended(&mut self, tag: TxTag<CLIENTS>, end: FrameEnd, now: Instant) {
        match tag {
            // Who asked for a reply or an exchange's frame asks again.
            TxTag::Reply | TxTag::Sae => {}
            TxTag::Client(client) => {
                client
                    .slot(&mut self.places)
                    .frame_ended(end, now, self.config.policy.values());
            }
        }
    }

    /// A command of the BSS ended.
    pub fn bss_ended(&mut self, end: BssEnd<BssTicket<T>, T::Block, K>, now: Instant) {
        match end {
            BssEnd::Frame(ticket, end, block, rooms) => {
                if let Some(tag) = self.courier.frame_ended(ticket, block, rooms) {
                    self.frame_ended(tag, end, now);
                }
            }
            BssEnd::Started(ticket, starts, key) => {
                if let Some(starts) = self.courier.started(ticket, starts, key)
                    && let Life::Given(_, security) = &mut self.life
                {
                    security.started(starts);
                }
            }
            // One that found the interface stopped is told again with the next run.
            BssEnd::Protected(ticket, _) => {
                let _: Option<()> = self.courier.protected(ticket);
            }
            BssEnd::Switches(ticket, switches) => {
                if let Some(()) = self.courier.switches(ticket)
                    && self.phase() == Phase::Serving
                {
                    if let (Switches::At(announced), Life::Given(_, security)) =
                        (switches, &mut self.life)
                    {
                        security.goes(announced.target(), announced.begins());
                    }
                    self.switched = Switched::Told(switches);
                }
            }
            // One that did not go is of a network that stops.
            BssEnd::Closes(ticket) => {
                let _: Option<()> = self.courier.closed(ticket);
            }
            BssEnd::GroupKeyed(ticket, done, room) => {
                if let Some(()) = self.courier.group_keyed(ticket, room)
                    && done == Done::Done
                    && let Life::Given(_, security) = &mut self.life
                    && let Some(keys) = security.group_keys()
                {
                    keys.changed(now, &self.config.policy.values().group_renewal);
                }
            }
            // A machine that has its permits asks for no block's return.
            BssEnd::Stopped(ticket, room) => {
                if let Some(()) = self.courier.stopped(ticket, room)
                    && let Life::Given(_, security) = &mut self.life
                {
                    security.stopped();
                }
            }
        }
    }

    /// A command of a client ended.
    pub fn client_ended(&mut self, end: ClientEnd<ClientTicket<T>, CLIENTS>, now: Instant) {
        if let Some((client, told)) = self.courier.client_ended(end) {
            client
                .slot(&mut self.places)
                .told(told, now, self.config.policy.values());
        }
    }

    /// A question to a client ended.
    pub fn query_ended(&mut self, end: QueryEnd<QueryTicket<T>, CLIENTS>, now: Instant) {
        let QueryEnd {
            client,
            ticket,
            end,
        } = end;
        if let Some(client) = self.courier.query_ended(client, ticket) {
            client.slot(&mut self.places).question_ended(end, now);
        }
    }

    /// The watch of a client's TIDs ended.
    pub fn watch_ended(&mut self, end: WatchEnd<WatchTicket<T>, CLIENTS>, now: Instant) {
        let WatchEnd {
            client,
            ticket,
            what,
        } = end;
        if let Some(client) = self.courier.watch_ended(client, ticket) {
            client.slot(&mut self.places).watched(what, now);
        }
    }

    /// The operation of [`ApAction::Compute`] ended, and the right that it was asked with is back. One that
    /// finds no exchange with an operation out says nothing. Our Commit draws its numbers from what is `lent`,
    /// and the keys and a Confirm that waited for them are hashed there.
    pub fn computed<E: Engines, R: RandomSource>(
        &mut self,
        (completion, right): (Completion<ResponderAsker>, T::Curve),
        now: Instant,
        lent: ApLent<'_, E, R>,
    ) {
        let ApLent { engines, random } = lent;
        self.courier.curve_ended(right);
        // Without a credential there is no exchange: it outlived its run, and another network took the
        // place of its own.
        if let Life::Given(
            _,
            Security::Wpa2AndWpa3 { credential, .. } | Security::Wpa3 { credential, .. },
        ) = &self.life
        {
            self.exchanges.completed(
                completion,
                now,
                SaeLent {
                    credential,
                    engines: &mut *engines,
                    random,
                },
            );
            if let Some(mut door) = self.door() {
                door.read_early_sae(now, engines);
            }
        }
    }

    /// What ended SAE exchanges since the access point was built.
    pub const fn sae_counts(&self) -> SaeCounts {
        self.exchanges.counts()
    }

    /// What a received frame may change, while the network serves.
    fn door(&mut self) -> Option<Door<'_, 'r, 'p, T, K, CLIENTS, EXCHANGES>> {
        let Life::Given(network, security) = &self.life else {
            return None;
        };
        let admission = security.admission(&mut self.exchanges, &mut self.pmksa)?;
        Some(Door {
            config: &self.config,
            courier: &self.courier,
            network,
            air: security.air()?,
            admission,
            places: &mut self.places,
            reply: &mut self.reply,
        })
    }

    /// At `now` a frame came from `address` as of a client, and it has no link: it does not know that it is none. It is
    /// told, as far as a place for that is free ([`STRANGERS`]).
    ///
    /// SOURCE(esp32s31): reasons 6 and 7, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_input` +0x1f0..0x20a and
    /// +0x5ea..0x5fe.
    ///
    /// DEPARTURE: one that is authenticated and not associated is told a Disassociation, by the
    /// owner's word of 2026-12-25, where the vendor sends a Deauthentication: it stays
    /// authenticated and associates at once. SOURCE: IEEE Std 802.11-2024, 11.3.5.1.
    pub fn stranger(&mut self, now: Instant, address: IndividualAddress) -> ApReceived {
        let held = |place: &Stranger| place.holds(now);
        if self
            .strangers
            .iter()
            .filter_map(held)
            .any(|told| told == address.get())
        {
            return ApReceived::Dropped(ApDrop::ToldBefore);
        }
        let Some(at) = self
            .strangers
            .iter()
            .position(|place| held(place).is_none())
        else {
            return ApReceived::Dropped(ApDrop::ToldEnough);
        };
        let until = now.saturating_add(self.config.policy.values().stranger.get());
        let Some(mut door) = self.door() else {
            return ApReceived::Dropped(ApDrop::NotServing);
        };
        let says = match client_of(door.places, address.get()) {
            None => Say::Deauthentication(ReasonCode::INVALID_CLASS2_FRAME),
            Some(client) => match client.entry(door.places).client {
                Client::Authenticated(_) => Say::Disassociation(ReasonCode::INVALID_CLASS3_FRAME),
                Client::Free
                | Client::Associating(_)
                | Client::Handshaking(_)
                | Client::Authorized(_)
                | Client::Leaving(_)
                | Client::Left(..) => return ApReceived::Dropped(ApDrop::State),
            },
        };
        let said = door.say(address, says);
        if said == ApReceived::Taken
            && let Some(place) = self.strangers.get_mut(at)
        {
            *place = Stranger::Told(address.get(), until);
        }
        said
    }

    /// Take one received frame: a management frame to the access point, or
    /// the EAPOL of a client. Data is its link's, never the machine's.
    /// `integrity` is the port's evidence of a protected frame, and `link_metric` the frame's
    /// signal over the noise floor.
    pub fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        frame: &[u8],
        (integrity, link_metric): (Integrity, LinkMetric),
        lent: ApLent<'_, E, R>,
    ) -> ApReceived {
        let Some(mut door) = self.door() else {
            return ApReceived::Dropped(ApDrop::NotServing);
        };
        let Some(header) = DecodedHeader::decode(frame) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        if header.control().is_data() {
            return door.receive_eapol(now, &header, integrity, lent.engines);
        }
        if header.control().protected() {
            return door.receive_protected(&header, integrity);
        }
        let Some(request) = parse_ap_management_request(
            door.config.advertisement,
            frame,
            door.config.address.get(),
        ) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let heard = header.sequence_control();
        if let Some(peer) = client_of(door.places, header.transmitter())
            .and_then(|client| client.slot(door.places).client.peer_mut())
        {
            if header.control().retry() && peer.heard == heard {
                return ApReceived::Dropped(ApDrop::Duplicate);
            }
            peer.heard = heard;
        }
        match request {
            ApManagementRequest::OpenAuthentication { peer } => {
                door.receive_open_authentication(now, peer, heard)
            }
            ApManagementRequest::Association {
                peer,
                asked,
                listens,
                security,
                legacy_rates,
                ht_capabilities,
                he_capabilities,
                preamble,
            } => {
                let rates = NegotiatedLegacyRates::of_set(legacy_rates);
                let facts = rates.map(|legacy_rates| ClientFacts {
                    legacy_rates,
                    preamble,
                    format: ClientFormat::of(
                        ht_capabilities,
                        he_capabilities,
                        door.network.he.as_ref(),
                    ),
                    qos: asked.wmm.qos(),
                    link_metric,
                    sleeps: door.air.interval.listened(listens),
                });
                door.receive_association(now, peer, asked, &security, facts, lent)
            }
            ApManagementRequest::SaeAuthentication {
                peer,
                transaction,
                status,
                body,
            } => door.receive_sae(
                now,
                SaeFrame {
                    peer,
                    heard,
                    transaction,
                    status,
                    body,
                },
                lent.engines,
            ),
            ApManagementRequest::Deauthentication { peer, .. }
            | ApManagementRequest::Disassociation { peer, .. }
                if door.shielded(peer) =>
            {
                // Neither does it start an SA Query. SOURCE(esp32s31): pinned
                // `libnet80211.a[ieee80211_hostap.o]::hostap_recv_mgmt`
                // +0x133e..0x1354.
                ApReceived::Dropped(ApDrop::Unprotected)
            }
            ApManagementRequest::Deauthentication { peer, .. } => door.departed(peer),
            ApManagementRequest::Disassociation { peer, .. } => door.disassociated(peer),
            // Of a client that protects them only what its key opened is its.
            ApManagementRequest::BlockAck { peer, .. } if door.shielded(peer) => {
                ApReceived::Dropped(ApDrop::Unprotected)
            }
            ApManagementRequest::BlockAck { peer, action } => door.block_ack(peer, action),
            // An SA Query is served under its key alone, and the engine answers who looks for the
            // network.
            ApManagementRequest::SaQuery { .. } | ApManagementRequest::Probe { .. } => {
                ApReceived::Dropped(ApDrop::NotServed)
            }
        }
    }

    /// The protection the present members require of every transmitter;
    /// without a run, none.
    pub fn bss_protection(&self) -> ApBssProtection {
        let run = match &self.life {
            Life::Given(_, security) => security.air(),
            Life::Bare => None,
        };
        let Some(air) = run else {
            return ApBssProtection::default();
        };
        let mut members = Members::NOBODY;
        for place in self.places.iter() {
            members.count(place);
        }
        members.protection(air.channel.get().width())
    }

    /// What may be done for `client` now.
    fn ready(&self, client: Index<CLIENTS>) -> crate::client::Ready {
        self.courier.ready(client)
    }

    /// When the machine next needs [`Self::poll_action`] without an input.
    /// What it owes now is not a deadline: poll it first.
    pub fn poll_deadline(&self) -> Option<Instant> {
        Index::every()
            .filter_map(|client| client.entry(&self.places).deadline(self.ready(client)))
            .chain(self.exchanges.deadline())
            .chain(match &self.life {
                Life::Given(_, security) => security.renewal_deadline(),
                Life::Bare => None,
            })
            .min()
    }

    /// The next step at `now`, or `None` until an input or
    /// [`Self::poll_deadline`]. A Message 3 is wrapped and signed on the engines lent, and the group's next
    /// keys are drawn from the random source.
    ///
    /// The machine never owes for ever: each step it hands out moves what
    /// owed it to a state that waits, and so does a frame that was not made.
    #[must_use = "carry out the step before waiting"]
    pub fn poll_action<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        lent: ApLent<'_, E, R>,
    ) -> Option<ApAction<'_, T, K, CLIENTS>> {
        let ApLent { engines, random } = lent;
        loop {
            let lent = ApLent {
                engines: &mut *engines,
                random: &mut *random,
            };
            match self.owed(now, lent) {
                Owed::Act(action) => return Some(action.into()),
                // It ended as one that did not go.
                Owed::NotMade => {}
                Owed::Nothing => break,
            }
        }
        let Life::Given(_, security) = &mut self.life else {
            return None;
        };
        if security.phase() == Phase::Serving {
            let (credential, _) = security.serves()?.sae?;
            if !self.courier.may_compute() {
                return None;
            }
            let operation = self.exchanges.operation(credential)?;
            // It is here, so it goes with the operation.
            return Some(ApAction::Compute(operation, self.courier.curve()?));
        }
        let vacant = Index::every().all(|client: Index<CLIENTS>| {
            let ready = self.courier.ready(client);
            client.entry(&self.places).vacant(ready)
        });
        let rests = vacant && self.courier.quiet();
        if !rests {
            return None;
        }
        match security.cleared()? {
            Cleared::Stop => self.courier.stop().map(ApAction::Bss),
            Cleared::Stopped => Some(ApAction::Notify(ApNotice::Stopped)),
        }
    }

    /// What the machine owes at `now` before a computation or the run's end.
    fn owed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        lent: ApLent<'_, E, R>,
    ) -> Owed<T, K, CLIENTS> {
        let ApLent { engines, random } = lent;
        let Self {
            config,
            life,
            courier,
            protection,
            moves,
            switched,
            places,
            reply,
            exchanges,
            strangers: _,
            pmksa: _,
        } = self;
        let config = &*config;
        let Life::Given(network, security) = life else {
            return Owed::Nothing;
        };
        let network = &*network;
        let offered = security.policy();
        let policy = config.policy.values();
        // One walk: time and the finished steps first, so that what is
        // handed out says what holds now.
        let mut members = Members::NOBODY;
        for client in Index::every() {
            let place = client.slot(places);
            place.settle(now, courier.ready(client), policy);
            members.count(place);
        }
        exchanges.settle(now);
        let Some(air) = security.settle(now) else {
            // A run that did not come up is told of, and an idle one owes nothing.
            return match security.step(MayStart::No) {
                Some(RunStep::Notify(notice)) => Owed::Act(Act::Notify(notice)),
                Some(RunStep::Start(_) | RunStep::Closes) | None => Owed::Nothing,
            };
        };
        let asked = members.protection(air.channel.get().width());
        let may_start = if courier.may_start() {
            MayStart::Yes
        } else {
            MayStart::No
        };
        match security.step(may_start) {
            Some(RunStep::Start(key)) => {
                return Owed::command(courier.start(network.facts(config, offered, air), key));
            }
            Some(RunStep::Closes) => return Owed::command(courier.closes()),
            Some(RunStep::Notify(notice)) => return Owed::Act(Act::Notify(notice)),
            None => {}
        }
        if let Some(keys) = security.group_keys() {
            let renewal = &policy.group_renewal;
            let mut renews = keys.step(now, of_clients(places), renewal, random);
            if let Renews::Begins = renews {
                for place in places.iter_mut() {
                    place.renews();
                }
                // Without a client there is nobody to tell.
                renews = keys.step(now, of_clients(places), renewal, random);
            }
            if let Renews::Changes(key) = renews {
                return Owed::command(courier.group_key(key));
            }
        }
        let serves = security.serves();
        if serves.is_some() && *protection != asked && courier.may_protect() {
            *protection = asked;
            return Owed::command(courier.protect(asked));
        }
        if let Switched::Told(switches) = core::mem::replace(switched, Switched::Nothing) {
            return Owed::Act(Act::Notify(ApNotice::Switches(switches)));
        }
        if serves.is_some()
            && courier.may_switch()
            && let Moves::Owed(switch) = core::mem::replace(moves, Moves::Nothing)
        {
            return Owed::command(courier.switch(switch));
        }
        // A network that begins or ended has no client.
        if serves.is_none() && security.phase() != Phase::Stopping {
            return Owed::Nothing;
        }
        let facts = ResponseFacts {
            he: network.he.as_ref(),
            channel: air.channel,
            security: offered.link_protection(),
            elements: offered.advertisement(),
            protection: asked,
        };
        let group = serves.and_then(|serves| serves.group);
        // Of a network without the keys nothing is settled.
        let numbers = group.map_or(Numbers::Engines, |group| group.numbers);
        // Those to whom something may wait in the engine for their waking.
        let may_wait = Index::every().zip(places.iter());
        let wait = may_wait
            .filter(|(client, place)| place.may_wait(courier.ready(*client)))
            .count();
        let telling = Telling {
            numbers,
            // Nobody is waited for in a network that stops.
            another: if serves.is_none() || wait < WAIT_AT_ONCE {
                Lies::Here
            } else {
                Lies::Away
            },
        };
        let mut desk = Desk {
            config,
            rate: air.channel.rate(),
            now,
            courier,
        };
        for client in Index::every() {
            let ready = desk.courier.ready(client);
            let place = client.slot(places);
            if let Some((address, owes)) = place.owes(now, ready, telling) {
                let step = ClientStep {
                    client,
                    address,
                    facts,
                    group,
                    transition: serves
                        .and_then(|serves| serves.sae)
                        .map_or(PersonalTransition::Unsaid, |(_, transition)| transition),
                    owes,
                };
                let owed = step.carry_out(&mut desk, engines);
                if let Owed::NotMade = owed {
                    place.frame_ended(NOT_MADE, now, policy);
                }
                return owed;
            }
        }
        // What is not a client's is one frame of a kind at a time.
        let may_send = |desk: &Desk<'_, '_, T, K, CLIENTS>, tag| {
            desk.courier.has_block() && !desk.courier.is_out(tag)
        };
        if may_send(&desk, TxTag::Reply)
            && let Reply::Owed(to, what) = core::mem::replace(reply, Reply::None)
        {
            let tag = TxTag::Reply;
            let whose = (tag, FrameTo::Nobodys);
            return Owed::frame(match what {
                Say::Authentication(status) => desk.authentication(tag, to, status),
                Say::AssociationRefused(asked, refusal) => {
                    let answer = ApAssociationAnswer::Refused(refusal);
                    let response = facts.of(config, to, asked, answer, ClientFormat::NonHt);
                    desk.management(whose, |place| response.write(place))
                }
                Say::Deauthentication(reason) => {
                    let says = (
                        ApPeerDisconnectKind::Deauthentication,
                        reason,
                        Duration::ZERO,
                    );
                    desk.disconnect(whose, to, says)
                }
                Say::Disassociation(reason) => {
                    let says = (ApPeerDisconnectKind::Disassociation, reason, Duration::ZERO);
                    desk.disconnect(whose, to, says)
                }
            });
        }
        if may_send(&desk, TxTag::Sae)
            && let Some(said) = exchanges.reply()
        {
            return Owed::frame(desk.sae(&said));
        }
        Owed::Nothing
    }
}

/// How many blocks are left for who joins while clients are told of the group's key or of their end: one that sleeps may keep
/// a frame waiting for its whole Listen Interval.
const LEFT_TO_JOIN: usize = 2;
/// How many clients are told of either at once.
const WAIT_AT_ONCE: usize = GIVEN_FRAMES - LEFT_TO_JOIN;

/// What became of the clients at `places` since this was asked last, and whether the engine may change the group's key as far as they go.
fn of_clients<const CLIENTS: usize>(places: &mut [Occupied<'_, Place>; CLIENTS]) -> (Ended, Knows) {
    let (mut ended, mut knows) = (Ended::Nobody, Knows::All);
    for place in places {
        ended = ended.and(place.take_ended());
        if place.knows() == Knows::NotYet {
            knows = Knows::NotYet;
        }
    }
    (ended, knows)
}

/// The end of a frame that was not made, to its client's state: one whose time was over.
const NOT_MADE: FrameEnd = FrameEnd::NotSent(Unsent::Over);

/// What the machine owes, but for a computation, which borrows its exchange.
enum Act<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Bss(BssCommand<BssTicket<T>, T::Block, K, CLIENTS>),
    Client(ClientCommand<ClientTicket<T>, CLIENTS>),
    Query(QueryCommand<QueryTicket<T>, CLIENTS>),
    Watch(WatchCommand<WatchTicket<T>, CLIENTS>),
    Associated(Index<CLIENTS>, IndividualAddress, ClientFacts),
    Notify(ApNotice<CLIENTS>),
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> From<Act<T, K, CLIENTS>>
    for ApAction<'_, T, K, CLIENTS>
{
    fn from(act: Act<T, K, CLIENTS>) -> Self {
        match act {
            Act::Bss(command) => Self::Bss(command),
            Act::Client(command) => Self::Client(command),
            Act::Query(command) => Self::Query(command),
            Act::Watch(command) => Self::Watch(command),
            Act::Associated(client, address, facts) => Self::Associated {
                client,
                address,
                facts,
            },
            Act::Notify(notice) => Self::Notify(notice),
        }
    }
}

/// See [`AccessPoint::owed`].
enum Owed<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Act(Act<T, K, CLIENTS>),
    /// A frame was owed and not made.
    NotMade,
    Nothing,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> Owed<T, K, CLIENTS> {
    fn frame(made: Result<Made<T, CLIENTS>, NotMade>) -> Self {
        match made {
            Ok(made) => Self::Act(Act::Bss(made.command())),
            Err(NotMade) => Self::NotMade,
        }
    }

    /// `command`, whose ticket was seen here.
    fn command(command: Option<courier::Command<T, K, CLIENTS>>) -> Self {
        command.map_or(Self::Nothing, |command| Self::Act(Act::Bss(command)))
    }

    /// The same of a question.
    fn question(command: Option<QueryCommand<QueryTicket<T>, CLIENTS>>) -> Self {
        command.map_or(Self::Nothing, |command| Self::Act(Act::Query(command)))
    }

    /// The same of a client's.
    fn word(command: Option<ClientCommand<ClientTicket<T>, CLIENTS>>) -> Self {
        command.map_or(Self::Nothing, |command| Self::Act(Act::Client(command)))
    }
}

impl<const CLIENTS: usize> Network<CLIENTS> {
    /// What the engine makes the BSS of, which protects its links as `security` says.
    fn facts<K: Ieee80211Capabilities>(
        &self,
        config: &ApConfig<K>,
        security: ApSecurityPolicy,
        air: Air,
    ) -> BssFacts<K> {
        BssFacts {
            bss: BssData {
                edca: config.edca,
                // Its members are none yet, and the engine knows the BSS's own part.
                protection: BssProtection::UNPROTECTED,
                widest: Widest::Channel,
                color: self.he.as_ref().map_or(BssColor::ZERO, HeNetwork::color),
                own: unicast(air.channel.rate()),
            },
            rule: AccessPointReceive {
                filter: Rules::<K>::BSS,
            },
            group_rate: air.channel.rate(),
            window: config.policy.values().group_window,
            says: BssSays {
                advertisement: config.advertisement,
                he: self.he,
                ssid: self.ssid,
                channel: air.channel,
                country: config.country,
                interval: air.interval,
                dtim: self.dtim_period,
                security: security.advertisement(),
                answers: config.policy.values().answer.get(),
            },
        }
    }
}

/// What a client owes, and what its action is made with.
struct ClientStep<'a, const CLIENTS: usize> {
    client: Index<CLIENTS>,
    address: IndividualAddress,
    facts: ResponseFacts<'a>,
    /// The run's group keys; a network without them builds no Message 3.
    group: Option<Group<'a>>,
    /// What a client that came by SAE is told of the whole network.
    transition: PersonalTransition,
    owes: Owes<'a>,
}

impl<const CLIENTS: usize> ClientStep<'_, CLIENTS> {
    /// The step, handed out.
    fn carry_out<T: AccessPointTypes, K, E: Engines>(
        self,
        desk: &mut Desk<'_, '_, T, K, CLIENTS>,
        engines: &mut E,
    ) -> Owed<T, K, CLIENTS> {
        let Self {
            client,
            address,
            facts,
            group,
            transition,
            owes,
        } = self;
        match owes {
            Owes::AuthenticationResponse(response) => {
                response.went();
                Owed::frame(desk.authentication(
                    TxTag::Client(client),
                    address,
                    StatusCode::SUCCESS,
                ))
            }
            Owes::Announce(announce) => {
                let facts = announce.facts;
                announce.went();
                Owed::Act(Act::Associated(client, address, facts))
            }
            Owes::Link(make) => {
                let link = PeerLink {
                    ends: DataLinkEnds::to_client(address, desk.config.address, make.facts.qos),
                    retry: match desk.config.policy.values().agreements {
                        ClientAgreements::Nothing => None,
                        ClientAgreements::By(policy) => Some(AggregateRetry {
                            attempts: policy.member_attempts().get(),
                        }),
                    },
                    ht: make.facts.format.ht().map(|ht| {
                        let ampdu = ht.ampdu_parameters();
                        HtLimits {
                            spacing: ampdu.spacing(),
                            max_length: ampdu.max_ampdu_length(),
                        }
                    }),
                    windows: [None; 8],
                    management: make.management,
                    sleeps: make.facts.sleeps,
                };
                let link = ClientLink {
                    link,
                    rates: make.facts.rates(),
                };
                make.went();
                Owed::word(desk.courier.link(client, link))
            }
            Owes::AssociationResponse(mut response) => {
                let answer = ApAssociationAnswer::Accepted(AssociationId::of_place(client.widen()));
                let says = facts.of(
                    desk.config,
                    address,
                    response.asked,
                    answer,
                    response.format,
                );
                let then = core::mem::replace(&mut response.then, Then::Nothing);
                response.went();
                let made = desk.management(linked(client), |place| says.write(place));
                Owed::frame(made.map(|made| made.then(then)))
            }
            Owes::Message1(message, sending) => {
                let made = desk.eapol(client, (address, sending.qos), |place| {
                    message.write(place).ok()
                });
                sent(desk, made, sending)
            }
            Owes::Message3(message, sending, last) => {
                let key = match sending.key {
                    Pairwise::Ours => Some(message.pairwise_key()),
                    Pairwise::Given(_) => None,
                };
                let made = group.ok_or(NotMade).and_then(|group| {
                    let keys = group.in_use;
                    let told = Told {
                        gtk: &keys.gtk,
                        igtk: match sending.management {
                            FrameProtection::Protected => Some(&keys.igtk),
                            FrameProtection::Unprotected => None,
                        },
                        // Never to one that came by a pre-shared key (Wi-Fi Alliance, WPA3
                        // Specification 4.0, 9.3.1).
                        transition: match message.akm() {
                            Akm::Sae => transition,
                            Akm::Psk | Akm::PskSha256 => PersonalTransition::Unsaid,
                        },
                    };
                    let made = desk.eapol(client, (address, sending.qos), |place| {
                        write_message3(message, facts.elements, told, last, place, engines)
                    })?;
                    *sending.key = sending.key.given(group.names);
                    Ok(made)
                });
                let made = made.map(|made| match key {
                    Some(key) => {
                        let key = NewKey { peer: address, key };
                        made.behind(desk.courier.key(client, key))
                    }
                    None => made,
                });
                sent(desk, made, sending)
            }
            Owes::GroupMessage1(tells, last) => {
                let made = group.ok_or(NotMade).and_then(|group| {
                    let GroupKeys { gtk, igtk } = group.newest;
                    let igtk = match tells.management {
                        FrameProtection::Protected => Some(igtk),
                        FrameProtection::Unprotected => None,
                    };
                    let connected = &mut *tells.connected;
                    let whose = (address, tells.qos);
                    desk.sealed_eapol(client, whose, tells.sleeps, |place| {
                        let key_data =
                            RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::group(gtk, igtk);
                        let material = Message3Material {
                            key_data: &key_data.ok()?,
                            group_packet_number: last,
                        };
                        connected.group_message1(&material, place, engines).ok()
                    })
                });
                match made {
                    Ok(made) => {
                        tells.went();
                        Owed::frame(Ok(made))
                    }
                    Err(NotMade) => {
                        tells.unsent(desk.now, desk.config.policy.values());
                        Owed::Nothing
                    }
                }
            }
            Owes::Read(read) => {
                read.went();
                Owed::word(desk.courier.reads(client))
            }
            Owes::Release(release) => {
                release.went();
                Owed::word(desk.courier.release(client))
            }
            Owes::Joined(joined) => {
                let security = joined.security;
                joined.went();
                Owed::Act(Act::Notify(ApNotice::Joined {
                    client,
                    address,
                    security,
                }))
            }
            Owes::SaQuery(OwedSaQuery::Frame(send)) => {
                Owed::frame(desk.sa_query(client, address, send))
            }
            Owes::SaQuery(OwedSaQuery::Question(question)) => {
                let word = QueryWord {
                    question: Question::Association(question.transaction),
                    how: SaysHow {
                        plan: unicast(desk.rate),
                        until: question.until,
                    },
                };
                question.went();
                Owed::question(desk.courier.ask(client, word))
            }
            Owes::Agreements(settles) => {
                let how = SaysHow {
                    plan: unicast(desk.rate),
                    until: desk
                        .now
                        .saturating_add(desk.config.policy.values().frame.get()),
                };
                let ask = |courier: &mut Courier<'_, T, K, CLIENTS>, question| {
                    Owed::question(courier.ask(client, QueryWord { question, how }))
                };
                match settles {
                    Settles::Tells(tid, agreed) => {
                        Owed::word(desk.courier.agreement(client, tid, agreed))
                    }
                    Settles::Ends(delba) => ask(desk.courier, Question::Ends(delba)),
                    Settles::Asks(asked) => ask(desk.courier, Question::Agreement(asked)),
                    Settles::Watches(of) => desk
                        .courier
                        .watch(client, of)
                        .map_or(Owed::Nothing, |command| Owed::Act(Act::Watch(command))),
                }
            }
            Owes::Unlink(end) => {
                end.went();
                Owed::word(desk.courier.unlink(client))
            }
            Owes::Farewell(farewell) => {
                let says = (
                    farewell.kind,
                    farewell.reason,
                    farewell.under,
                    farewell.sleeps,
                );
                match desk.farewell(client, address, says) {
                    Ok(made) => {
                        let made = made.then(farewell.then());
                        farewell.went();
                        Owed::frame(Ok(made))
                    }
                    Err(NotMade) => {
                        farewell.unsaid();
                        Owed::NotMade
                    }
                }
            }
            Owes::Left(left) => Owed::Act(Act::Notify(ApNotice::Left {
                client,
                address,
                cause: left.went(),
            })),
        }
    }
}

/// A message of the handshake that was `made`, or was not: then its window opens.
fn sent<T: AccessPointTypes, K, const CLIENTS: usize>(
    desk: &Desk<'_, '_, T, K, CLIENTS>,
    made: Result<Made<T, CLIENTS>, NotMade>,
    sending: Sending<'_>,
) -> Owed<T, K, CLIENTS> {
    match &made {
        Ok(_) => sending.went(),
        Err(NotMade) => sending.unsent(desk.now, desk.config.policy.values()),
    }
    Owed::frame(made)
}

/// The place of the client `address`.
fn client_of<const CLIENTS: usize>(
    places: &[Occupied<'_, Place>; CLIENTS],
    address: Eui48,
) -> Option<Index<CLIENTS>> {
    Index::every().find(|client| {
        client
            .entry(places)
            .client
            .peer()
            .is_some_and(|peer| peer.address.get() == address)
    })
}

impl<T: AccessPointTypes, K, const CLIENTS: usize, const EXCHANGES: usize>
    Door<'_, '_, '_, T, K, CLIENTS, EXCHANGES>
{
    /// See [`place_for_newcomer`].
    fn place_for_newcomer(&self, proof: Proof) -> Option<Index<CLIENTS>> {
        place_for_newcomer(self.places, self.network.limit, proof, |client| {
            self.courier.ready(client)
        })
    }

    fn say(&mut self, to: IndividualAddress, what: Say) -> ApReceived {
        if *self.reply != Reply::None || self.courier.is_out(TxTag::Reply) {
            return ApReceived::Dropped(ApDrop::ReplyBusy);
        }
        *self.reply = Reply::Owed(to, what);
        ApReceived::Taken
    }

    fn receive_open_authentication(
        &mut self,
        now: Instant,
        address: IndividualAddress,
        heard: SequenceControl,
    ) -> ApReceived {
        let until = now.saturating_add(self.config.policy.values().association.get());
        if let Some(client) = client_of(self.places, address.get()) {
            return match &mut client.slot(self.places).client {
                // What it proved by SAE stays, and its time with it.
                Client::Authenticated(client) => {
                    client.response = Answer::Owed;
                    if client.proof == Proof::Open {
                        client.until = until;
                    }
                    ApReceived::Taken
                }
                // DEPARTURE: an associated client's Authentication changes
                // nothing of it; its Association Request does. The frame is
                // unprotected on every BSS, so it must not end an
                // association by itself. SOURCE(esp32s31): the vendor ends it here
                // (pinned `libnet80211.a[ieee80211_hostap.o]::
                // hostap_auth_open` +0xd8..0x114: the application is told
                // that the client left). The owner's word, 2026-12-22.
                Client::Associating(_) | Client::Handshaking(_) | Client::Authorized(_) => {
                    self.say(address, Say::Authentication(StatusCode::SUCCESS))
                }
                Client::Leaving(_) | Client::Left(..) | Client::Free => {
                    ApReceived::Dropped(ApDrop::State)
                }
            };
        }
        let Some(client) = self.place_for_newcomer(Proof::Open) else {
            return self.say(
                address,
                Say::Authentication(StatusCode::DENIED_NO_MORE_STAS),
            );
        };
        client.slot(self.places).client = Client::Authenticated(Authenticated {
            peer: Peer { address, heard },
            proof: Proof::Open,
            response: Answer::Owed,
            until,
        });
        ApReceived::Taken
    }

    /// An SAE Authentication frame: its exchange's, and a client's place once
    /// the station proved that it knows the password.
    fn receive_sae<E: Engines>(
        &mut self,
        now: Instant,
        frame: SaeFrame<'_>,
        engines: &mut E,
    ) -> ApReceived {
        let Some(SaeAdmission {
            pmksa,
            exchanges,
            tokens,
        }) = self.admission.sae()
        else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        match exchanges.receive(now, frame, tokens, engines) {
            SaeReceived::Taken => {}
            SaeReceived::Dropped(drop) => return ApReceived::Dropped(ApDrop::Sae(drop)),
            SaeReceived::Proven(proven) => {
                let until = now.saturating_add(self.config.policy.values().association.get());
                let (limit, courier) = (self.network.limit, self.courier);
                let ready = |client| courier.ready(client);
                admit_proven(proven, until, self.places, pmksa, limit, ready);
            }
        }
        ApReceived::Taken
    }

    /// The keys of an exchange are there: a Confirm that came before them is read.
    fn read_early_sae<E: Engines>(&mut self, now: Instant, engines: &mut E) {
        let Some(SaeAdmission {
            pmksa, exchanges, ..
        }) = self.admission.sae()
        else {
            return;
        };
        if let Some(proven) = exchanges.read_early(now, engines) {
            let until = now.saturating_add(self.config.policy.values().association.get());
            let (limit, courier) = (self.network.limit, self.courier);
            let ready = |client| courier.ready(client);
            admit_proven(proven, until, self.places, pmksa, limit, ready);
        }
    }

    /// Whether the robust management frames of `address` are protected.
    fn shielded(&mut self, address: IndividualAddress) -> bool {
        client_of(self.places, address.get())
            .is_some_and(|client| client.entry(self.places).client.shielded())
    }

    /// A management frame that says it is protected: what the port opened under the key of
    /// its sender, or nothing.
    fn receive_protected(
        &mut self,
        header: &DecodedHeader<'_>,
        integrity: Integrity,
    ) -> ApReceived {
        let unverified = ApReceived::Dropped(ApDrop::Unverified);
        let Some(client) = client_of(self.places, header.transmitter()) else {
            return unverified;
        };
        let place = client.slot(self.places);
        if !place.client.shielded() || integrity.management_body(header).is_none() {
            return unverified;
        }
        place.heard_protected();
        let request = parse_ap_management_request(
            self.config.advertisement,
            header.frame(),
            self.config.address.get(),
        );
        match request {
            Some(ApManagementRequest::Deauthentication { peer, .. }) => self.departed(peer),
            Some(ApManagementRequest::Disassociation { peer, .. }) => self.disassociated(peer),
            Some(ApManagementRequest::SaQuery { query, .. }) => {
                match client.slot(self.places).on_sa_query(query) {
                    Ok(()) => ApReceived::Taken,
                    Err(NoUse) => ApReceived::Dropped(ApDrop::State),
                }
            }
            Some(ApManagementRequest::BlockAck { peer, action }) => self.block_ack(peer, action),
            // The others are never protected.
            Some(
                ApManagementRequest::Probe { .. }
                | ApManagementRequest::OpenAuthentication { .. }
                | ApManagementRequest::SaeAuthentication { .. }
                | ApManagementRequest::Association { .. },
            )
            | None => ApReceived::Dropped(ApDrop::NotServed),
        }
    }

    /// `facts` are the client's, `None` when it shares no legacy rate.
    fn receive_association<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        address: IndividualAddress,
        asked: ApAssociationAsked,
        security: &ApAssociationSecurityObservation<'_>,
        facts: Option<ClientFacts>,
        ApLent { engines, random }: ApLent<'_, E, R>,
    ) -> ApReceived {
        let Some(client) = client_of(self.places, address.get()) else {
            // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::
            // hostap_recv_mgmt` +0x182..0x194: reason 9 to an address that
            // did not authenticate.
            return self.say(
                address,
                Say::Deauthentication(ReasonCode::NOT_AUTHENTICATED),
            );
        };
        if client.entry(self.places).client.leaves() {
            return ApReceived::Dropped(ApDrop::State);
        }
        let policy = self.config.policy.values();
        let place = client.slot(self.places);
        let start = admit(&self.admission, &place.client, address, security)
            .and_then(|admitted| {
                let facts = facts.ok_or(StatusCode::DENIED_RATES)?;
                if facts.sleeps > policy.sleep.get() {
                    // SOURCE: IEEE Std 802.11-2024, 9.4.1.6: the interval says for how long the
                    // access point keeps the client's frames, and it cannot answer a shorter one.
                    return Err(StatusCode::DENIED_LISTEN_INTERVAL_TOO_LARGE);
                }
                Ok((facts, admitted))
            })
            .map_err(ApAssociationRefusal::Status)
            .and_then(
                |(facts, admitted)| match place.passage(now, policy, random) {
                    Passage::ComesBack(time) => Err(ApAssociationRefusal::ComeBack(time)),
                    Passage::Begins => Ok((
                        facts,
                        admitted.start(self.config.address, address, (engines, random))?,
                    )),
                },
            );
        match start {
            // A client that is associated already begins anew: it asks since
            // it lost its association, and proves itself by its handshake.
            // SOURCE: ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
            // `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`
            // (`hostap_new_assoc_sta`: the present state machine is dropped
            // and a new one starts).
            Ok((facts, start)) => {
                place.associate(
                    asked,
                    facts,
                    start,
                    now.saturating_add(policy.association.get()),
                );
                if let Some(SaeAdmission { exchanges, .. }) = self.admission.sae() {
                    exchanges.associated(address);
                }
                ApReceived::Taken
            }
            // A refused request leaves its client as it is.
            //
            // DEPARTURE: IEEE Std 802.11-2024, 11.3.5.5, k) and n) end the association and the keys of a
            // client without management frame protection whose reassociation is refused. The request
            // is open and in anybody's name: one forged frame would end such a client's link, and a
            // client that lost it asks again. The owner's word, 2026-12-24.
            Err(refusal) => self.say(address, Say::AssociationRefused(asked, refusal)),
        }
    }

    /// The client `address` answered a request for an agreement, or ended one. What it asks for itself the
    /// engine took before.
    fn block_ack(&mut self, address: IndividualAddress, action: BlockAckAction) -> ApReceived {
        let client = client_of(self.places, address.get());
        match client.map(|client| client.slot(self.places).on_block_ack(action)) {
            Some(Ok(())) => ApReceived::Taken,
            Some(Err(NoUse)) | None => ApReceived::Dropped(ApDrop::State),
        }
    }

    /// `address` says it leaves.
    fn departed(&mut self, address: IndividualAddress) -> ApReceived {
        match client_of(self.places, address.get()) {
            Some(client) if !client.entry(self.places).client.leaves() => {
                client.slot(self.places).leave(ApLeaveCause::Departed);
                ApReceived::Taken
            }
            Some(_) | None => ApReceived::Dropped(ApDrop::State),
        }
    }

    /// `address` says it is no longer associated.
    fn disassociated(&mut self, address: IndividualAddress) -> ApReceived {
        match client_of(self.places, address.get()).map(|client| &**client.entry(self.places)) {
            // It was not associated.
            Some(Place {
                client: Client::Authenticated(_),
                ..
            }) => ApReceived::Dropped(ApDrop::State),
            _ => self.departed(address),
        }
    }

    /// A data frame: the EAPOL of a client whose handshake runs, or that answers the group's new key.
    fn receive_eapol<E: Engines>(
        &mut self,
        now: Instant,
        header: &DecodedHeader<'_>,
        integrity: Integrity,
        engines: &mut E,
    ) -> ApReceived {
        let control = header.control();
        if header.receiver() != self.config.address.get()
            || !control.fields().to_ds()
            || control.fields().from_ds()
            || control.more_fragments()
            || header.sequence_control().fragment().get() != 0
        {
            return ApReceived::Dropped(ApDrop::NotServed);
        }
        if control.protected() && integrity != Integrity::DecryptedAndVerified {
            return ApReceived::Dropped(ApDrop::Unverified);
        }
        let Some(address) = IndividualAddress::new(header.transmitter()) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let Some(client) = client_of(self.places, address.get()) else {
            return ApReceived::Dropped(ApDrop::State);
        };
        let Some(body) = eapol(header) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let pmk = |akm| self.admission.pmk(akm, address);
        let Ok(frame) = EapolKeyFrame::parse(body) else {
            return ApReceived::Dropped(ApDrop::Handshake);
        };
        let sealed = if control.protected() {
            FrameProtection::Protected
        } else {
            FrameProtection::Unprotected
        };
        match client.slot(self.places).on_eapol(
            pmk,
            (frame, sealed),
            engines,
            now,
            self.config.policy.values(),
        ) {
            Ok(()) => ApReceived::Taken,
            Err(EapolRefused::State) => ApReceived::Dropped(ApDrop::State),
            Err(EapolRefused::Handshake) => ApReceived::Dropped(ApDrop::Handshake),
        }
    }
}

/// The EAPOL packet of a data frame's first MSDU, if it is one.
fn eapol<'f>(header: &DecodedHeader<'f>) -> Option<&'f [u8]> {
    decapsulate_data_frames(DataInterfaceRole::AccessPoint, header.frame())
        .ok()?
        .next()?
        .ok()
        .filter(|msdu| msdu.ether_type == EtherType::EAPOL)
        .map(|msdu| msdu.payload)
}

/// What a client is told in its Message 3.
struct Told<'m> {
    gtk: &'m RsnGtk,
    /// Of one that protects its management frames.
    igtk: Option<&'m RsnIgtk>,
    transition: PersonalTransition,
}

/// Write `message` with the network's `elements` and its group keys into the front of `place`: the
/// message. The last packet number of the GTK is `last`.
fn write_message3<'p, E: Engines>(
    message: Message3<'_>,
    elements: BssSecurityElements,
    told: Told<'_>,
    last: CcmpPacketNumber,
    place: &'p mut [u8],
    engines: &mut E,
) -> Option<&'p mut [u8]> {
    let key_data = RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::build(
        [
            elements.rsne(),
            elements.rsnxe(),
            match message.reads_overriding() {
                ReadsOverriding::Yes => elements.overriding(),
                ReadsOverriding::No => &[],
            },
        ],
        told.gtk,
        told.igtk,
        told.transition,
    )
    .ok()?;
    message
        .write(
            &Message3Material {
                key_data: &key_data,
                group_packet_number: last,
            },
            place,
            engines,
        )
        .ok()
}

#[cfg(test)]
mod tests;
