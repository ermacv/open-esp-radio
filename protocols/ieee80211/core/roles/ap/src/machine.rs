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
//! The access point speaks to its data engine by the commands of three lanes and hears each one's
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

use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, AccessPointReceive, Ieee80211Capabilities, ReceiveRule,
    SupportedEdca, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    BssCommand, BssEnd, BssFacts, BssKeys, Client as DataClient, ClientCommand, ClientEnd,
    FrameClass, FrameEnd, FrameOrder, FrameTo, NewKey, QueryCommand, QueryEnd, QueryWord, SaysHow,
    Then, Unsent,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, HtLimits, PeerLink};
use oer_protocols_ieee80211_core_security_rsn::{
    OwnedEapolFrame, RsnInterface,
    authenticator::{Message3, Message3Material},
    frames::{RSN_PLAIN_KEY_DATA_CAPACITY, RsnPlainKeyData},
    pmksa::{Pmksa, PmksaCache},
    sae::responder::{
        ResponderAsker, SaeCounts, SaeDrop, SaeLent, SaeReceived, SaeReply, SaeResponder,
    },
};
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpPacketNumberStep;
use oer_protocols_ieee80211_core_upper_mac::management::{broadcast, unicast};
use oer_protocols_ieee80211_core_upper_mac::protection::{BasicRates, BssProtection};
use oer_protocols_ieee80211_core_upper_mac::rate_selection::management_rate;
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::ap::{
    AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationAsked, ApAssociationRefusal,
    ApAssociationResponse, ApAssociationSecurityObservation, ApDataFrame, ApManagementRequest,
    ApManagementSubtype, ApPeerDisconnectKind, ApProtectedManagementFrame,
    parse_ap_management_request, probe,
    profile::{Advertisement, ApChannel},
    write_ap_peer_disconnect, write_open_authentication_response, write_sae_authentication,
};
use oer_protocols_ieee80211_wire::beacon::{AP_BEACON_CAPACITY, ApBss, DtimPeriod};
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitch;
use oer_protocols_ieee80211_wire::data::{
    DataHeaderTemplate, DataInterfaceRole, IEEE80211_LEGACY_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN,
    PeerQos, decapsulate_data_frames,
};
use oer_protocols_ieee80211_wire::eapol::{GTK_KDE_LEN, IGTK_KDE_LEN};
use oer_protocols_ieee80211_wire::frame::{DecodedHeader, FrameProtection};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::ht::HtAmpduParameters;
use oer_protocols_ieee80211_wire::management::{
    AssociationId, AuthenticationTransaction, ReasonCodeField,
};
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::protection::{
    ApBssProtection, ErpInformation, ErpProtection, HtOperationProtection, HtProtectionMode,
};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, RSNE_CAPACITY, RSNXE_CAPACITY, SaePwe,
};
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TsfInstant};

use crate::beacon::{ChannelMove, CountedBeacon};
use crate::client::protection::{NoUse, OwedSaQuery, Passage, SendSaQuery};
use crate::client::{
    Answer, Authenticated, Authorized, Client, EapolRefused, Owes, Pairwise, Peer, Place, Proof,
    Sending, Under,
};
pub use crate::client::{ApLeaveCause, ClientFacts, ClientFormat};
use crate::policy::ApPolicy;
use crate::profile::{ApClientLimit, ApProfile, ApProfileError, ApSecurity};
use crate::security_policy::ApSecurityPolicy;
use crate::tbtt::{TsfLink, next_tbtt};

mod admission;
mod courier;
mod run;

use admission::{Admission, admit, place_for_newcomer};
pub use courier::{AccessPointPermits, AccessPointTypes, ClientPermits};
use courier::{BssTicket, ClientTicket, Courier, Made, NotMade, QueryTicket, TxTag};
use run::{Cleared, GroupKeys, MayStart, Phase, Run, RunStep, Security};

/// The longest EAPOL frame the access point sends: Message 3 with the
/// longest key data and its wrap.
const EAPOL_CAPACITY: usize = 256;

/// The longest frame that the access point encodes, without its FCS and without the TIM's growth:
/// the least that a block of its frames holds.
pub const AP_FRAME_CAPACITY: usize = {
    /// The IEEE 802.1X header and the EAPOL-Key fields before the Key Data
    /// (IEEE Std 802.11-2020, 12.7.2, with a 16-octet MIC).
    const EAPOL_KEY_LEN: usize = 99;
    /// The octets the key wrap adds (RFC 3394).
    const WRAP_LEN: usize = 8;
    /// What the key data is padded to (IEEE Std 802.11-2020, 12.7.2).
    const PADDING: usize = 8;
    if RSNE_CAPACITY + RSNXE_CAPACITY + GTK_KDE_LEN + IGTK_KDE_LEN + PADDING
        > RSN_PLAIN_KEY_DATA_CAPACITY
    {
        panic!("the longest key data fits its place");
    }
    if EAPOL_KEY_LEN + RSN_PLAIN_KEY_DATA_CAPACITY + WRAP_LEN > EAPOL_CAPACITY {
        panic!("the longest Message 3 fits the access point's EAPOL frame");
    }
    let capacity = IEEE80211_LEGACY_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN + EAPOL_CAPACITY;
    if capacity < AP_BEACON_CAPACITY || capacity < AP_ASSOCIATION_RESPONSE_LEN {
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
        match SupportedFilter::new(ReceiveRule::BSS_MEMBER.union(ReceiveRule::ProbeRequests.set()))
        {
            Some(filter) => filter,
            None => panic!("an access point's port receives its clients and who looks for it"),
        }
    };
}

/// What the access point is, for every run.
pub struct ApConfig<K> {
    /// Its address, its BSSID.
    pub address: IndividualAddress,
    /// What it advertises of its radio.
    pub advertisement: Advertisement,
    /// What its own frames contend by, and how long an MSDU of each access category lives.
    pub edca: SupportedEdca<K>,
    /// The application's numbers.
    pub policy: ApPolicy,
}

/// What a step is lent: the AES engine and the source of random octets.
pub struct ApLent<'l, E, R> {
    pub aes: &'l mut E,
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

/// What the application chose of the network, its security apart.
struct Network<const CLIENTS: usize> {
    ssid: Ssid,
    channel: ApChannel,
    beacon_interval: BeaconInterval,
    dtim_period: DtimPeriod,
    limit: ApClientLimit<CLIENTS>,
    /// The rate of the access point's own frames and of its group's: the lowest that every
    /// station of the BSS has.
    rate: LegacyRate,
}

/// The access point's TSF, as its beacons follow it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tsf {
    /// It does not run: no beacon is due.
    Stopped,
    /// The next beacon is due at `next`, a multiple of the beacon interval
    /// (IEEE Std 802.11-2020, 11.1.3.2).
    Running { link: TsfLink, next: TsfInstant },
}

/// A frame to an address that no client's place answers: one at a time, a
/// newer one is dropped and its sender asks again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply<T> {
    None,
    Owed(IndividualAddress, T),
}

/// What [`Reply`] says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Say {
    Authentication(StatusCode),
    AssociationRefused(ApAssociationAsked, ApAssociationRefusal),
    Deauthentication(ReasonCode),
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
/// # use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
/// # use oer_protocols_ieee80211_core_roles_ap::machine::{
/// #     AccessPoint, AccessPointPermits, AccessPointTypes, ApConfig,
/// # };
/// fn none<T: AccessPointTypes, K: Ieee80211Capabilities>(
///     place: &mut MaybeUninit<AccessPoint<T, K, 0, 1>>,
///     config: ApConfig<K>,
///     permits: AccessPointPermits<T, K, 0>,
/// ) {
///     let _access_point = AccessPoint::build(place, config, permits);
/// }
/// # use oer_protocols_ieee80211_testing_model::{ModelBlock, ModelCaps};
/// # enum Types {}
/// # impl AccessPointTypes for Types {
/// #     type Tickets = ();
/// #     type Block = ModelBlock;
/// # }
/// # let _built: fn(&mut MaybeUninit<AccessPoint<Types, ModelCaps, 0, 1>>, ApConfig<ModelCaps>, AccessPointPermits<Types, ModelCaps, 0>) = none;
/// ```
pub struct AccessPoint<
    T: AccessPointTypes,
    K: 'static,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    config: ApConfig<K>,
    life: Life<CLIENTS>,
    tsf: Tsf,
    channel_move: ChannelMove,
    /// What its commands to the engine wait on, and so what is on its way.
    courier: Courier<T, K, CLIENTS>,
    /// What the engine was told last that the members ask of every transmitter.
    protection: ApBssProtection,
    places: [Place; CLIENTS],
    reply: Reply<Say>,
    probe: Reply<()>,
    /// The SAE exchanges of a WPA3 network, none for another. They lie beside
    /// the network and not in it: an operation of the curve engine that is on
    /// its way outlives the end of its run, and its completion still comes.
    exchanges: SaeResponder<EXCHANGES>,
    /// The PMKs of a WPA3 run's clients, each by its SAE exchange and with
    /// the method of it. The table is emptied when a run ends, and stays in
    /// its place.
    pmksa: PmksaCache<IndividualAddress, SaePwe>,
}

/// What the application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApNotice<const CLIENTS: usize> {
    /// The network is up.
    Started,
    /// The start that was taken came to nothing: the engine did not begin the network, which is
    /// idle again.
    NotStarted(ApNotStarted),
    /// A client is authorized. Told again of a client that did not leave, it
    /// is that client's new association.
    Joined {
        client: Index<CLIENTS>,
        address: IndividualAddress,
    },
    /// An associated client left, authorized or not.
    Left {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        cause: ApLeaveCause,
    },
    /// The network is down: no client, no key and no frame of it is left.
    Stopped,
}

/// Why the engine did not begin a network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApNotStarted {
    /// The radio stopped: the interface's data does not flow.
    NoData,
    /// The channel that the radio is on does not carry the network's rate.
    NoRate,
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
    /// A client associated: the rates of its frames start from what its request made known. Its
    /// link is made next. No end follows.
    Associated {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        facts: ClientFacts,
    },
    /// Start an operation of an SAE exchange on the curve engine:
    /// [`AccessPoint::computed`] follows. It is the last thing the machine
    /// asks for, so that what goes out does not wait for it.
    Compute(Operation<'a, ResponderAsker>),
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
    /// It is no frame to this access point it acts on: malformed, another
    /// BSS's, or of a kind it does not serve.
    NotServed,
    /// It says it is protected, and it did not verify under a key of its
    /// sender, or it is a replay.
    Unverified,
    /// It would end the association of a client whose management frames are
    /// protected, and it is not: anybody can have sent it.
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
    /// No network was given ([`AccessPoint::set_profile`]).
    NoNetwork,
    /// The present run has not told that it stopped.
    Serving,
    /// The random source gave no group keys.
    NoRandom,
    /// The access point gave its permits back ([`AccessPoint::give`]).
    NoPermits,
}

/// The network does not run, or stops already.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApNotServing;

/// Where a frame is made: the access point's own part of it, and the tickets and blocks it goes
/// with. A view of a client borrows the client's place, so this is what is left to the encoder.
struct Desk<'a, T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    config: &'a ApConfig<K>,
    rate: LegacyRate,
    now: Instant,
    courier: &'a mut Courier<T, K, CLIENTS>,
}

impl<T: AccessPointTypes, K, const CLIENTS: usize> Desk<'_, T, K, CLIENTS> {
    const fn access_point(&self) -> Eui48 {
        self.config.address.get()
    }

    /// How a frame to one station goes that has no deadline of its own.
    const fn order(&self, class: FrameClass, sealed: FrameProtection) -> FrameOrder {
        FrameOrder {
            class,
            sealed,
            plan: unicast(self.rate),
            until: self.now.saturating_add(self.config.policy.values().frame),
        }
    }

    /// The management frame in the clear that `write` writes.
    fn management(
        &mut self,
        whose: (TxTag<CLIENTS>, FrameTo<CLIENTS>),
        write: impl FnOnce(&mut [u8; AP_FRAME_CAPACITY]) -> Length<AP_FRAME_CAPACITY>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let order = self.order(FrameClass::Management, FrameProtection::Unprotected);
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
        kind: ApPeerDisconnectKind,
        reason: ReasonCode,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let access_point = self.access_point();
        self.management(whose, |place| {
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

    /// A management frame under the client's pairwise key.
    fn protected<const B: usize>(
        &mut self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        subtype: ApManagementSubtype,
        body: &[u8; B],
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let order = self.order(FrameClass::Management, FrameProtection::Protected);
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
        (kind, reason, under): (ApPeerDisconnectKind, ReasonCode, Under),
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
                return self.protected(client, to, subtype, &reason);
            }
        };
        self.disconnect(whose, to, kind, reason)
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
        self.protected(client, to, ApManagementSubtype::Action, &body)
    }

    /// The message that `write` writes into its place, in an unprotected data frame without QoS.
    fn eapol(
        &mut self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Made<T, CLIENTS>, NotMade> {
        let class = FrameClass::Eapol(EAPOL_PRIORITY, PeerQos::NonQos);
        let order = self.order(class, FrameProtection::Unprotected);
        // The frame around the message, which is written behind it.
        let around = ApDataFrame {
            access_point: self.access_point(),
            destination: to.get(),
            sequence_number: UNNUMBERED,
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

/// The beacon that is due: the views of what its hand-out moves.
struct BeaconDue<'a> {
    link: TsfLink,
    tsf: &'a mut Tsf,
    due: TsfInstant,
    counted: CountedBeacon<'a>,
}

impl<'a> BeaconDue<'a> {
    /// The beacon, when one is due at `now`.
    fn at(now: Instant, tsf: &'a mut Tsf, channel_move: &'a mut ChannelMove) -> Option<Self> {
        match *tsf {
            Tsf::Running { link, next: due } if link.owner(due) <= now => Some(Self {
                link,
                tsf,
                due,
                counted: channel_move.beacon()?,
            }),
            Tsf::Running { .. } | Tsf::Stopped => None,
        }
    }

    /// It is handed out at `now`: until when it is of use, and the channel switch it carries.
    fn went(self, now: Instant, interval: BeaconInterval) -> (Instant, Option<ChannelSwitch>) {
        // A late beacon moves no later one: the schedule is the TSF's. Past
        // the end of time no beacon is due.
        let (tsf, until) = match next_tbtt(self.due, interval, self.link.tsf(now)) {
            Some(next) => (
                Tsf::Running {
                    link: self.link,
                    next,
                },
                self.link.owner(next),
            ),
            None => (Tsf::Stopped, now),
        };
        *self.tsf = tsf;
        (until, self.counted.went())
    }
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
        if !facts.legacy_rate.is_ofdm() {
            self.erp = self.erp.with_use_protection(true);
            if facts.preamble == DsssPreamble::Long {
                self.erp = self.erp.with_barker(true);
            }
        }
        let width = match facts.format {
            ClientFormat::NonHt => Narrowest::NonHt,
            ClientFormat::Ht(ht) => {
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

/// What the engine is told of the protection that `protection` asks of every transmitter, of a BSS
/// that advertises `advertisement`.
fn told_protection(
    advertisement: &Advertisement,
    security: LinkProtection,
    protection: ApBssProtection,
) -> BssProtection {
    BssProtection {
        erp: protection.erp,
        ht: protection.ht.mode,
        basic_rates: basic_rates(advertisement),
        short_preamble: advertisement.capabilities(security).short_preamble(),
        ..BssProtection::UNPROTECTED
    }
}

/// The rates that every station of the BSS has.
fn basic_rates(advertisement: &Advertisement) -> BasicRates {
    let rates = &advertisement.legacy_rates;
    BasicRates::from_rate_elements(rates.supported(), rates.extended())
}

/// What an association's response says of the BSS.
struct ResponseFacts {
    channel: ApChannel,
    security: LinkProtection,
    elements: BssSecurityElements,
    protection: ApBssProtection,
}

impl ResponseFacts {
    /// The response `answer` to `to`.
    fn of<'c, K>(
        &self,
        config: &'c ApConfig<K>,
        to: IndividualAddress,
        asked: ApAssociationAsked,
        answer: ApAssociationAnswer,
        format: ClientFormat,
    ) -> ApAssociationResponse<'c> {
        ApAssociationResponse {
            advertisement: &config.advertisement,
            access_point: config.address.get(),
            peer: to.get(),
            asked,
            answer,
            sequence: UNNUMBERED,
            channel: self.channel.get(),
            peer_ht: match format {
                ClientFormat::NonHt => None,
                ClientFormat::Ht(ht) => Some(ht),
            },
            security: self.security,
            elements: self.elements,
            protection: self.protection,
        }
    }
}

/// What a received frame of a serving network may change.
struct Door<'m, T: AccessPointTypes, K: 'static, const CLIENTS: usize, const EXCHANGES: usize> {
    config: &'m ApConfig<K>,
    courier: &'m Courier<T, K, CLIENTS>,
    network: &'m Network<CLIENTS>,
    admission: Admission<'m, EXCHANGES>,
    places: &'m mut [Place; CLIENTS],
    reply: &'m mut Reply<Say>,
    probe: &'m mut Reply<()>,
}

impl<T: AccessPointTypes, K: Ieee80211Capabilities, const CLIENTS: usize, const EXCHANGES: usize>
    AccessPoint<T, K, CLIENTS, EXCHANGES>
{
    const PLACES: () = {
        if CLIENTS == 0 || CLIENTS > 1 << 8 {
            panic!("an access point has one to 256 clients' places");
        }
    };

    /// Build the access point in `place`, where it stays: idle, without a
    /// network, with the `permits` of its lanes. Its secrets are erased as its handle is let go, and those of a run at
    /// the run's end ([`Self::finish`]).
    pub fn build(
        place: &mut MaybeUninit<Self>,
        config: ApConfig<K>,
        permits: AccessPointPermits<T, K, CLIENTS>,
    ) -> Occupied<'_, Self> {
        const { Self::PLACES };
        Occupied::fill(
            place,
            Self {
                exchanges: SaeResponder::new(config.address, config.policy.values().sae),
                config,
                life: Life::Bare,
                tsf: Tsf::Stopped,
                channel_move: ChannelMove::Staying,
                courier: Courier::new(permits),
                protection: ApBssProtection::default(),
                places: [const { Place::new() }; CLIENTS],
                reply: Reply::None,
                probe: Reply::None,
                pmksa: PmksaCache::new(),
            },
        )
    }

    /// The permits again, for the lanes' reunion: nothing is started any more. `None` until the
    /// access point is idle and every command of it ended.
    pub fn give(&mut self) -> Option<AccessPointPermits<T, K, CLIENTS>> {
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

    /// Name the network the next run serves, in place of the last one, whose
    /// secrets erase. The access point keeps a copy of `profile`, since it
    /// serves the network at every start; the application's own is untouched.
    ///
    /// # Errors
    ///
    /// The access point serves; or its advertisement cannot be sent on the
    /// network's channel, and it has no network then.
    pub fn set_profile(&mut self, profile: &ApProfile<CLIENTS>) -> Result<(), ApProfileError> {
        if self.phase() != Phase::Idle {
            return Err(ApProfileError::Serving);
        }
        self.life = Life::Bare;
        self.channel_move = ChannelMove::Staying;
        let channel = ApChannel::new(profile.channel, &self.config.advertisement)
            .map_err(ApProfileError::Channel)?;
        let basic = basic_rates(&self.config.advertisement);
        let rate = management_rate(profile.channel.band(), Some(&basic))
            .ok_or(ApProfileError::NoBasicRate)?;
        self.life = Life::Given(
            Network {
                ssid: profile.ssid,
                channel,
                beacon_interval: profile.beacon_interval,
                dtim_period: profile.dtim_period,
                limit: profile.limit,
                rate,
            },
            match &profile.security {
                ApSecurity::Open => Security::Open(Run::Idle),
                ApSecurity::Wpa2Personal { pmk } => Security::Wpa2 {
                    pmk: pmk.duplicate(),
                    run: Run::Idle,
                },
                ApSecurity::Wpa3Personal { credential } => Security::Wpa3 {
                    credential: credential.duplicate(),
                    run: Run::Idle,
                },
            },
        );
        Ok(())
    }

    /// Start the network. A protected one draws its group keys here, so that
    /// no run continues another's packet numbers.
    ///
    /// # Errors
    ///
    /// Nothing changed.
    pub fn start<R: RandomSource>(&mut self, random: &mut R) -> Result<(), ApStartRefused> {
        let Life::Given(_, security) = &mut self.life else {
            return Err(ApStartRefused::NoNetwork);
        };
        if matches!(self.courier, Courier::Empty) {
            return Err(ApStartRefused::NoPermits);
        }
        security.start(random)?;
        self.protection = ApBssProtection::default();
        Ok(())
    }

    /// Stop the network: nobody is admitted from now, every client leaves by
    /// its frames, then the interface is left empty. An operation of the curve engine
    /// that is on its way is waited for, as a frame is; its answer says
    /// nothing any more. [`ApNotice::Stopped`] is the end.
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
        for place in &mut self.places {
            place.leave(ApLeaveCause::Stopped);
        }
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

    /// End this run after the port's stop, in place. The port's stop is the
    /// end of the run's keys and links: nothing is owed to them. Every secret of the run is
    /// erased; the network stays
    /// for the next [`Self::start`]. [`ApNotice::Stopped`] is still owed. A
    /// frame on its way is the engine's until its end, across the next start,
    /// and keeps its place from another client; a word to a client is waited for by that start.
    /// An operation on its way is the
    /// curve engine's, not the port's: it is not waited for, and keeps its
    /// exchange's place until [`Self::computed`].
    pub fn finish(&mut self) {
        let Life::Given(_, security) = &mut self.life else {
            return;
        };
        if security.phase() == Phase::Idle {
            return;
        }
        security.finish();
        self.tsf = Tsf::Stopped;
        self.close();
        for place in &mut self.places {
            place.client = Client::Free;
        }
    }

    /// The run admits nobody more: forget the replies that did not go, give
    /// the SAE exchanges up and erase the PMKs they gave.
    fn close(&mut self) {
        self.exchanges.stop();
        self.pmksa.clear();
        if let Reply::Owed(..) = self.reply {
            self.reply = Reply::None;
        }
        if let Reply::Owed(..) = self.probe {
            self.probe = Reply::None;
        }
    }

    /// The access point's TSF restarted from zero at `now`: the beacons
    /// follow it.
    pub const fn tsf_started(&mut self, now: Instant) {
        self.tsf = Tsf::Running {
            link: TsfLink::started(now),
            next: TsfInstant::EPOCH,
        };
    }

    /// The TSF stopped: no beacon is due.
    pub const fn tsf_stopped(&mut self) {
        self.tsf = Tsf::Stopped;
    }

    /// The frame of `tag` ended.
    fn frame_ended(&mut self, tag: TxTag<CLIENTS>, end: FrameEnd, now: Instant) {
        match tag {
            // Who asked for a reply, a probe response or an exchange's frame asks again, and the
            // next beacon follows its time.
            TxTag::Beacon | TxTag::ProbeResponse | TxTag::Reply | TxTag::Sae => {}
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
            BssEnd::Started(ticket, starts, room) => {
                if let Some(()) = self.courier.started(ticket, room)
                    && let Life::Given(_, security) = &mut self.life
                {
                    security.started(starts);
                }
            }
            // One that found the interface stopped is told again with the next run.
            BssEnd::Protected(ticket, _) => {
                let _: Option<()> = self.courier.protected(ticket);
            }
            BssEnd::Stopped(ticket) => {
                if let Some(()) = self.courier.stopped(ticket)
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
    pub fn query_ended(&mut self, end: QueryEnd<QueryTicket<T>, CLIENTS>) {
        let QueryEnd {
            client,
            ticket,
            end,
        } = end;
        if let Some(client) = self.courier.query_ended(client, ticket) {
            client.slot(&mut self.places).question_ended(end);
        }
    }

    /// The operation of [`ApAction::Compute`] ended. Our Commit draws its
    /// numbers from `random`.
    pub fn computed<R: RandomSource>(
        &mut self,
        completion: Completion<ResponderAsker>,
        now: Instant,
        random: &mut R,
    ) {
        match &self.life {
            Life::Given(_, Security::Wpa3 { credential, .. }) => {
                self.exchanges
                    .completed(completion, now, SaeLent { credential, random });
            }
            // It outlived its run, and another network took the place of its
            // own.
            Life::Bare | Life::Given(_, Security::Open(_) | Security::Wpa2 { .. }) => {
                self.exchanges.discarded(completion);
            }
        }
    }

    /// What ended SAE exchanges since the access point was built.
    pub const fn sae_counts(&self) -> SaeCounts {
        self.exchanges.counts()
    }

    /// What a received frame may change, while the network serves.
    fn door(&mut self) -> Option<Door<'_, T, K, CLIENTS, EXCHANGES>> {
        let Life::Given(network, security) = &self.life else {
            return None;
        };
        let admission = security.admission(&mut self.exchanges, &mut self.pmksa)?;
        Some(Door {
            config: &self.config,
            courier: &self.courier,
            network,
            admission,
            places: &mut self.places,
            reply: &mut self.reply,
            probe: &mut self.probe,
        })
    }

    /// A data frame came from `address`, which has no link: a client that
    /// does not know that it is none.
    ///
    /// SOURCE(esp32s31): reasons 6 and 7, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_input` +0x1f0..0x20a and
    /// +0x5ea..0x5fe.
    pub fn stranger(&mut self, address: IndividualAddress) -> ApReceived {
        let Some(mut door) = self.door() else {
            return ApReceived::Dropped(ApDrop::NotServing);
        };
        let reason = match client_of(door.places, address.get()) {
            None => ReasonCode::INVALID_CLASS2_FRAME,
            Some(client) => match client.entry(door.places).client {
                Client::Authenticated(_) => ReasonCode::INVALID_CLASS3_FRAME,
                Client::Free
                | Client::Associating(_)
                | Client::Handshaking(_)
                | Client::Authorized(_)
                | Client::Leaving(_)
                | Client::Left(..) => return ApReceived::Dropped(ApDrop::State),
            },
        };
        door.say(address, Say::Deauthentication(reason))
    }

    /// Take one received frame: a management frame to the access point, or
    /// the EAPOL of a client. Data is its link's, never the machine's.
    /// `integrity` is the port's evidence of a protected frame.
    pub fn receive<E: Aes128Engine, R: RandomSource>(
        &mut self,
        now: Instant,
        frame: &[u8],
        integrity: Integrity,
        lent: ApLent<'_, E, R>,
    ) -> ApReceived {
        let Some(mut door) = self.door() else {
            return ApReceived::Dropped(ApDrop::NotServing);
        };
        let Some(header) = DecodedHeader::decode(frame) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        if header.control().is_data() {
            return door.receive_eapol(now, &header, integrity, lent.aes);
        }
        if header.control().protected() {
            return door.receive_protected(&header, integrity);
        }
        let Some(request) = parse_ap_management_request(
            &door.config.advertisement,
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
            ApManagementRequest::Probe { peer, ssid } => door.receive_probe(peer, ssid),
            ApManagementRequest::OpenAuthentication { peer } => {
                door.receive_open_authentication(now, peer, heard)
            }
            ApManagementRequest::Association {
                peer,
                asked,
                security,
                legacy_rate,
                ht_capabilities,
                preamble,
            } => {
                let facts = legacy_rate.map(|legacy_rate| ClientFacts {
                    legacy_rate,
                    preamble,
                    format: match ht_capabilities {
                        None => ClientFormat::NonHt,
                        Some(ht) => ClientFormat::Ht(ht),
                    },
                    qos: asked.wmm.qos(),
                });
                door.receive_association(now, peer, asked, &security, facts, lent.random)
            }
            ApManagementRequest::SaeAuthentication {
                peer,
                transaction,
                status,
                body,
            } => door.receive_sae(
                now,
                Peer {
                    address: peer,
                    heard,
                },
                transaction,
                status,
                body,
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
            // An SA Query is served under its key alone; Block Ack is the
            // holder's of the data.
            ApManagementRequest::BlockAck { .. } | ApManagementRequest::SaQuery { .. } => {
                ApReceived::Dropped(ApDrop::NotServed)
            }
        }
    }

    /// The protection the present members require of every transmitter;
    /// without a network, none.
    pub fn bss_protection(&self) -> ApBssProtection {
        let Life::Given(network, _) = &self.life else {
            return ApBssProtection::default();
        };
        let mut members = Members::NOBODY;
        for place in &self.places {
            members.count(place);
        }
        members.protection(network.channel.get().width())
    }

    /// What may be done for `client` now.
    fn ready(&self, client: Index<CLIENTS>) -> crate::client::Ready {
        self.courier.ready(client)
    }

    /// When the machine next needs [`Self::poll_action`] without an input.
    /// What it owes now is not a deadline: poll it first.
    pub fn poll_deadline(&self) -> Option<Instant> {
        let may_beacon = self.courier.has_block() && !self.courier.is_out(TxTag::Beacon);
        let beacon = match (self.phase(), self.tsf, self.channel_move) {
            // Without a block, or while the last one is on its way, its end comes first.
            (
                Phase::Serving,
                Tsf::Running { link, next },
                ChannelMove::Staying | ChannelMove::Counting(..),
            ) if may_beacon => Some(link.owner(next)),
            _ => None,
        };
        Index::every()
            .filter_map(|client| client.entry(&self.places).deadline(self.ready(client)))
            .chain(beacon)
            .chain(self.exchanges.deadline())
            .min()
    }

    /// The next step at `now`, or `None` until an input or
    /// [`Self::poll_deadline`]. A Message 3 is wrapped and signed on `aes`.
    ///
    /// The machine never owes for ever: each step it hands out moves what
    /// owed it to a state that waits, and so does a frame that was not made.
    #[must_use = "carry out the step before waiting"]
    pub fn poll_action<E: Aes128Engine>(
        &mut self,
        now: Instant,
        aes: &mut E,
    ) -> Option<ApAction<'_, T, K, CLIENTS>> {
        loop {
            match self.owed(now, aes) {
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
            let credential = security.serves()?.credential?;
            return self.exchanges.operation(credential).map(ApAction::Compute);
        }
        let vacant = Index::every().all(|client: Index<CLIENTS>| {
            let ready = self.courier.ready(client);
            client.entry(&self.places).vacant(ready)
        });
        let rests = vacant && self.courier.quiet() && !self.exchanges.computing();
        if !rests {
            return None;
        }
        match security.cleared()? {
            Cleared::Stop => self.courier.stop().map(ApAction::Bss),
            Cleared::Stopped => Some(ApAction::Notify(ApNotice::Stopped)),
        }
    }

    /// What the machine owes at `now` before a computation or the run's end.
    fn owed<E: Aes128Engine>(&mut self, now: Instant, aes: &mut E) -> Owed<T, K, CLIENTS> {
        let Self {
            config,
            life,
            tsf,
            channel_move,
            courier,
            protection,
            places,
            reply,
            probe,
            exchanges,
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
        let asked = members.protection(network.channel.get().width());
        let told = |asked| told_protection(&config.advertisement, offered.link_protection(), asked);
        let may_start = if courier.may_start() {
            MayStart::Yes
        } else {
            MayStart::No
        };
        match security.step(may_start) {
            Some(RunStep::Start(keys)) => {
                let facts = network.facts(config, keys, told(ApBssProtection::default()));
                return Owed::command(courier.start(facts));
            }
            Some(RunStep::Notify(notice)) => return Owed::Act(Act::Notify(notice)),
            None => {}
        }
        let timestamp = match *tsf {
            Tsf::Running { link, .. } => link.tsf(now),
            Tsf::Stopped => TsfInstant::EPOCH,
        };
        let announcement = channel_move.announcement();
        let serves = security.serves();
        if serves.is_some() {
            if courier.has_block()
                && !courier.is_out(TxTag::Beacon)
                && let Some(due) = BeaconDue::at(now, tsf, channel_move)
            {
                return network.beacon(config, offered, due, now, courier);
            }
            if *protection != asked && courier.may_protect() {
                *protection = asked;
                return Owed::command(courier.protect(told(asked)));
            }
        }
        // A network that begins or ended has no client.
        if serves.is_none() && security.phase() != Phase::Stopping {
            return Owed::Nothing;
        }
        let facts = ResponseFacts {
            channel: network.channel,
            security: offered.link_protection(),
            elements: offered.advertisement(),
            protection: asked,
        };
        let mut desk = Desk {
            config,
            rate: network.rate,
            now,
            courier,
        };
        for client in Index::every() {
            let ready = desk.courier.ready(client);
            let place = client.slot(places);
            if let Some((address, owes)) = place.owes(now, ready) {
                let step = ClientStep {
                    client,
                    address,
                    facts,
                    group: serves.and_then(|serves| serves.group),
                    owes,
                };
                let owed = step.carry_out(&mut desk, aes);
                if let Owed::NotMade = owed {
                    place.frame_ended(NOT_MADE, now, policy);
                }
                return owed;
            }
        }
        // What is not a client's is one frame of a kind at a time.
        let may_send = |desk: &Desk<'_, T, K, CLIENTS>, tag| {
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
                    desk.disconnect(whose, to, ApPeerDisconnectKind::Deauthentication, reason)
                }
            });
        }
        if may_send(&desk, TxTag::Sae)
            && let Some(said) = exchanges.reply()
        {
            return Owed::frame(desk.sae(&said));
        }
        if may_send(&desk, TxTag::ProbeResponse)
            && let Reply::Owed(to, ()) = core::mem::replace(probe, Reply::None)
        {
            let bss = network.bss(config, offered, announcement);
            let whose = (TxTag::ProbeResponse, FrameTo::Nobodys);
            return Owed::frame(desk.management(whose, |place| {
                bss.write_probe_response(place, to.get(), UNNUMBERED, timestamp)
            }));
        }
        Owed::Nothing
    }
}

/// The end of a frame that was not made, to its client's state: one whose time was over.
const NOT_MADE: FrameEnd = FrameEnd::NotSent(Unsent::Over);

/// What the machine owes, but for a computation, which borrows its exchange.
enum Act<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Bss(BssCommand<BssTicket<T>, T::Block, K, CLIENTS>),
    Client(ClientCommand<ClientTicket<T>, CLIENTS>),
    Query(QueryCommand<QueryTicket<T>, CLIENTS>),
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

    /// The same of a client's.
    fn word(command: Option<ClientCommand<ClientTicket<T>, CLIENTS>>) -> Self {
        command.map_or(Self::Nothing, |command| Self::Act(Act::Client(command)))
    }
}

impl<const CLIENTS: usize> Network<CLIENTS> {
    /// What the engine makes the BSS of, with `keys`.
    fn facts<K: Ieee80211Capabilities>(
        &self,
        config: &ApConfig<K>,
        keys: BssKeys,
        protection: BssProtection,
    ) -> BssFacts<K> {
        BssFacts {
            bss: BssData {
                edca: config.edca,
                protection,
                color: BssColor::ZERO,
                own: unicast(self.rate),
            },
            rule: AccessPointReceive {
                filter: Rules::<K>::BSS,
            },
            keys,
            group_rate: PhyRate::Legacy(self.rate),
        }
    }

    /// The beacon that is `due`, whose TIM the engine writes.
    fn beacon<T: AccessPointTypes, K>(
        &self,
        config: &ApConfig<K>,
        security: ApSecurityPolicy,
        due: BeaconDue<'_>,
        now: Instant,
        courier: &mut Courier<T, K, CLIENTS>,
    ) -> Owed<T, K, CLIENTS> {
        let count = self
            .dtim_period
            .count_at(self.beacon_interval, due.link.tsf(now));
        let (until, switch) = due.went(now, self.beacon_interval);
        let bss = self.bss(config, security, switch);
        let order = FrameOrder {
            class: FrameClass::Beacon(bss.tim(self.dtim_period, count)),
            sealed: FrameProtection::Unprotected,
            plan: broadcast(self.rate),
            until,
        };
        Owed::frame(
            courier.frame((TxTag::Beacon, FrameTo::Nobodys), order, |place| {
                Some(bss.write_beacon(place))
            }),
        )
    }

    /// What the beacon and the probe response say of the network. Their
    /// protection does not follow the members yet.
    fn bss<'a, K>(
        &'a self,
        config: &'a ApConfig<K>,
        security: ApSecurityPolicy,
        switch: Option<ChannelSwitch>,
    ) -> ApBss<'a> {
        ApBss {
            advertisement: &config.advertisement,
            access_point: config.address.get(),
            ssid: &self.ssid,
            channel: self.channel,
            interval: self.beacon_interval,
            security: security.advertisement(),
            protection: ApBssProtection::default(),
            switch,
        }
    }
}

/// What a client owes, and what its action is made with.
struct ClientStep<'a, const CLIENTS: usize> {
    client: Index<CLIENTS>,
    address: IndividualAddress,
    facts: ResponseFacts,
    /// The run's group keys; a network without them builds no Message 3.
    group: Option<GroupKeys<'a>>,
    owes: Owes<'a>,
}

impl<const CLIENTS: usize> ClientStep<'_, CLIENTS> {
    /// The step, handed out.
    fn carry_out<T: AccessPointTypes, K, E: Aes128Engine>(
        self,
        desk: &mut Desk<'_, T, K, CLIENTS>,
        aes: &mut E,
    ) -> Owed<T, K, CLIENTS> {
        let Self {
            client,
            address,
            facts,
            group,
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
                    header: DataHeaderTemplate::to_client(
                        address,
                        desk.config.address,
                        make.facts.qos,
                        make.protection,
                    ),
                    // The access point asks its clients for no agreement.
                    retry: None,
                    ht: match make.facts.format {
                        ClientFormat::NonHt => None,
                        ClientFormat::Ht(ht) => {
                            let ampdu = HtAmpduParameters::from_bytes([ht.ampdu_parameters()]);
                            Some(HtLimits {
                                spacing: ampdu.spacing(),
                                max_length: ampdu.max_ampdu_length(),
                            })
                        }
                    },
                    windows: [None; 8],
                    management: make.management,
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
                let made = desk.eapol(client, address, |place| message.write(place).ok());
                sent(desk, made, sending)
            }
            Owes::Message3(message, sending, last) => {
                let key = match sending.key {
                    Pairwise::Ours => Some(message.pairwise_key()),
                    Pairwise::Given => None,
                };
                let made = group.ok_or(NotMade).and_then(|keys| {
                    desk.eapol(client, address, |place| {
                        write_message3(message, facts.elements, keys, last, place, aes)
                    })
                });
                let made = made.map(|made| match key {
                    Some(key) => {
                        *sending.key = Pairwise::Given;
                        let key = NewKey {
                            peer: address,
                            key,
                            step: CcmpPacketNumberStep::ONE,
                        };
                        made.behind(desk.courier.key(client, key))
                    }
                    None => made,
                });
                sent(desk, made, sending)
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
                joined.went();
                Owed::Act(Act::Notify(ApNotice::Joined { client, address }))
            }
            Owes::SaQuery(OwedSaQuery::Frame(send)) => {
                Owed::frame(desk.sa_query(client, address, send))
            }
            Owes::SaQuery(OwedSaQuery::Question(question)) => {
                let word = QueryWord {
                    transaction: question.transaction,
                    how: SaysHow {
                        plan: unicast(desk.rate),
                        until: question.until,
                    },
                };
                question.went();
                match desk.courier.ask(client, word) {
                    Some(command) => Owed::Act(Act::Query(command)),
                    None => Owed::Nothing,
                }
            }
            Owes::Unlink(end) => {
                end.went();
                Owed::word(desk.courier.unlink(client))
            }
            Owes::Farewell(farewell) => {
                let says = (farewell.kind, farewell.reason, farewell.under);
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
    desk: &Desk<'_, T, K, CLIENTS>,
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
    places: &[Place; CLIENTS],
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
    Door<'_, T, K, CLIENTS, EXCHANGES>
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

    fn receive_probe(&mut self, address: IndividualAddress, ssid: &[u8]) -> ApReceived {
        if !probe::matches_ssid(&self.network.ssid, ssid) {
            return ApReceived::Dropped(ApDrop::NotServed);
        }
        // One response is out at a time, whoever asks: what bounds a flood.
        if *self.probe != Reply::None || self.courier.is_out(TxTag::ProbeResponse) {
            return ApReceived::Dropped(ApDrop::ReplyBusy);
        }
        *self.probe = Reply::Owed(address, ());
        ApReceived::Taken
    }

    fn receive_open_authentication(
        &mut self,
        now: Instant,
        address: IndividualAddress,
        heard: SequenceControl,
    ) -> ApReceived {
        let until = now.saturating_add(self.config.policy.values().association);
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
                // that the client left).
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
    fn receive_sae(
        &mut self,
        now: Instant,
        peer: Peer,
        transaction: AuthenticationTransaction,
        status: StatusCode,
        body: &[u8],
    ) -> ApReceived {
        let Admission::Wpa3 {
            pmksa,
            exchanges,
            tokens,
        } = &mut self.admission
        else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let proven = match exchanges.receive(now, peer.address, transaction, status, body, tokens) {
            SaeReceived::Taken => return ApReceived::Taken,
            SaeReceived::Dropped(drop) => return ApReceived::Dropped(ApDrop::Sae(drop)),
            SaeReceived::Proven(proven) => proven,
        };
        let until = now.saturating_add(self.config.policy.values().association);
        match client_of(self.places, peer.address.get()) {
            Some(client) => client.slot(self.places).proven(until),
            None => {
                let Some(client) =
                    place_for_newcomer(self.places, self.network.limit, Proof::Sae, |client| {
                        self.courier.ready(client)
                    })
                else {
                    proven.no_place();
                    return ApReceived::Taken;
                };
                client.slot(self.places).client = Client::Authenticated(Authenticated {
                    peer,
                    proof: Proof::Sae,
                    response: Answer::Given,
                    until,
                });
            }
        }
        let accepted = proven.admitted();
        pmksa.insert(Pmksa::new(
            accepted.peer,
            accepted.method,
            accepted.pmk,
            accepted.pmkid,
        ));
        ApReceived::Taken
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
            &self.config.advertisement,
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
            // Block Ack is the holder's of the data; the others are never
            // protected.
            Some(
                ApManagementRequest::BlockAck { .. }
                | ApManagementRequest::Probe { .. }
                | ApManagementRequest::OpenAuthentication { .. }
                | ApManagementRequest::SaeAuthentication { .. }
                | ApManagementRequest::Association { .. },
            )
            | None => ApReceived::Dropped(ApDrop::NotServed),
        }
    }

    /// `facts` are the client's, `None` when it shares no legacy rate.
    fn receive_association<R: RandomSource>(
        &mut self,
        now: Instant,
        address: IndividualAddress,
        asked: ApAssociationAsked,
        security: &ApAssociationSecurityObservation<'_>,
        facts: Option<ClientFacts>,
        random: &mut R,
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
            .and_then(|admitted| Ok((facts.ok_or(StatusCode::DENIED_RATES)?, admitted)))
            .map_err(ApAssociationRefusal::Status)
            .and_then(
                |(facts, admitted)| match place.passage(now, policy, random) {
                    Passage::ComesBack(time) => Err(ApAssociationRefusal::ComeBack(time)),
                    Passage::Begins => {
                        Ok((facts, admitted.start(self.config.address, address, random)?))
                    }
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
                place.associate(asked, facts, start, now.saturating_add(policy.association));
                if let Admission::Wpa3 { exchanges, .. } = &mut self.admission {
                    exchanges.associated(address);
                }
                ApReceived::Taken
            }
            // A refused request leaves its client as it is.
            Err(refusal) => self.say(address, Say::AssociationRefused(asked, refusal)),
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
        match client_of(self.places, address.get()).map(|client| client.entry(self.places)) {
            // It was not associated.
            Some(Place {
                client: Client::Authenticated(_),
                ..
            }) => ApReceived::Dropped(ApDrop::State),
            _ => self.departed(address),
        }
    }

    /// A data frame: the EAPOL of a client whose handshake runs.
    fn receive_eapol<E: Aes128Engine>(
        &mut self,
        now: Instant,
        header: &DecodedHeader<'_>,
        integrity: Integrity,
        aes: &mut E,
    ) -> ApReceived {
        let control = header.control();
        if header.receiver() != self.config.address.get()
            || !control.fields().to_ds()
            || control.fields().from_ds()
            || control.more_fragments()
            || header.sequence_control().fragment() != 0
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
        let pmk = match &self.admission {
            // An open network runs no handshake.
            Admission::Open => return ApReceived::Dropped(ApDrop::State),
            Admission::Wpa2(pmk) => pmk,
            Admission::Wpa3 { pmksa, .. } => match pmksa.of(address) {
                Some(shared) => shared.pmk(),
                // As many others as the cache holds proved themselves since.
                None => return ApReceived::Dropped(ApDrop::State),
            },
        };
        let Ok(frame) = OwnedEapolFrame::<
            { oer_protocols_ieee80211_core_security_rsn::DEFAULT_EAPOL_FRAME_CAPACITY },
        >::try_copy(RsnInterface::AccessPoint, header.transmitter(), body) else {
            return ApReceived::Dropped(ApDrop::Handshake);
        };
        match client
            .slot(self.places)
            .on_eapol(pmk, &frame, aes, now, self.config.policy.values())
        {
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

/// Write `message` with the network's `elements` and its group keys into the front of `place`: the
/// message. The last packet number of the GTK is `last`.
fn write_message3<'p, E: Aes128Engine>(
    message: Message3<'_>,
    elements: BssSecurityElements,
    keys: GroupKeys<'_>,
    last: CcmpPacketNumber,
    place: &'p mut [u8],
    aes: &mut E,
) -> Option<&'p mut [u8]> {
    let key_data = RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::build(
        elements.rsne(),
        elements.rsnxe(),
        keys.gtk,
        keys.igtk,
    )
    .ok()?;
    message
        .write(
            &Message3Material {
                key_data: &key_data,
                group_packet_number: last,
            },
            place,
            aes,
        )
        .ok()
}

#[cfg(test)]
mod tests;
