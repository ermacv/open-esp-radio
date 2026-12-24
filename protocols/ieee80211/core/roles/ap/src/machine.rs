//! The access point's control plane as one sans-IO machine.
//!
//! [`AccessPoint`] decides who is a client, in which state and with which
//! keys. It takes received frames, frames' and keys' ends, commands and time
//! as values and gives actions as values; it carries no data, holds no port
//! token and touches no clock. It is built once in its place, with one place
//! a client, and serves any number of runs there.
//!
//! # The loop
//!
//! The owner hands in what came ([`AccessPoint::receive`],
//! [`AccessPoint::frame_ended`], [`AccessPoint::pairwise_key_ended`],
//! [`AccessPoint::group_key_ended`], [`AccessPoint::computed`],
//! [`AccessPoint::woke`], [`AccessPoint::polled`],
//! [`AccessPoint::stranger`], the commands) and then carries out
//! [`AccessPoint::poll_action`] until it answers `None`; it comes back at
//! [`AccessPoint::poll_deadline`] or with the next input.
//!
//! An action that needs an answer at once is an [`ApAsk`]: its `answer`
//! resumes the machine, and an ask let go is asked again. What comes later is
//! an input.
//!
//! # Order
//!
//! Each client's place owes one thing at a time and has at most one frame on
//! its way, so every end names the place alone. The group key is installed
//! before any client is admitted, so Message 3 carries the numbers of one
//! installation; a client's pairwise key goes in before its Message 3 goes
//! out. Nothing here is a queue: a frame is encoded when it is handed out,
//! into the machine's one buffer.

use core::mem::MaybeUninit;

use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{
    OwnedEapolFrame, RsnInterface,
    authenticator::{Message3, Message3Material},
    frames::{RSN_PLAIN_KEY_DATA_CAPACITY, RsnGtk, RsnIgtk, RsnPlainKeyData, RsnTxFrame},
    pmksa::{Pmksa, PmksaCache},
    sae::anti_clogging::SaeTokenKey,
    sae::responder::{
        ResponderAsker, SaeCounts, SaeDrop, SaeLent, SaeReceived, SaeReply, SaeResponder,
    },
};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ap::{
    AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationAsked, ApAssociationRefusal,
    ApAssociationResponse, ApAssociationSecurityObservation, ApDataFrame, ApManagementRequest,
    ApManagementSubtype, ApPeerDisconnectKind, ApProtectedManagementFrame,
    parse_ap_management_request, probe,
    profile::{Advertisement, ApChannel},
    write_ap_peer_disconnect, write_open_authentication_response, write_sae_authentication,
};
use oer_protocols_ieee80211_wire::beacon::{
    AP_BEACON_CAPACITY, ApBeaconNow, ApBss, ApWaiting, DtimPeriod, GroupTraffic,
};
use oer_protocols_ieee80211_wire::bip::IgtkKeyId;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitch;
use oer_protocols_ieee80211_wire::data::{
    DataInterfaceRole, IEEE80211_LEGACY_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN,
    decapsulate_data_frames,
};
use oer_protocols_ieee80211_wire::eapol::{GTK_KDE_LEN, GtkTx, IGTK_KDE_LEN};
use oer_protocols_ieee80211_wire::frame::{DecodedHeader, FrameProtection};
use oer_protocols_ieee80211_wire::management::{
    AssociationId, AuthenticationTransaction, MANAGEMENT_HEADER_LEN, ReasonCodeField,
};
use oer_protocols_ieee80211_wire::phy::DsssPreamble;
use oer_protocols_ieee80211_wire::protection::{
    ApBssProtection, ErpInformation, ErpProtection, HtOperationProtection, HtProtectionMode,
};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, RSNE_CAPACITY, RSNXE_CAPACITY, SaePwe,
};
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TsfInstant};

use crate::beacon::{ChannelMove, CountedBeacon};
use crate::client::protection::{NoUse, OwedSaQuery, Passage, SendRequest, SendSaQuery};
use crate::client::{
    Air, Answer, Authenticated, Authorized, Client, EapolRefused, LastHeard, Owes, Peer, Place,
    Proof, Sending,
};
pub use crate::client::{ApFrameEnd, ApLastHeard, ApLeaveCause, ClientFacts, ClientFormat};
use crate::policy::{ApPolicy, ApPolicyValues};
use crate::profile::{ApClientLimit, ApProfile, ApProfileError, ApSecurity};
use crate::security_policy::ApSecurityPolicy;
use crate::tbtt::{TsfLink, next_tbtt};

mod admission;
mod run;

use admission::{Admission, admit, place_for_newcomer};
use run::{
    GroupKeys, OpenRun, Phase, ProtectedRun, RunNow, Security, Serving, StoppingRun, Wpa3Keys,
};

/// The longest EAPOL frame the access point sends: Message 3 with the
/// longest key data and its wrap.
const EAPOL_CAPACITY: usize = 256;

/// The machine's frame buffer: the longest frame it encodes, without its
/// FCS.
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
        panic!("every frame the access point encodes fits its buffer");
    }
    capacity
};

/// The Key ID of the one group key of a run.
const GROUP_KEY_ID: GroupKeyId = match GroupKeyId::new(1) {
    Some(id) => id,
    None => panic!("1 is a group key's identifier"),
};

/// The longest protected management frame that is opened: a disconnect of 26
/// octets or an SA Query of 28 with 16 of protection, and what a client may
/// add to its disconnect. A longer one is dropped as one that did not verify.
const PROTECTED_CAPACITY: usize = 96;

/// What the access point is, for every run.
#[derive(Clone, Copy, Debug)]
pub struct ApConfig {
    /// Its address, its BSSID.
    pub address: IndividualAddress,
    /// What it advertises of its radio.
    pub advertisement: Advertisement,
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

/// Whether the beacon is on its way, and what follows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BeaconAir {
    Quiet,
    /// Whether the group's frames go behind it.
    Out(BufferedTraffic),
}

/// Whether the group's frames go after the beacon that announced them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GroupWindow {
    Shut,
    Owed,
}

/// A frame to an address that no client's place answers: one at a time, a
/// newer one is dropped and its sender asks again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply<T> {
    None,
    Owed(IndividualAddress, T),
    Out,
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
/// `EXCHANGES` is the composition's: how many stations of a WPA3 network may
/// prove their password at once. `CLIENTS` is the composition's too, at most the pairwise keys its chip has
/// for an access point: the layout of its port refuses more. A zero does not
/// build:
///
/// ```compile_fail,E0080
/// # use core::mem::MaybeUninit;
/// # use oer_protocols_ieee80211_core_roles_ap::machine::{AccessPoint, ApConfig};
/// fn none(place: &mut MaybeUninit<AccessPoint<0, 1>>, config: ApConfig) {
///     let _access_point = AccessPoint::build(place, config);
/// }
/// # let _built: fn(&mut MaybeUninit<AccessPoint<0, 1>>, ApConfig) = none;
/// ```
pub struct AccessPoint<const CLIENTS: usize, const EXCHANGES: usize> {
    config: ApConfig,
    life: Life<CLIENTS>,
    tsf: Tsf,
    channel_move: ChannelMove,
    beacon_air: BeaconAir,
    group_window: GroupWindow,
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
    /// Whether a frame of the exchanges is on its way: one at a time.
    sae_air: Air,
    /// The numbers of the frames the machine numbers itself.
    sequence: SequenceCounter,
    /// Where each frame is encoded, and lent to the action that carries it.
    frame: [u8; AP_FRAME_CAPACITY],
}

/// Whose frame ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApTxTag<const CLIENTS: usize> {
    Beacon,
    ProbeResponse,
    /// A frame to an address without a client's place.
    Reply,
    /// A frame of an SAE exchange.
    Sae,
    Client(Index<CLIENTS>),
}

/// Who numbers a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApFrameNumber {
    /// The machine did: its Sequence Number is in it.
    Written,
    /// The holder of the client's link, as it submits it: the machine wrote
    /// zero. A protected one has room for its CCMP header after the MAC
    /// header, zeros too, which the holder fills with the next packet number
    /// of the client's pairwise key; the port encrypts what follows it and
    /// appends the MIC.
    Link(FrameProtection),
}

/// What a frame is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApFrameClass {
    /// The beacon, of use until the next one is due.
    Beacon {
        until: Instant,
    },
    ProbeResponse,
    /// Authentication, Association and their ends.
    Management,
    /// A message of a client's handshake.
    Eapol,
}

/// One MPDU to transmit, in the clear: [`ApFrameNumber`] says which one its
/// link protects.
#[derive(Debug)]
#[must_use = "submit the frame; its end comes back with its tag"]
pub struct ApTransmit<'a, const CLIENTS: usize> {
    pub tag: ApTxTag<CLIENTS>,
    pub receiver: Eui48,
    pub class: ApFrameClass,
    pub number: ApFrameNumber,
    /// The frame in the machine's buffer, from its header on.
    pub bytes: &'a mut [u8],
}

/// What the machine tells of a client's link to the holder of its data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApLink {
    /// Make it, held: it passes EAPOL and no data.
    Make {
        address: IndividualAddress,
        protection: LinkProtection,
        facts: ClientFacts,
    },
    /// Let its data go: the client is authorized. While it sleeps the holder keeps its data,
    /// as it hears of it itself.
    Carry,
    /// End it: what waits for the client is lost.
    End,
}

/// What the application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApNotice<const CLIENTS: usize> {
    /// The network is up.
    Started,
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

/// One action to carry out at once.
#[must_use = "carry out the action"]
pub enum ApAction<'a, const CLIENTS: usize> {
    /// [`AccessPoint::frame_ended`] follows.
    Transmit(ApTransmit<'a, CLIENTS>),
    /// No end follows.
    Link {
        client: Index<CLIENTS>,
        link: ApLink,
    },
    /// Write a client's pairwise key:
    /// [`AccessPoint::pairwise_key_ended`] follows.
    InstallPairwiseKey {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        key: Ccmp128Key,
    },
    /// Remove it: [`AccessPoint::pairwise_key_ended`] follows.
    RemovePairwiseKey { client: Index<CLIENTS> },
    /// Write the group key, whose packet numbers begin anew:
    /// [`AccessPoint::group_key_ended`] follows.
    InstallGroupKey { key_id: GroupKeyId, key: Ccmp128Key },
    /// Remove it: [`AccessPoint::group_key_ended`] follows.
    RemoveGroupKey,
    /// A DTIM beacon that announced group traffic went: what the group held
    /// may go now. No end follows.
    GroupAfterBeacon,
    /// Start an operation of an SAE exchange on the curve engine:
    /// [`AccessPoint::computed`] follows. It is the last thing the machine
    /// asks for, so that what goes out does not wait for it.
    Compute(Operation<'a, ResponderAsker>),
    /// Tell the application.
    Notify(ApNotice<CLIENTS>),
}

/// What the machine does next.
#[must_use = "carry out the step"]
pub enum ApStep<'a, const CLIENTS: usize> {
    Act(ApAction<'a, CLIENTS>),
    /// Answer it now; what follows is in the answer.
    Ask(ApAsk<'a, CLIENTS>),
}

/// A question to the holder of the data and the keys, answered at once.
#[must_use = "answer the machine"]
pub enum ApAsk<'a, const CLIENTS: usize> {
    /// For whom does an MSDU wait? A beacon is due.
    Waiting(AskWaiting<'a, CLIENTS>),
    /// The last packet number the group key handed out: a Message 3 goes.
    GroupNumber(AskGroupNumber<'a, CLIENTS>),
    /// When was a client last heard? Its inactivity is up, or it answered no SA Query.
    LastHeard(AskLastHeard<'a, CLIENTS>),
    /// Does a client sleep? A frame of the machine's own goes to it.
    Sleeps(AskSleeps<'a, CLIENTS>),
}

/// See [`ApAsk::Waiting`].
pub struct AskWaiting<'a, const CLIENTS: usize> {
    desk: Desk<'a>,
    network: &'a Network<CLIENTS>,
    security: ApSecurityPolicy,
    places: &'a [Place; CLIENTS],
    due: BeaconDue<'a>,
    now: Instant,
}

/// See [`ApAsk::GroupNumber`].
pub struct AskGroupNumber<'a, const CLIENTS: usize> {
    desk: Desk<'a>,
    client: Index<CLIENTS>,
    address: IndividualAddress,
    message: Message3<'a>,
    sending: Sending<'a>,
    /// The run's group keys; a network without them builds no Message 3.
    group_keys: Option<GroupKeys<'a>>,
    elements: BssSecurityElements,
    policy: &'a ApPolicyValues,
    now: Instant,
}

/// See [`ApAsk::LastHeard`].
pub struct AskLastHeard<'a, const CLIENTS: usize> {
    client: Index<CLIENTS>,
    asked: LastHeard<'a>,
    policy: &'a ApPolicyValues,
    now: Instant,
}

/// See [`ApAsk::Sleeps`].
pub struct AskSleeps<'a, const CLIENTS: usize> {
    desk: Desk<'a>,
    client: Index<CLIENTS>,
    address: IndividualAddress,
    request: SendRequest<'a>,
}

/// What became of a received frame: its caller's to count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApReceived {
    /// It changed the machine, or a response to it is owed.
    Taken,
    Dropped(ApDrop),
}

/// Who answers a client's PS-Poll.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApPolled {
    /// A frame of the machine's waited for it and goes at the next poll of
    /// the machine, before an MSDU.
    Machine,
    /// The holder of the client's data.
    Holder,
    /// Nobody: it named another identifier than its own.
    NotIts,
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
}

/// The network does not run, or stops already.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApNotServing;

/// What a frame is beside its octets.
#[derive(Clone, Copy)]
struct Heading<const CLIENTS: usize> {
    tag: ApTxTag<CLIENTS>,
    receiver: Eui48,
    class: ApFrameClass,
    number: ApFrameNumber,
}

/// What a frame is made with: the access point's own part of it and the
/// place it is written. A view of a client borrows the client's place, so
/// this is what is left to the encoder.
struct Desk<'a> {
    config: &'a ApConfig,
    sequence: &'a mut SequenceCounter,
    frame: &'a mut [u8; AP_FRAME_CAPACITY],
}

impl<'a> Desk<'a> {
    const fn access_point(&self) -> Eui48 {
        self.config.address.get()
    }

    /// The frame of `heading`, `length` octets of the buffer.
    fn hand_out<const CLIENTS: usize>(
        self,
        heading: Heading<CLIENTS>,
        length: Length<AP_FRAME_CAPACITY>,
    ) -> ApAction<'a, CLIENTS> {
        let Heading {
            tag,
            receiver,
            class,
            number,
        } = heading;
        ApAction::Transmit(ApTransmit {
            tag,
            receiver,
            class,
            number,
            bytes: length.prefix_mut(self.frame),
        })
    }

    /// A management frame the machine numbers, `to` and with `tag`.
    fn management<const CLIENTS: usize>(
        self,
        tag: ApTxTag<CLIENTS>,
        to: IndividualAddress,
        length: Length<AP_FRAME_CAPACITY>,
    ) -> ApAction<'a, CLIENTS> {
        self.hand_out(
            Heading {
                tag,
                receiver: to.get(),
                class: ApFrameClass::Management,
                number: ApFrameNumber::Written,
            },
            length,
        )
    }

    fn authentication<const CLIENTS: usize>(
        self,
        tag: ApTxTag<CLIENTS>,
        to: IndividualAddress,
        status: StatusCode,
    ) -> ApAction<'a, CLIENTS> {
        let sequence = self.sequence.take();
        let length = write_open_authentication_response(
            self.frame,
            self.access_point(),
            to.get(),
            status,
            sequence,
        );
        self.management(tag, to, length)
    }

    fn disconnect<const CLIENTS: usize>(
        self,
        tag: ApTxTag<CLIENTS>,
        to: IndividualAddress,
        kind: ApPeerDisconnectKind,
        reason: ReasonCode,
    ) -> ApAction<'a, CLIENTS> {
        let sequence = self.sequence.take();
        let length = write_ap_peer_disconnect(
            self.frame,
            self.access_point(),
            to.get(),
            kind,
            reason,
            sequence,
        );
        self.management(tag, to, length)
    }

    /// A frame of an SAE exchange.
    fn sae<const CLIENTS: usize>(self, reply: &SaeReply) -> ApAction<'a, CLIENTS> {
        let sequence = self.sequence.take();
        let length = write_sae_authentication(
            self.frame,
            self.access_point(),
            reply.peer.get(),
            reply.transaction,
            reply.status,
            reply.body.bounded(),
            sequence,
        );
        self.management(ApTxTag::Sae, reply.peer, length)
    }

    /// A management frame under the client's pairwise key, numbered by its
    /// link.
    fn protected<const CLIENTS: usize, const B: usize>(
        self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        subtype: ApManagementSubtype,
        body: &[u8; B],
    ) -> ApAction<'a, CLIENTS> {
        let length = ApProtectedManagementFrame {
            subtype,
            access_point: self.access_point(),
            peer: to.get(),
            sequence_number: SequenceNumber::ZERO,
            ccmp_header: [0; CCMP_HEADER_LEN],
            body,
        }
        .encode(self.frame);
        self.hand_out(
            Heading {
                tag: ApTxTag::Client(client),
                receiver: to.get(),
                class: ApFrameClass::Management,
                number: ApFrameNumber::Link(FrameProtection::Protected),
            },
            length,
        )
    }

    /// An SA Query frame, which went with this.
    fn sa_query<const CLIENTS: usize>(
        self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        send: SendSaQuery<'_>,
    ) -> ApAction<'a, CLIENTS> {
        let body = send.query.encode();
        send.went();
        self.protected(client, to, ApManagementSubtype::Action, &body)
    }

    /// `message` as an unprotected data frame, numbered by its link.
    fn eapol<const CLIENTS: usize>(
        self,
        client: Index<CLIENTS>,
        to: IndividualAddress,
        message: &RsnTxFrame<EAPOL_CAPACITY>,
    ) -> ApAction<'a, CLIENTS> {
        let length = ApDataFrame {
            access_point: self.access_point(),
            destination: to.get(),
            sequence_number: SequenceNumber::ZERO,
            ether_type: EtherType::EAPOL,
            payload: message.bounded(),
        }
        .encode(self.frame);
        self.hand_out(
            Heading {
                tag: ApTxTag::Client(client),
                receiver: to.get(),
                class: ApFrameClass::Eapol,
                number: ApFrameNumber::Link(FrameProtection::Unprotected),
            },
            length,
        )
    }
}

/// The beacon that is due: the views of what its hand-out moves.
struct BeaconDue<'a> {
    link: TsfLink,
    tsf: &'a mut Tsf,
    due: TsfInstant,
    counted: CountedBeacon<'a>,
    air: &'a mut BeaconAir,
}

impl<'a> BeaconDue<'a> {
    /// The beacon, when one is due at `now`.
    fn at(
        now: Instant,
        tsf: &'a mut Tsf,
        channel_move: &'a mut ChannelMove,
        air: &'a mut BeaconAir,
    ) -> Option<Self> {
        match (*tsf, *air) {
            (Tsf::Running { link, next: due }, BeaconAir::Quiet) if link.owner(due) <= now => {
                Some(Self {
                    link,
                    tsf,
                    due,
                    counted: channel_move.beacon()?,
                    air,
                })
            }
            (Tsf::Running { .. } | Tsf::Stopped, BeaconAir::Quiet | BeaconAir::Out(_)) => None,
        }
    }

    /// It is handed out at `now`, and `group` says whether the group's frames go behind it:
    /// until when it is of use, and the channel switch it carries.
    fn went(
        self,
        now: Instant,
        interval: BeaconInterval,
        group: BufferedTraffic,
    ) -> (Instant, Option<ChannelSwitch>) {
        *self.air = BeaconAir::Out(group);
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

/// Whether anything is left in the places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Places {
    /// Every one is free with nothing on its way.
    Vacant,
    Taken,
}

/// What one walk over the places finds of the present members.
#[derive(Clone, Copy)]
struct Members {
    places: Places,
    erp: ErpInformation,
    narrowest: Narrowest,
    non_greenfield_present: bool,
}

impl Members {
    const NOBODY: Self = Self {
        places: Places::Vacant,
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
        if !place.vacant() {
            self.places = Places::Taken;
        }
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

/// What an association's response says of the BSS.
struct ResponseFacts {
    channel: ApChannel,
    security: LinkProtection,
    elements: BssSecurityElements,
    protection: ApBssProtection,
}

impl ResponseFacts {
    /// The response `answer` to `to`, written on `desk`.
    fn write(
        &self,
        desk: &mut Desk<'_>,
        to: IndividualAddress,
        asked: ApAssociationAsked,
        answer: ApAssociationAnswer,
        sequence: SequenceNumber,
        format: ClientFormat,
    ) -> Length<AP_FRAME_CAPACITY> {
        ApAssociationResponse {
            advertisement: &desk.config.advertisement,
            access_point: desk.access_point(),
            peer: to.get(),
            asked,
            answer,
            sequence,
            channel: self.channel.get(),
            peer_ht: match format {
                ClientFormat::NonHt => None,
                ClientFormat::Ht(ht) => Some(ht),
            },
            security: self.security,
            elements: self.elements,
            protection: self.protection,
        }
        .write(desk.frame)
    }
}

/// What a received frame of a serving network may change.
struct Door<'m, const CLIENTS: usize, const EXCHANGES: usize> {
    config: &'m ApConfig,
    network: &'m Network<CLIENTS>,
    admission: Admission<'m, EXCHANGES>,
    places: &'m mut [Place; CLIENTS],
    reply: &'m mut Reply<Say>,
    probe: &'m mut Reply<()>,
}

impl<const CLIENTS: usize, const EXCHANGES: usize> AccessPoint<CLIENTS, EXCHANGES> {
    const PLACES: () = {
        if CLIENTS == 0 || CLIENTS > 1 << 8 {
            panic!("an access point has one to 256 clients' places");
        }
    };

    /// Build the access point in `place`, where it stays: idle, without a
    /// network. A handle let go drops nothing: the secrets are erased when
    /// the machine is taken out by [`Occupied::vacate`] and dropped, and those
    /// of a run at its end ([`Self::finish`]).
    pub fn build(place: &mut MaybeUninit<Self>, config: ApConfig) -> Occupied<'_, Self> {
        const { Self::PLACES };
        Occupied::fill(
            place,
            Self {
                config,
                life: Life::Bare,
                tsf: Tsf::Stopped,
                channel_move: ChannelMove::Staying,
                beacon_air: BeaconAir::Quiet,
                group_window: GroupWindow::Shut,
                places: [const { Place::new() }; CLIENTS],
                reply: Reply::None,
                probe: Reply::None,
                exchanges: SaeResponder::new(config.address, config.policy.values().sae),
                pmksa: PmksaCache::new(),
                sae_air: Air::Quiet,
                sequence: SequenceCounter::new(SequenceNumber::ZERO),
                frame: [0; AP_FRAME_CAPACITY],
            },
        )
    }

    /// The access point's address, its BSSID.
    pub const fn address(&self) -> IndividualAddress {
        self.config.address
    }

    /// The clients that are authorized, with their addresses.
    pub fn authorized(&self) -> impl Iterator<Item = (Index<CLIENTS>, IndividualAddress)> + '_ {
        Index::every()
            .into_iter()
            .filter_map(|client| match &client.entry(&self.places).client {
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
        self.life = Life::Given(
            Network {
                ssid: profile.ssid,
                channel,
                beacon_interval: profile.beacon_interval,
                dtim_period: profile.dtim_period,
                limit: profile.limit,
            },
            match &profile.security {
                ApSecurity::Open => Security::Open(OpenRun::Idle),
                ApSecurity::Wpa2Personal { pmk } => Security::Wpa2 {
                    pmk: pmk.duplicate(),
                    run: ProtectedRun::Idle,
                },
                ApSecurity::Wpa3Personal { credential } => Security::Wpa3 {
                    credential: credential.duplicate(),
                    run: ProtectedRun::Idle,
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
        match security {
            Security::Open(run @ OpenRun::Idle) => *run = OpenRun::Opening,
            Security::Open(_) => return Err(ApStartRefused::Serving),
            Security::Wpa2 { run, .. } => {
                run.start(|| RsnGtk::draw(GROUP_KEY_ID, GtkTx::TransmitAndReceive, random))?;
            }
            Security::Wpa3 { run, .. } => run.start(|| {
                Ok(Wpa3Keys {
                    gtk: RsnGtk::draw(GROUP_KEY_ID, GtkTx::TransmitAndReceive, random)?,
                    igtk: RsnIgtk::draw(IgtkKeyId::Four, random)?,
                    tokens: SaeTokenKey::draw(random)?,
                })
            })?,
        }
        self.group_window = GroupWindow::Shut;
        Ok(())
    }

    /// Stop the network: nobody is admitted from now, every client leaves by
    /// its frames, then the keys come off. An operation of the curve engine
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
        match security {
            Security::Open(run @ (OpenRun::Opening | OpenRun::Serving)) => *run = OpenRun::Stopping,
            Security::Wpa2 { run, .. } => run.stop()?,
            Security::Wpa3 { run, .. } => run.stop()?,
            Security::Open(OpenRun::Idle | OpenRun::Stopping | OpenRun::Ended) => {
                return Err(ApNotServing);
            }
        }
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
    /// end of the run's keys and links: no end of theirs comes, and nothing
    /// is owed to them. Every secret of the run is erased; the network stays
    /// for the next [`Self::start`]. [`ApNotice::Stopped`] is still owed. A
    /// frame on its way is the port's until its end, across the next start,
    /// and keeps its place from another client. An operation on its way is the
    /// curve engine's, not the port's: it is not waited for, and keeps its
    /// exchange's place until [`Self::computed`].
    pub fn finish(&mut self) {
        if self.phase() == Phase::Idle {
            return;
        }
        match &mut self.life {
            Life::Bare => {}
            Life::Given(_, Security::Open(run)) => *run = OpenRun::Ended,
            Life::Given(_, Security::Wpa2 { run, .. }) => *run = ProtectedRun::Ended,
            Life::Given(_, Security::Wpa3 { run, .. }) => *run = ProtectedRun::Ended,
        }
        self.tsf = Tsf::Stopped;
        self.close();
        if self.beacon_air != BeaconAir::Quiet {
            self.beacon_air = BeaconAir::Out(BufferedTraffic::Clear);
        }
        self.group_window = GroupWindow::Shut;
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
    pub fn frame_ended(&mut self, tag: ApTxTag<CLIENTS>, end: ApFrameEnd, now: Instant) {
        match tag {
            ApTxTag::Beacon => {
                if self.beacon_air == BeaconAir::Out(BufferedTraffic::Buffered)
                    && end != ApFrameEnd::NotSent
                {
                    self.group_window = GroupWindow::Owed;
                }
                self.beacon_air = BeaconAir::Quiet;
            }
            ApTxTag::ProbeResponse => self.probe = Reply::None,
            ApTxTag::Reply => self.reply = Reply::None,
            ApTxTag::Sae => self.sae_air = Air::Quiet,
            ApTxTag::Client(client) => {
                client
                    .slot(&mut self.places)
                    .frame_ended(end, now, self.config.policy.values());
            }
        }
    }

    /// The write or the removal of `client`'s pairwise key ended.
    pub fn pairwise_key_ended(&mut self, client: Index<CLIENTS>) {
        client.slot(&mut self.places).key_ended();
    }

    /// The write or the removal of the group key ended.
    pub fn group_key_ended(&mut self) {
        match &mut self.life {
            Life::Bare | Life::Given(_, Security::Open(_)) => {}
            Life::Given(_, Security::Wpa2 { run, .. }) => run.key_ended(),
            Life::Given(_, Security::Wpa3 { run, .. }) => run.key_ended(),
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

    /// `client` asked for one frame by a PS-Poll, as the station of
    /// `association`.
    pub fn polled(&mut self, client: Index<CLIENTS>, association: AssociationId) -> ApPolled {
        // SOURCE(esp32s31): pinned `libnet80211.a[ieee80211_hostap.o]::hostap_recv_ctl`
        // +0x6e..+0xc6: a poll by another identifier is ignored.
        if association != AssociationId::of_place(client.to_u8()) {
            return ApPolled::NotIts;
        }
        match client.slot(&mut self.places).polled() {
            BufferedTraffic::Buffered => ApPolled::Machine,
            BufferedTraffic::Clear => ApPolled::Holder,
        }
    }

    /// `client` slept and listens again: a frame of the machine's that waited for it goes.
    /// That a client fell asleep is not told: whether it sleeps is asked as a frame goes
    /// ([`ApAsk::Sleeps`]).
    pub fn woke(&mut self, client: Index<CLIENTS>) {
        client.slot(&mut self.places).woke();
    }

    /// What a received frame may change, while the network serves.
    const fn door(&mut self) -> Option<Door<'_, CLIENTS, EXCHANGES>> {
        let Life::Given(network, security) = &self.life else {
            return None;
        };
        let Some(admission) = security.admission(&mut self.exchanges, &mut self.pmksa) else {
            return None;
        };
        Some(Door {
            config: &self.config,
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
            return door.receive_protected(&header, lent.aes);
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

    /// When the machine next needs [`Self::poll_action`] without an input.
    /// What it owes now is not a deadline: poll it first.
    pub fn poll_deadline(&self) -> Option<Instant> {
        let beacon = match (self.phase(), self.tsf, self.beacon_air, self.channel_move) {
            (
                Phase::Serving,
                Tsf::Running { link, next },
                BeaconAir::Quiet,
                ChannelMove::Staying | ChannelMove::Counting(..),
            ) => Some(link.owner(next)),
            _ => None,
        };
        self.places
            .iter()
            .filter_map(Place::deadline)
            .chain(beacon)
            .chain(self.exchanges.deadline())
            .min()
    }

    /// The next step at `now`, or `None` until an input or
    /// [`Self::poll_deadline`].
    ///
    /// The machine never owes for ever: each step it hands out moves what
    /// owed it to a state that waits.
    #[must_use = "carry out the step before waiting"]
    pub fn poll_action(&mut self, now: Instant) -> Option<ApStep<'_, CLIENTS>> {
        let Self {
            config,
            life,
            tsf,
            channel_move,
            beacon_air,
            group_window,
            places,
            reply,
            probe,
            exchanges,
            pmksa: _,
            sae_air,
            sequence,
            frame,
        } = self;
        let config = &*config;
        let Life::Given(network, security) = life else {
            return None;
        };
        let network = &*network;
        let offered = security.policy();
        let policy = config.policy.values();
        // One walk: time and the finished steps first, so that what is
        // handed out says what holds now.
        let mut members = Members::NOBODY;
        for place in places.iter_mut() {
            place.settle(now, policy);
            members.count(place);
        }
        exchanges.settle(now);
        let mut desk = Desk {
            config,
            sequence,
            frame,
        };
        let quiet = *beacon_air == BeaconAir::Quiet
            && *sae_air == Air::Quiet
            && matches!((&*reply, &*probe), (Reply::None, Reply::None))
            && !exchanges.computing();
        let timestamp = match *tsf {
            Tsf::Running { link, .. } => link.tsf(now),
            Tsf::Stopped => TsfInstant::EPOCH,
        };
        let announcement = channel_move.announcement();
        let (serving, stopping) = match security.now() {
            RunNow::Act(action) => return Some(ApStep::Act(action)),
            RunNow::Rest => return None,
            RunNow::Serving(serving) => {
                if let Some(due) = BeaconDue::at(now, tsf, channel_move, beacon_air) {
                    return Some(ApStep::Ask(ApAsk::Waiting(AskWaiting {
                        desk,
                        network,
                        security: offered,
                        places,
                        due,
                        now,
                    })));
                }
                if *group_window == GroupWindow::Owed {
                    *group_window = GroupWindow::Shut;
                    return Some(ApStep::Act(ApAction::GroupAfterBeacon));
                }
                (Some(serving), None)
            }
            RunNow::Stopping(stopping) => (None, Some(stopping)),
        };
        let facts = ResponseFacts {
            channel: network.channel,
            security: offered.link_protection(),
            elements: offered.advertisement(),
            protection: members.protection(network.channel.get().width()),
        };
        let (group_keys, credential) = match serving {
            None | Some(Serving::Open) => (None, None),
            Some(Serving::Wpa2(keys)) => (Some(keys), None),
            Some(Serving::Wpa3(keys, credential)) => (Some(keys), Some(credential)),
        };
        let owed = Index::every()
            .into_iter()
            .zip(places.iter_mut())
            .find_map(|(client, place)| Some((client, place.owes(now)?)));
        if let Some((client, (address, owes))) = owed {
            return Some(client_step(ClientStep {
                desk,
                client,
                address,
                facts,
                group_keys,
                now,
                owes,
            }));
        }
        if let Reply::Owed(to, what) = *reply {
            *reply = Reply::Out;
            let tag = ApTxTag::Reply;
            return Some(ApStep::Act(match what {
                Say::Authentication(status) => desk.authentication(tag, to, status),
                Say::AssociationRefused(asked, refusal) => {
                    let sequence = desk.sequence.take();
                    let length = facts.write(
                        &mut desk,
                        to,
                        asked,
                        ApAssociationAnswer::Refused(refusal),
                        sequence,
                        ClientFormat::NonHt,
                    );
                    desk.management(tag, to, length)
                }
                Say::Deauthentication(reason) => {
                    desk.disconnect(tag, to, ApPeerDisconnectKind::Deauthentication, reason)
                }
            }));
        }
        if *sae_air == Air::Quiet
            && let Some(said) = exchanges.reply()
        {
            *sae_air = Air::Busy;
            return Some(ApStep::Act(desk.sae(&said)));
        }
        if let Reply::Owed(to, ()) = *probe {
            *probe = Reply::Out;
            let number = desk.sequence.take();
            let length = network
                .bss(desk.config, offered, announcement)
                .write_probe_response(desk.frame, to.get(), number, timestamp);
            return Some(ApStep::Act(desk.hand_out(
                Heading {
                    tag: ApTxTag::ProbeResponse,
                    receiver: to.get(),
                    class: ApFrameClass::ProbeResponse,
                    number: ApFrameNumber::Written,
                },
                length,
            )));
        }
        if let Some(credential) = credential {
            return exchanges
                .operation(credential)
                .map(|operation| ApStep::Act(ApAction::Compute(operation)));
        }
        stopping
            .filter(|_| members.places == Places::Vacant && quiet)
            .and_then(StoppingRun::cleared)
            .map(ApStep::Act)
    }
}

impl<const CLIENTS: usize> Network<CLIENTS> {
    /// What the beacon and the probe response say of the network. Their
    /// protection does not follow the members yet.
    fn bss<'a>(
        &'a self,
        config: &'a ApConfig,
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
    desk: Desk<'a>,
    client: Index<CLIENTS>,
    address: IndividualAddress,
    facts: ResponseFacts,
    group_keys: Option<GroupKeys<'a>>,
    now: Instant,
    owes: Owes<'a>,
}

/// The step a client owes, handed out.
fn client_step<const CLIENTS: usize>(step: ClientStep<'_, CLIENTS>) -> ApStep<'_, CLIENTS> {
    let ClientStep {
        mut desk,
        client,
        address,
        facts,
        group_keys,
        now,
        owes,
    } = step;
    let policy = desk.config.policy.values();
    let tag = ApTxTag::Client(client);
    ApStep::Act(match owes {
        Owes::AuthenticationResponse(response) => {
            response.went();
            desk.authentication(tag, address, StatusCode::SUCCESS)
        }
        Owes::Link(make) => {
            let link = ApLink::Make {
                address,
                protection: make.protection,
                facts: make.facts,
            };
            make.went();
            ApAction::Link { client, link }
        }
        Owes::AssociationResponse(response) => {
            let length = facts.write(
                &mut desk,
                address,
                response.asked,
                ApAssociationAnswer::Accepted(AssociationId::of_place(client.to_u8())),
                SequenceNumber::ZERO,
                response.format,
            );
            response.went();
            desk.hand_out(
                Heading {
                    tag,
                    receiver: address.get(),
                    class: ApFrameClass::Management,
                    number: ApFrameNumber::Link(FrameProtection::Unprotected),
                },
                length,
            )
        }
        Owes::InstallKey(install) => ApAction::InstallPairwiseKey {
            client,
            address,
            key: install.went(),
        },
        Owes::Message1(message, sending) => {
            sending.went();
            desk.eapol(client, address, &message.build())
        }
        Owes::Message3(message, sending) => {
            return ApStep::Ask(ApAsk::GroupNumber(AskGroupNumber {
                desk,
                client,
                address,
                message,
                sending,
                group_keys,
                elements: facts.elements,
                policy,
                now,
            }));
        }
        Owes::Carry(carry) => {
            carry.went();
            ApAction::Link {
                client,
                link: ApLink::Carry,
            }
        }
        Owes::Joined(joined) => {
            joined.went();
            ApAction::Notify(ApNotice::Joined { client, address })
        }
        Owes::SaQuery(OwedSaQuery::Goes(send)) => desk.sa_query(client, address, send),
        Owes::SaQuery(OwedSaQuery::ToAListener(request)) => {
            return ApStep::Ask(ApAsk::Sleeps(AskSleeps {
                desk,
                client,
                address,
                request,
            }));
        }
        Owes::LastHeard(asked) => {
            return ApStep::Ask(ApAsk::LastHeard(AskLastHeard {
                client,
                asked,
                policy,
                now,
            }));
        }
        Owes::EndLink(end) => {
            end.went();
            ApAction::Link {
                client,
                link: ApLink::End,
            }
        }
        Owes::Farewell(farewell) => {
            let (kind, reason) = (farewell.kind, farewell.reason);
            let protection = farewell.protection;
            farewell.went();
            match protection {
                FrameProtection::Unprotected => desk.disconnect(tag, address, kind, reason),
                FrameProtection::Protected => desk.protected(
                    client,
                    address,
                    match kind {
                        ApPeerDisconnectKind::Disassociation => ApManagementSubtype::Disassociation,
                        ApPeerDisconnectKind::Deauthentication => {
                            ApManagementSubtype::Deauthentication
                        }
                    },
                    &ReasonCodeField::of(reason).to_bytes(),
                ),
            }
        }
        Owes::RemoveKey(remove) => {
            remove.went();
            ApAction::RemovePairwiseKey { client }
        }
        Owes::Left(left) => ApAction::Notify(ApNotice::Left {
            client,
            address,
            cause: left.went(),
        }),
    })
}

/// The place of the client `address`.
fn client_of<const CLIENTS: usize>(
    places: &[Place; CLIENTS],
    address: Eui48,
) -> Option<Index<CLIENTS>> {
    Index::every().into_iter().find(|client| {
        client
            .entry(places)
            .client
            .peer()
            .is_some_and(|peer| peer.address.get() == address)
    })
}

impl<const CLIENTS: usize, const EXCHANGES: usize> Door<'_, CLIENTS, EXCHANGES> {
    fn say(&mut self, to: IndividualAddress, what: Say) -> ApReceived {
        if *self.reply != Reply::None {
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
        if *self.probe != Reply::None {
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
        let Some(client) = place_for_newcomer(self.places, self.network.limit, Proof::Open) else {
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
                let Some(client) = place_for_newcomer(self.places, self.network.limit, Proof::Sae)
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
            .is_some_and(|client| client.slot(self.places).client.receiver().is_some())
    }

    /// A management frame that says it is protected: opened under the key of
    /// its sender, or nothing. Whatever the port says of its integrity, it
    /// has no key for these frames. SOURCE(esp32s31): pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_recv_mgmt` +0x1366 (the
    /// vendor opens them in software, by `ieee80211_ccmp_decrypt`).
    fn receive_protected<E: Aes128Engine>(
        &mut self,
        header: &DecodedHeader<'_>,
        aes: &mut E,
    ) -> ApReceived {
        let unverified = ApReceived::Dropped(ApDrop::Unverified);
        let Some(client) = client_of(self.places, header.transmitter()) else {
            return unverified;
        };
        let place = client.slot(self.places);
        let Some(receiver) = place.client.receiver() else {
            return unverified;
        };
        let frame = header.frame();
        let mut opened = [0; PROTECTED_CAPACITY];
        let Some(opened) = opened.get_mut(..frame.len()) else {
            return unverified;
        };
        oer_portable_values_bounded::copy(opened, frame);
        let Ok(body) = receiver.open(aes, opened) else {
            return unverified;
        };
        // The clear frame: its headers and what followed them, no MIC.
        let length = (MANAGEMENT_HEADER_LEN + CCMP_HEADER_LEN).saturating_add(body.len());
        place.heard_protected();
        let request = opened.get(..length).and_then(|frame| {
            parse_ap_management_request(
                &self.config.advertisement,
                frame,
                self.config.address.get(),
            )
        });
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
    let frame = header.frame();
    let body = header.body().len();
    let offset = frame
        .len()
        .checked_sub(body)?
        .checked_add(if header.control().protected() {
            CCMP_HEADER_LEN
        } else {
            0
        })?;
    let length = frame.len().checked_sub(offset)?;
    decapsulate_data_frames(DataInterfaceRole::AccessPoint, frame, offset, length)
        .ok()?
        .next()?
        .ok()
        .filter(|msdu| msdu.ether_type == EtherType::EAPOL)
        .map(|msdu| msdu.payload)
}

impl<'a, const CLIENTS: usize> AskWaiting<'a, CLIENTS> {
    /// `clients` says of each whether it sleeps and whether an MSDU waits for it, `group`
    /// what of the group's has not gone: the beacon that says so.
    pub fn answer(
        self,
        clients: impl Fn(Index<CLIENTS>) -> (StaPowerManagement, BufferedTraffic),
        group: GroupTraffic,
    ) -> ApAction<'a, CLIENTS> {
        let Self {
            desk,
            network,
            security,
            places,
            due,
            now,
        } = self;
        let mut waiting = ApWaiting::NONE;
        for client in Index::every() {
            if let Client::Authorized(authorized) = &client.entry(places).client
                && let (StaPowerManagement::PowerSave, data) = clients(client)
                && (data == BufferedTraffic::Buffered
                    || authorized.waiting() == BufferedTraffic::Buffered)
            {
                waiting.mark(client.to_u8());
            }
        }
        let dtim_count = network
            .dtim_period
            .count_at(network.beacon_interval, due.link.tsf(now));
        let (until, switch) = due.went(now, network.beacon_interval, dtim_count.opens(group));
        let sequence = desk.sequence.take();
        let length = network.bss(desk.config, security, switch).write_beacon(
            desk.frame,
            &ApBeaconNow {
                sequence,
                dtim_period: network.dtim_period,
                dtim_count,
                group,
                waiting: &waiting,
            },
        );
        desk.hand_out(
            Heading {
                tag: ApTxTag::Beacon,
                receiver: Eui48::BROADCAST,
                class: ApFrameClass::Beacon { until },
                number: ApFrameNumber::Written,
            },
            length,
        )
    }
}

impl<'a, const CLIENTS: usize> AskGroupNumber<'a, CLIENTS> {
    /// The client whose Message 3 goes.
    pub const fn client(&self) -> Index<CLIENTS> {
        self.client
    }

    /// `last` is the last packet number the group key handed out: Message 3
    /// with it as its Key RSC, wrapped and signed on `aes`.
    ///
    /// `None` when it was not built: the engine stopped, or the network has
    /// no group key to carry. It ends as a frame that did not go: its window
    /// opens, the next attempt builds it again, and a client whose Message 3
    /// is never built leaves by its attempts. Poll the machine again.
    pub fn answer<E: Aes128Engine>(
        self,
        last: CcmpPacketNumber,
        aes: &mut E,
    ) -> Option<ApAction<'a, CLIENTS>> {
        let Self {
            desk,
            client,
            address,
            message,
            sending,
            group_keys,
            elements,
            policy,
            now,
        } = self;
        match group_keys.and_then(|keys| build_message3(message, elements, keys, last, aes)) {
            Some(frame) => {
                sending.went();
                Some(desk.eapol(client, address, &frame))
            }
            None => {
                sending.unsent(now, policy);
                None
            }
        }
    }
}

/// `message` with the network's `elements` and its group keys; the last packet
/// number of the GTK is `last`.
fn build_message3<E: Aes128Engine>(
    message: Message3<'_>,
    elements: BssSecurityElements,
    keys: GroupKeys<'_>,
    last: CcmpPacketNumber,
    aes: &mut E,
) -> Option<RsnTxFrame<EAPOL_CAPACITY>> {
    let key_data = RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::build(
        elements.rsne(),
        elements.rsnxe(),
        keys.gtk,
        keys.igtk,
    )
    .ok()?;
    message
        .build(
            &Message3Material {
                key_data: &key_data,
                group_packet_number: last,
            },
            aes,
        )
        .ok()
}

impl<const CLIENTS: usize> AskLastHeard<'_, CLIENTS> {
    /// The client asked after.
    pub const fn client(&self) -> Index<CLIENTS> {
        self.client
    }

    /// The client was heard at `last`: it stays, or it leaves for its
    /// inactivity, and an SA Query that it did not answer is as answered if it was verified
    /// since. Poll the machine again.
    pub fn answer(self, last: ApLastHeard) {
        self.asked.heard(last, self.now, self.policy);
    }
}

impl<'a, const CLIENTS: usize> AskSleeps<'a, CLIENTS> {
    /// The client asked after.
    pub const fn client(&self) -> Index<CLIENTS> {
        self.client
    }

    /// The client's state is `power`: the frame goes, or `None`, and waits until the client
    /// wakes ([`AccessPoint::woke`]) or polls ([`AccessPoint::polled`]). Poll the machine
    /// again.
    pub fn answer(self, power: StaPowerManagement) -> Option<ApAction<'a, CLIENTS>> {
        let Self {
            desk,
            client,
            address,
            request,
        } = self;
        match power {
            StaPowerManagement::Active => Some(desk.sa_query(client, address, request.goes())),
            StaPowerManagement::PowerSave => {
                request.waits();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
