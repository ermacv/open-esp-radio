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
//! [`AccessPoint::group_key_ended`], [`AccessPoint::power`],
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

use oer_portable_bounded::{Index, Length};
use oer_portable_crypto::block::Aes128Engine;
use oer_portable_crypto::random::{RandomRefused, RandomSource, draw};
use oer_portable_memory::Occupied;
use oer_portable_time::Instant;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{
    OwnedEapolFrame, Pmk, RsnInterface,
    authenticator::{Message3, Message3Material, RsnApHandshake},
    frames::{RSN_PLAIN_KEY_DATA_CAPACITY, RsnGtk, RsnPlainKeyData, RsnTxFrame},
};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ap::{
    AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationKind, ApAssociationResponse,
    ApAssociationSecurityObservation, ApDataFrame, ApManagementRequest, ApPeerDisconnectKind,
    parse_ap_management_request, probe,
    profile::{Advertisement, ApChannel},
    write_ap_peer_disconnect, write_open_authentication_response,
};
use oer_protocols_ieee80211_wire::beacon::{
    AP_BEACON_CAPACITY, ApBeaconNow, ApBss, ApWaiting, DtimPeriod,
};
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitch;
use oer_protocols_ieee80211_wire::data::{
    DataInterfaceRole, IEEE80211_LEGACY_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN,
    decapsulate_data_frames,
};
use oer_protocols_ieee80211_wire::eapol::{GTK_KDE_LEN, GtkTx, IGTK_KDE_LEN, Nonce};
use oer_protocols_ieee80211_wire::frame::DecodedHeader;
use oer_protocols_ieee80211_wire::management::AssociationId;
use oer_protocols_ieee80211_wire::phy::DsssPreamble;
use oer_protocols_ieee80211_wire::protection::{
    ApBssProtection, ErpInformation, ErpProtection, HtOperationProtection, HtProtectionMode,
};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, RSNE_CAPACITY, RSNXE_CAPACITY, rsn::Akm,
};
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TsfInstant};

use crate::beacon::{ChannelMove, CountedBeacon};
use crate::client::{
    Air, Answer, Authenticated, Authorized, Client, EapolRefused, LastHeard, Owes, Peer, Place,
    PortKey, Sending, Start,
};
pub use crate::client::{
    ApFrameEnd, ApLeaveCause, Carriage, ClientFacts, ClientFormat, PowerState,
};
use crate::policy::{ApPolicy, ApPolicyValues};
use crate::profile::{ApClientLimit, ApProfile, ApProfileError, ApProfileRefused, ApSecurity};
use crate::security_policy::{ApSecurityPolicy, NotOffered, admit_open, admit_psk};
use crate::tbtt::{TsfLink, next_tbtt};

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

/// The network's security, its run and what that run holds.
enum Security {
    Open(OpenRun),
    Wpa2 { pmk: Pmk, run: ProtectedRun },
}

/// The run of a network without keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OpenRun {
    Idle,
    /// The application is told that the network is up.
    Opening,
    Serving,
    /// Every client leaves.
    Stopping,
    /// The application is told that the network is down.
    Ended,
}

/// The run of a protected network.
enum ProtectedRun {
    Idle,
    /// The run's group key, drawn at its start and installed before any
    /// client is admitted.
    Keyed(RsnGtk, Keyed),
    /// Every client leaves; then the group key comes off.
    Stopping(PortKey),
    /// The application is told that the network is down.
    Ended,
}

/// How far a run with its group key is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Keyed {
    /// The key is to be written.
    Install,
    KeyOut,
    /// The application is told that the network is up.
    Opening,
    Serving,
}

/// A run, as the inputs ask of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Idle,
    Starting,
    Serving,
    Stopping,
    Ended,
}

/// What admits a client of a serving network.
#[derive(Clone, Copy)]
enum Admission<'m> {
    Open,
    Wpa2(&'m Pmk),
}

/// What a run owes before anything else, or what it lets the machine do.
enum RunNow<'m, const CLIENTS: usize> {
    Act(ApAction<'static, CLIENTS>),
    /// Nothing until an input.
    Rest,
    /// Clients come, stay and leave; a protected network has its group key.
    Serving(Option<&'m RsnGtk>),
    /// Clients leave.
    Stopping(StoppingRun<'m>),
}

/// A run that stops, for the moment nothing of it is left but its key.
enum StoppingRun<'m> {
    Open(&'m mut OpenRun),
    Wpa2(&'m mut ProtectedRun, PortKey),
}

impl Security {
    const fn phase(&self) -> Phase {
        match self {
            Self::Open(OpenRun::Idle)
            | Self::Wpa2 {
                run: ProtectedRun::Idle,
                ..
            } => Phase::Idle,
            Self::Wpa2 {
                run: ProtectedRun::Keyed(_, Keyed::Install | Keyed::KeyOut | Keyed::Opening),
                ..
            }
            | Self::Open(OpenRun::Opening) => Phase::Starting,
            Self::Wpa2 {
                run: ProtectedRun::Keyed(_, Keyed::Serving),
                ..
            }
            | Self::Open(OpenRun::Serving) => Phase::Serving,
            Self::Open(OpenRun::Stopping)
            | Self::Wpa2 {
                run: ProtectedRun::Stopping(_),
                ..
            } => Phase::Stopping,
            Self::Open(OpenRun::Ended)
            | Self::Wpa2 {
                run: ProtectedRun::Ended,
                ..
            } => Phase::Ended,
        }
    }

    /// What admits a client now: nothing unless the network serves.
    const fn admission(&self) -> Option<Admission<'_>> {
        match self {
            Self::Open(OpenRun::Serving) => Some(Admission::Open),
            Self::Wpa2 {
                pmk,
                run: ProtectedRun::Keyed(_, Keyed::Serving),
            } => Some(Admission::Wpa2(pmk)),
            Self::Open(_) | Self::Wpa2 { .. } => None,
        }
    }

    /// Whether the network protects its links, as its Privacy bit says.
    const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open(_) => ApSecurityPolicy::Open,
            Self::Wpa2 { .. } => ApSecurityPolicy::Wpa2Personal,
        }
    }

    /// What the run owes now, handed out.
    fn now<const CLIENTS: usize>(&mut self) -> RunNow<'_, CLIENTS> {
        let started = RunNow::Act(ApAction::Notify(ApNotice::Started));
        let stopped = RunNow::Act(ApAction::Notify(ApNotice::Stopped));
        match self {
            Self::Open(run) => match run {
                OpenRun::Idle => RunNow::Rest,
                OpenRun::Opening => {
                    *run = OpenRun::Serving;
                    started
                }
                OpenRun::Serving => RunNow::Serving(None),
                OpenRun::Stopping => RunNow::Stopping(StoppingRun::Open(run)),
                OpenRun::Ended => {
                    *run = OpenRun::Idle;
                    stopped
                }
            },
            Self::Wpa2 { run, .. } => match run {
                ProtectedRun::Idle | ProtectedRun::Keyed(_, Keyed::KeyOut) => RunNow::Rest,
                ProtectedRun::Keyed(key, step @ Keyed::Install) => {
                    *step = Keyed::KeyOut;
                    RunNow::Act(ApAction::InstallGroupKey {
                        key_id: key.key_id(),
                        key: key.install_key(),
                    })
                }
                ProtectedRun::Keyed(_, step @ Keyed::Opening) => {
                    *step = Keyed::Serving;
                    started
                }
                ProtectedRun::Keyed(key, Keyed::Serving) => RunNow::Serving(Some(key)),
                &mut ProtectedRun::Stopping(key) => RunNow::Stopping(StoppingRun::Wpa2(run, key)),
                ProtectedRun::Ended => {
                    *run = ProtectedRun::Idle;
                    stopped
                }
            },
        }
    }
}

impl StoppingRun<'_> {
    /// Every client left and no frame is on its way: what is left of the
    /// run, handed out; `None` while its key's write or removal runs.
    fn cleared<const CLIENTS: usize>(self) -> Option<ApAction<'static, CLIENTS>> {
        match self {
            Self::Open(run) => *run = OpenRun::Idle,
            Self::Wpa2(run, PortKey::None) => *run = ProtectedRun::Idle,
            Self::Wpa2(run, PortKey::Installed) => {
                *run = ProtectedRun::Stopping(PortKey::Removing);
                return Some(ApAction::RemoveGroupKey);
            }
            Self::Wpa2(_, PortKey::Writing | PortKey::Removing) => return None,
        }
        Some(ApAction::Notify(ApNotice::Stopped))
    }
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
    /// It announced group traffic or not.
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
    AssociationRefused(ApAssociationKind, StatusCode),
    Deauthentication(ReasonCode),
}

/// The access point with a place for each of `CLIENTS` clients.
///
/// `CLIENTS` is the composition's, at most the pairwise keys its chip has
/// for an access point: the layout of its port refuses more. A zero does not
/// build:
///
/// ```compile_fail,E0080
/// # use core::mem::MaybeUninit;
/// # use oer_protocols_ieee80211_core_roles_ap::machine::{AccessPoint, ApConfig};
/// fn none(place: &mut MaybeUninit<AccessPoint<0>>, config: ApConfig) {
///     let _access_point = AccessPoint::build(place, config);
/// }
/// # let _built: fn(&mut MaybeUninit<AccessPoint<0>>, ApConfig) = none;
/// ```
pub struct AccessPoint<const CLIENTS: usize> {
    config: ApConfig,
    life: Life<CLIENTS>,
    tsf: Tsf,
    channel_move: ChannelMove,
    beacon_air: BeaconAir,
    group_window: GroupWindow,
    /// What the group's holder was last told.
    group: Carriage,
    places: [Place; CLIENTS],
    reply: Reply<Say>,
    probe: Reply<()>,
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
    Client(Index<CLIENTS>),
}

/// Who numbers a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApFrameNumber {
    /// The machine did: its Sequence Number is in it.
    Written,
    /// The holder of the client's link, as it submits it: the machine wrote
    /// zero.
    Link,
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

/// One MPDU to transmit, unprotected.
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
    /// Let its data go, or hold it.
    Carry(Carriage),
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
    /// Hold the group's data while a client sleeps, or let it go: each run
    /// begins with the group carrying. No end follows.
    Group(Carriage),
    /// A DTIM beacon that announced group traffic went: what the group held
    /// may go now. No end follows.
    GroupAfterBeacon,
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
    /// When was a client last heard? Its inactivity is up.
    LastHeard(AskLastHeard<'a, CLIENTS>),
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
    /// The run's group key; a network without one builds no Message 3.
    group_key: Option<&'a RsnGtk>,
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
    /// It says it is protected and its integrity was not verified.
    Unverified,
    /// A retransmission of the client's last frame.
    Duplicate,
    /// Its sender has no client's place, or its state has no use for it.
    State,
    /// The handshake refused it: stale, forged or another message.
    Handshake,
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
    /// The random source gave no group key.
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
                number: ApFrameNumber::Link,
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

    /// It is handed out at `now` and announces `group`: until when it is of
    /// use, and the channel switch it carries.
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
    /// The group's data is held while a client sleeps.
    group: Carriage,
    places: Places,
    erp: ErpInformation,
    narrowest: Narrowest,
    non_greenfield_present: bool,
}

impl Members {
    const NOBODY: Self = Self {
        group: Carriage::Carrying,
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
        if let Client::Authorized(client) = &place.client
            && client.power == PowerState::Asleep
        {
            self.group = Carriage::Held;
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
    protection: ApBssProtection,
}

impl ResponseFacts {
    /// The response `answer` to `to`, written on `desk`.
    fn write(
        &self,
        desk: &mut Desk<'_>,
        to: IndividualAddress,
        kind: ApAssociationKind,
        answer: ApAssociationAnswer,
        sequence: SequenceNumber,
        format: ClientFormat,
    ) -> Length<AP_FRAME_CAPACITY> {
        ApAssociationResponse {
            advertisement: &desk.config.advertisement,
            access_point: desk.access_point(),
            peer: to.get(),
            kind,
            answer,
            sequence,
            channel: self.channel.get(),
            peer_ht: match format {
                ClientFormat::NonHt => None,
                ClientFormat::Ht(ht) => Some(ht),
            },
            security: self.security,
            protection: self.protection,
        }
        .write(desk.frame)
    }
}

/// What a received frame of a serving network may change.
struct Door<'m, const CLIENTS: usize> {
    config: &'m ApConfig,
    network: &'m Network<CLIENTS>,
    admission: Admission<'m>,
    places: &'m mut [Place; CLIENTS],
    reply: &'m mut Reply<Say>,
    probe: &'m mut Reply<()>,
}

impl<const CLIENTS: usize> AccessPoint<CLIENTS> {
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
                group: Carriage::Carrying,
                places: [const { Place::new() }; CLIENTS],
                reply: Reply::None,
                probe: Reply::None,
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
    /// secrets erase.
    ///
    /// # Errors
    ///
    /// The profile comes back: the access point serves, or its advertisement
    /// cannot be sent on the network's channel, and it has no network then.
    pub fn set_profile(
        &mut self,
        profile: ApProfile<CLIENTS>,
    ) -> Result<(), ApProfileRefused<CLIENTS>> {
        if self.phase() != Phase::Idle {
            return Err(ApProfileRefused {
                profile,
                reason: ApProfileError::Serving,
            });
        }
        self.life = Life::Bare;
        self.channel_move = ChannelMove::Staying;
        let channel = match ApChannel::new(profile.channel, &self.config.advertisement) {
            Ok(channel) => channel,
            Err(error) => {
                return Err(ApProfileRefused {
                    profile,
                    reason: ApProfileError::Channel(error),
                });
            }
        };
        self.life = Life::Given(
            Network {
                ssid: profile.ssid,
                channel,
                beacon_interval: profile.beacon_interval,
                dtim_period: profile.dtim_period,
                limit: profile.limit,
            },
            match profile.security {
                ApSecurity::Open => Security::Open(OpenRun::Idle),
                ApSecurity::Wpa2Personal { pmk } => Security::Wpa2 {
                    pmk,
                    run: ProtectedRun::Idle,
                },
            },
        );
        Ok(())
    }

    /// Start the network. A protected one draws its group key here, so that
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
            Security::Wpa2 {
                run: run @ ProtectedRun::Idle,
                ..
            } => {
                *run = ProtectedRun::Keyed(
                    RsnGtk::draw(GROUP_KEY_ID, GtkTx::TransmitAndReceive, random)
                        .map_err(|RandomRefused| ApStartRefused::NoRandom)?,
                    Keyed::Install,
                );
            }
            Security::Open(_) | Security::Wpa2 { .. } => return Err(ApStartRefused::Serving),
        }
        self.group = Carriage::Carrying;
        self.group_window = GroupWindow::Shut;
        Ok(())
    }

    /// Stop the network: nobody is admitted from now, every client leaves by
    /// its frames, then the keys come off. [`ApNotice::Stopped`] is its end.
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
            Security::Wpa2 { run, .. } => {
                let key = match run {
                    ProtectedRun::Keyed(_, Keyed::Install) => PortKey::None,
                    ProtectedRun::Keyed(_, Keyed::KeyOut) => PortKey::Writing,
                    ProtectedRun::Keyed(_, Keyed::Opening | Keyed::Serving) => PortKey::Installed,
                    ProtectedRun::Idle | ProtectedRun::Stopping(_) | ProtectedRun::Ended => {
                        return Err(ApNotServing);
                    }
                };
                *run = ProtectedRun::Stopping(key);
            }
            Security::Open(OpenRun::Idle | OpenRun::Stopping | OpenRun::Ended) => {
                return Err(ApNotServing);
            }
        }
        self.drop_replies();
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
    /// and keeps its place from another client.
    pub fn finish(&mut self) {
        match &mut self.life {
            Life::Bare
            | Life::Given(
                _,
                Security::Open(OpenRun::Idle)
                | Security::Wpa2 {
                    run: ProtectedRun::Idle,
                    ..
                },
            ) => return,
            Life::Given(_, Security::Open(run)) => *run = OpenRun::Ended,
            Life::Given(_, Security::Wpa2 { run, .. }) => *run = ProtectedRun::Ended,
        }
        self.tsf = Tsf::Stopped;
        self.drop_replies();
        if self.beacon_air != BeaconAir::Quiet {
            self.beacon_air = BeaconAir::Out(BufferedTraffic::Clear);
        }
        self.group_window = GroupWindow::Shut;
        for place in &mut self.places {
            place.client = Client::Free;
        }
    }

    /// Forget the replies that did not go.
    const fn drop_replies(&mut self) {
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
    pub const fn group_key_ended(&mut self) {
        if let Life::Given(_, Security::Wpa2 { run, .. }) = &mut self.life {
            match run {
                ProtectedRun::Keyed(_, step @ Keyed::KeyOut) => *step = Keyed::Opening,
                ProtectedRun::Stopping(key) => *key = key.ended(),
                ProtectedRun::Idle | ProtectedRun::Keyed(..) | ProtectedRun::Ended => {}
            }
        }
    }

    /// `client`'s last frame said `power` by its Power Management bit.
    pub fn power(&mut self, client: Index<CLIENTS>, power: PowerState) {
        client.slot(&mut self.places).power(power);
    }

    /// What a received frame may change, while the network serves.
    const fn door(&mut self) -> Option<Door<'_, CLIENTS>> {
        let Life::Given(network, security) = &self.life else {
            return None;
        };
        let Some(admission) = security.admission() else {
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
    /// SOURCE: reasons 6 and 7, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_input` +0x1f0..0x20a and
    /// +0x5e6..0x5fa.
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
            // No client of this access point has a key for management
            // frames: a frame that says it is protected proves nothing.
            return ApReceived::Dropped(ApDrop::Unverified);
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
                kind,
                security,
                legacy_rate,
                ht_capabilities,
                qos,
                preamble,
            } => {
                let facts = legacy_rate.map(|legacy_rate| ClientFacts {
                    legacy_rate,
                    preamble,
                    format: match ht_capabilities {
                        None => ClientFormat::NonHt,
                        Some(ht) => ClientFormat::Ht(ht),
                    },
                    qos,
                });
                door.receive_association(now, peer, kind, &security, facts, lent.random)
            }
            ApManagementRequest::Deauthentication { peer, .. } => door.departed(peer),
            ApManagementRequest::Disassociation { peer, .. } => {
                match client_of(door.places, peer).map(|client| client.entry(door.places)) {
                    // It was not associated.
                    Some(Place {
                        client: Client::Authenticated(_),
                        ..
                    }) => ApReceived::Dropped(ApDrop::State),
                    _ => door.departed(peer),
                }
            }
            // No SAE and no management protection is served; Block Ack is
            // the holder's of the data.
            ApManagementRequest::SaeAuthentication { .. }
            | ApManagementRequest::BlockAck { .. }
            | ApManagementRequest::SaQuery { .. } => ApReceived::Dropped(ApDrop::NotServed),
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
            group,
            places,
            reply,
            probe,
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
        let mut desk = Desk {
            config,
            sequence,
            frame,
        };
        let quiet = *beacon_air == BeaconAir::Quiet
            && matches!((&*reply, &*probe), (Reply::None, Reply::None));
        let timestamp = match *tsf {
            Tsf::Running { link, .. } => link.tsf(now),
            Tsf::Stopped => TsfInstant::EPOCH,
        };
        let announcement = channel_move.announcement();
        let (group_key, stopping) = match security.now() {
            RunNow::Act(action) => return Some(ApStep::Act(action)),
            RunNow::Rest => return None,
            RunNow::Serving(group_key) => {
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
                if *group != members.group {
                    *group = members.group;
                    return Some(ApStep::Act(ApAction::Group(members.group)));
                }
                (group_key, None)
            }
            RunNow::Stopping(stopping) => (None, Some(stopping)),
        };
        let facts = ResponseFacts {
            channel: network.channel,
            security: offered.link_protection(),
            protection: members.protection(network.channel.get().width()),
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
                group_key,
                elements: offered.advertisement(),
                now,
                owes,
            }));
        }
        if let Reply::Owed(to, what) = *reply {
            *reply = Reply::Out;
            let tag = ApTxTag::Reply;
            return Some(ApStep::Act(match what {
                Say::Authentication(status) => desk.authentication(tag, to, status),
                Say::AssociationRefused(kind, status) => {
                    let sequence = desk.sequence.take();
                    let length = facts.write(
                        &mut desk,
                        to,
                        kind,
                        ApAssociationAnswer::Refused(status),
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
    group_key: Option<&'a RsnGtk>,
    elements: BssSecurityElements,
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
        group_key,
        elements,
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
                response.kind,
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
                    number: ApFrameNumber::Link,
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
                group_key,
                elements,
                policy,
                now,
            }));
        }
        Owes::Carry(told, carriage) => {
            *told = carriage;
            ApAction::Link {
                client,
                link: ApLink::Carry(carriage),
            }
        }
        Owes::Joined(joined) => {
            joined.went();
            ApAction::Notify(ApNotice::Joined { client, address })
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
            farewell.went();
            desk.disconnect(tag, address, kind, reason)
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

impl<const CLIENTS: usize> Door<'_, CLIENTS> {
    fn say(&mut self, to: IndividualAddress, what: Say) -> ApReceived {
        if *self.reply != Reply::None {
            return ApReceived::Dropped(ApDrop::ReplyBusy);
        }
        *self.reply = Reply::Owed(to, what);
        ApReceived::Taken
    }

    fn receive_probe(&mut self, peer: Eui48, ssid: &[u8]) -> ApReceived {
        if !probe::matches_ssid(&self.network.ssid, ssid) {
            return ApReceived::Dropped(ApDrop::NotServed);
        }
        let Some(address) = IndividualAddress::new(peer) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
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
        peer: Eui48,
        heard: SequenceControl,
    ) -> ApReceived {
        let Some(address) = IndividualAddress::new(peer) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let until = now.saturating_add(self.config.policy.values().association);
        if let Some(client) = client_of(self.places, peer) {
            return match &mut client.slot(self.places).client {
                Client::Authenticated(client) => {
                    client.response = Answer::Owed;
                    client.until = until;
                    ApReceived::Taken
                }
                // DEPARTURE: an associated client's Authentication changes
                // nothing of it; its Association Request does. The frame is
                // unprotected on every BSS, so it must not end an
                // association by itself. SOURCE: the vendor ends it here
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
        let Some(client) = self.place_for_newcomer() else {
            return self.say(
                address,
                Say::Authentication(StatusCode::DENIED_NO_MORE_STAS),
            );
        };
        client.slot(self.places).client = Client::Authenticated(Authenticated {
            peer: Peer { address, heard },
            response: Answer::Owed,
            until,
        });
        ApReceived::Taken
    }

    /// The place a client that authenticates by Open System takes: a vacant
    /// one within the network's limit, else that of the oldest client which
    /// only authenticated, which gives way.
    ///
    /// DEPARTURE: a client that authenticated and did not associate gives
    /// its place to a newcomer, the oldest first; an associated client never
    /// does. Otherwise as many forged Authentications as there are places
    /// close the network for the time an association may take. SOURCE: the
    /// vendor refuses the newcomer while its node table is full (pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_auth_open` +0x94..0xd4) and
    /// keeps an unassociated node for 15 s (`hostap_handle_timer_process`
    /// +0x192..0x1b8).
    fn place_for_newcomer(&self) -> Option<Index<CLIENTS>> {
        let every = Index::<CLIENTS>::every();
        let taken = self
            .places
            .iter()
            .filter(|place| !matches!(place.client, Client::Free))
            .count();
        let vacant = every
            .into_iter()
            .find(|place| place.entry(self.places).vacant());
        if taken < self.network.limit.get() && vacant.is_some() {
            return vacant;
        }
        every
            .into_iter()
            .filter_map(|index| match index.entry(self.places) {
                Place {
                    client: Client::Authenticated(client),
                    air: Air::Quiet,
                } => Some((client.until, index)),
                _ => None,
            })
            .min_by_key(|(until, _)| *until)
            .map(|(_, index)| index)
    }

    /// `facts` are the client's, `None` when it shares no legacy rate.
    fn receive_association<R: RandomSource>(
        &mut self,
        now: Instant,
        peer: Eui48,
        kind: ApAssociationKind,
        security: &ApAssociationSecurityObservation<'_>,
        facts: Option<ClientFacts>,
        random: &mut R,
    ) -> ApReceived {
        let Some(address) = IndividualAddress::new(peer) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let Some(client) = client_of(self.places, peer) else {
            // SOURCE: pinned `libnet80211.a[ieee80211_hostap.o]::
            // hostap_recv_mgmt` +0x184..0x198: reason 9 to an address that
            // did not authenticate.
            return self.say(
                address,
                Say::Deauthentication(ReasonCode::NOT_AUTHENTICATED),
            );
        };
        if client.entry(self.places).client.leaves() {
            return ApReceived::Dropped(ApDrop::State);
        }
        match self.accept(address, security, facts, random) {
            // A client that is associated already begins anew: it asks since
            // it lost its association, and proves itself by its handshake.
            // SOURCE: ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
            // `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`
            // (`hostap_new_assoc_sta`: the present state machine is dropped
            // and a new one starts).
            Ok((facts, start)) => {
                let until = now.saturating_add(self.config.policy.values().association);
                client
                    .slot(self.places)
                    .associate(kind, facts, start, until);
                ApReceived::Taken
            }
            // A refused request leaves its client as it is.
            Err(status) => self.say(address, Say::AssociationRefused(kind, status)),
        }
    }

    /// The association `facts` and `security` ask for, or the status that
    /// refuses it.
    fn accept<R: RandomSource>(
        &self,
        address: IndividualAddress,
        security: &ApAssociationSecurityObservation<'_>,
        facts: Option<ClientFacts>,
        random: &mut R,
    ) -> Result<(ClientFacts, Start), StatusCode> {
        let not_offered = |NotOffered| StatusCode::INVALID_ELEMENT;
        match self.admission {
            Admission::Open => {
                admit_open(security).map_err(not_offered)?;
                Ok((facts.ok_or(StatusCode::DENIED_RATES)?, Start::Open))
            }
            Admission::Wpa2(pmk) => {
                let ies = admit_psk(security).map_err(not_offered)?;
                let facts = facts.ok_or(StatusCode::DENIED_RATES)?;
                // SOURCE: status 17 for what the access point lacks itself:
                // ESP-IDF `esp_hostap.c`, `hostap_new_assoc_sta`
                // (`WLAN_STATUS_AP_UNABLE_TO_HANDLE_NEW_STA`).
                let nonce = draw(random).map_err(|_| StatusCode::DENIED_NO_MORE_STAS)?;
                let handshake = RsnApHandshake::new(
                    Akm::Psk,
                    self.config.address.get(),
                    address.get(),
                    Nonce::new(nonce),
                    pmk.bind_association_security_ies(ies.as_bytes()),
                )
                // A nonce of zeros is no draw.
                .map_err(|_| StatusCode::DENIED_NO_MORE_STAS)?;
                Ok((facts, Start::Rsn(handshake)))
            }
        }
    }

    /// `peer` says it leaves.
    fn departed(&mut self, peer: Eui48) -> ApReceived {
        match client_of(self.places, peer) {
            Some(client) if !client.entry(self.places).client.leaves() => {
                client.slot(self.places).leave(ApLeaveCause::Departed);
                ApReceived::Taken
            }
            Some(_) | None => ApReceived::Dropped(ApDrop::State),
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
        let Some(client) = client_of(self.places, header.transmitter()) else {
            return ApReceived::Dropped(ApDrop::State);
        };
        let Some(body) = eapol(header) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        // An open network runs no handshake.
        let Admission::Wpa2(pmk) = self.admission else {
            return ApReceived::Dropped(ApDrop::State);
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
    /// `clients` says for whom an MSDU waits, `group` whether the group's
    /// does: the beacon that says so.
    pub fn answer(
        self,
        clients: impl Fn(Index<CLIENTS>) -> BufferedTraffic,
        group: BufferedTraffic,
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
                && authorized.power == PowerState::Asleep
                && clients(client) == BufferedTraffic::Buffered
            {
                waiting.mark(client.to_u8());
            }
        }
        let dtim_count = network
            .dtim_period
            .count_at(network.beacon_interval, due.link.tsf(now));
        let (until, switch) = due.went(now, network.beacon_interval, dtim_count.announced(group));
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
            group_key,
            elements,
            policy,
            now,
        } = self;
        match group_key.and_then(|key| build_message3(message, elements, key, last, aes)) {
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

/// `message` with the network's `elements` and its group key, whose last
/// packet number is `last`.
fn build_message3<E: Aes128Engine>(
    message: Message3<'_>,
    elements: BssSecurityElements,
    group_key: &RsnGtk,
    last: CcmpPacketNumber,
    aes: &mut E,
) -> Option<RsnTxFrame<EAPOL_CAPACITY>> {
    let key_data =
        RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::build(elements.rsne(), group_key, None)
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

    /// The client's last frame came at `at`: it stays, or it leaves for its
    /// inactivity. Poll the machine again.
    pub fn answer(self, at: Instant) {
        self.asked.heard(at, self.now, self.policy);
    }
}

#[cfg(test)]
mod tests;
