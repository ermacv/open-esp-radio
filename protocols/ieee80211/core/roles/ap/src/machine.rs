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
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{
    OwnedEapolFrame, Pmk, RsnInterface,
    authenticator::{
        Message3Material, RsnApEapol, RsnApError, RsnApHandshake, RsnApMessage, RsnApUnbuilt,
    },
    frames::{RSN_PLAIN_KEY_DATA_CAPACITY, RsnGtk, RsnPlainKeyData, RsnTxFrame},
};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::ap::{
    AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationKind,
    ApAssociationSecurityObservation, ApDataFrame, ApManagementRequest, ApPeerDisconnectKind,
    parse_ap_management_request, probe, profile::Advertisement, write_ap_peer_disconnect,
    write_ht_association_response_frame_for_security, write_open_authentication_response,
};
use oer_protocols_ieee80211_wire::beacon::AP_BEACON_CAPACITY;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::data::{
    DataInterfaceRole, IEEE80211_LEGACY_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN, PeerQos,
    decapsulate_data_frames,
};
use oer_protocols_ieee80211_wire::eapol::{GtkTx, Nonce};
use oer_protocols_ieee80211_wire::frame::DecodedHeader;
use oer_protocols_ieee80211_wire::ht::HtPeerCapabilities;
use oer_protocols_ieee80211_wire::management::AssociationId;
use oer_protocols_ieee80211_wire::phy::{DsssPreamble, LegacyRate};
use oer_protocols_ieee80211_wire::protection::{
    ApBssProtection, ErpInformation, ErpProtection, HtOperationProtection, HtProtectionMode,
};
use oer_protocols_ieee80211_wire::security::{LinkProtection, rsn::Akm};
use oer_protocols_ieee80211_wire::sequence::{SequenceControl, SequenceNumber};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::status::{ReasonCode, StatusCode};
use oer_protocols_ieee80211_wire::tsf::TsfInstant;

use crate::beacon::{ApBeacon, ApBeaconTemplate};
use crate::client::{
    Air, Answer, Associating, Authenticated, Authorized, Client, ClientOwes, Exchanging,
    Handshaking, Leaving, Peer, Place, PortKey, Start,
};
pub use crate::client::{
    ApFrameEnd, ApLeaveCause, Carriage, ClientFacts, ClientFormat, PowerState,
};
use crate::policy::ApPolicy;
use crate::profile::{ApProfile, ApProfileError, ApProfileRefused, ApSecurity};
use crate::security_policy::AdmittedSecurity;
use crate::tbtt::next_tbtt;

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

/// The network a run serves, given while none runs.
enum Network<const CLIENTS: usize> {
    None,
    Given(ApProfile<CLIENTS>),
}

/// The run's group key. Open deliberately has none.
enum GroupKey {
    None,
    /// The key of the run, drawn at its start and installed before any
    /// client.
    Installed(RsnGtk),
}

/// Whether an operation was handed out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Owed,
    Out,
}

/// The access point's life.
enum Run {
    Idle,
    /// The group key is written: no client is admitted yet.
    Keying(RsnGtk, Asked),
    /// The application is told that the network is up.
    Opening(GroupKey),
    Serving(GroupKey),
    /// Every client leaves; then the group key comes off.
    Stopping(PortKey),
    /// The application is told that the network is down.
    Ended,
}

/// The access point's TSF, as its beacons follow it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tsf {
    /// It does not run: no beacon is due.
    Stopped,
    /// It restarted from zero at `since`; the next beacon is due at its value
    /// `next`, a multiple of the beacon interval (IEEE Std 802.11-2020,
    /// 11.1.3.2).
    Running { since: Instant, next: Instant },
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

/// The machine's frame buffer: each frame is encoded here and lent to the
/// action that carries it.
struct FrameBuffer([u8; AP_FRAME_CAPACITY]);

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
    network: Network<CLIENTS>,
    run: Run,
    tsf: Tsf,
    beacon: ApBeacon,
    beacon_air: BeaconAir,
    group_window: GroupWindow,
    /// What the group's holder was last told.
    group: Carriage,
    places: [Place; CLIENTS],
    reply: Reply<Say>,
    probe: Reply<()>,
    /// The numbers of the frames the machine numbers itself.
    sequence: SequenceCounter,
    frame: FrameBuffer,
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
    machine: &'a mut AccessPoint<CLIENTS>,
    now: Instant,
}

/// See [`ApAsk::GroupNumber`].
pub struct AskGroupNumber<'a, const CLIENTS: usize> {
    machine: &'a mut AccessPoint<CLIENTS>,
    client: Index<CLIENTS>,
    now: Instant,
}

/// See [`ApAsk::LastHeard`].
pub struct AskLastHeard<'a, const CLIENTS: usize> {
    machine: &'a mut AccessPoint<CLIENTS>,
    client: Index<CLIENTS>,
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

/// What the machine owes next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owed<const CLIENTS: usize> {
    InstallGroupKey,
    RemoveGroupKey,
    Started,
    Stopped,
    Beacon,
    Group(Carriage),
    GroupAfterBeacon,
    Reply(IndividualAddress, Say),
    ProbeResponse(IndividualAddress),
    Client(Index<CLIENTS>, ClientOwes),
}

/// What a frame is beside its octets.
#[derive(Clone, Copy)]
struct Heading<const CLIENTS: usize> {
    tag: ApTxTag<CLIENTS>,
    receiver: Eui48,
    class: ApFrameClass,
    number: ApFrameNumber,
}

/// A frame in the buffer.
struct Encoded<const CLIENTS: usize> {
    heading: Heading<CLIENTS>,
    len: Length<AP_FRAME_CAPACITY>,
}

/// A step made ready: what borrows the machine is lent at its end.
enum Ready<const CLIENTS: usize> {
    Frame(Encoded<CLIENTS>),
    Act(ApAction<'static, CLIENTS>),
    AskWaiting,
    AskGroupNumber(Index<CLIENTS>),
    AskLastHeard(Index<CLIENTS>),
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
                network: Network::None,
                run: Run::Idle,
                tsf: Tsf::Stopped,
                beacon: ApBeacon::blank(),
                beacon_air: BeaconAir::Quiet,
                group_window: GroupWindow::Shut,
                group: Carriage::Carrying,
                places: [const { Place::new() }; CLIENTS],
                reply: Reply::None,
                probe: Reply::None,
                sequence: SequenceCounter::new(SequenceNumber::ZERO),
                frame: FrameBuffer([0; AP_FRAME_CAPACITY]),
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
                | Client::Leaving(_) => None,
            })
    }

    /// Name the network the next run serves, in place of the last one, whose
    /// secrets erase.
    ///
    /// # Errors
    ///
    /// The profile comes back: the access point serves, or the network's
    /// beacon cannot be written.
    pub fn set_profile(
        &mut self,
        profile: ApProfile<CLIENTS>,
    ) -> Result<(), ApProfileRefused<CLIENTS>> {
        if !matches!(self.run, Run::Idle) {
            return Err(ApProfileRefused {
                profile,
                reason: ApProfileError::Serving,
            });
        }
        self.network = Network::None;
        let written = if profile
            .beacon_interval
            .span::<oer_portable_time::Monotonic>()
            == Duration::ZERO
        {
            Err(ApProfileError::BeaconInterval)
        } else {
            self.beacon
                .write(&ApBeaconTemplate {
                    advertisement: &self.config.advertisement,
                    access_point: self.config.address.get(),
                    ssid: &profile.ssid,
                    channel: profile.channel,
                    interval: profile.beacon_interval,
                    dtim_period: profile.dtim_period,
                    security: profile.security.policy(),
                })
                .map_err(ApProfileError::Beacon)
        };
        match written {
            Ok(()) => {
                self.network = Network::Given(profile);
                Ok(())
            }
            Err(reason) => Err(ApProfileRefused { profile, reason }),
        }
    }

    /// Start the network. A protected one draws its group key here, so that
    /// no run continues another's packet numbers.
    ///
    /// # Errors
    ///
    /// Nothing changed.
    pub fn start<R: RandomSource>(&mut self, random: &mut R) -> Result<(), ApStartRefused> {
        if !matches!(self.run, Run::Idle) {
            return Err(ApStartRefused::Serving);
        }
        let Network::Given(profile) = &self.network else {
            return Err(ApStartRefused::NoNetwork);
        };
        self.run = match &profile.security {
            ApSecurity::Open => Run::Opening(GroupKey::None),
            ApSecurity::Wpa2Personal { .. } => Run::Keying(
                RsnGtk::draw(GROUP_KEY_ID, GtkTx::TransmitAndReceive, random)
                    .map_err(|RandomRefused| ApStartRefused::NoRandom)?,
                Asked::Owed,
            ),
        };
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
        let key = match &self.run {
            Run::Idle | Run::Stopping(_) | Run::Ended => return Err(ApNotServing),
            Run::Keying(_, Asked::Owed)
            | Run::Opening(GroupKey::None)
            | Run::Serving(GroupKey::None) => PortKey::None,
            Run::Keying(_, Asked::Out) => PortKey::Writing,
            Run::Opening(GroupKey::Installed(_)) | Run::Serving(GroupKey::Installed(_)) => {
                PortKey::Installed
            }
        };
        self.run = Run::Stopping(key);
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
        match self.client_of(address.get()) {
            Some(client) if !matches!(client.entry(&self.places).client, Client::Leaving(_)) => {
                client.slot(&mut self.places).leave(ApLeaveCause::Removed);
                Ok(())
            }
            _ => Err(ApNotServing),
        }
    }

    /// End this run after the port's stop, in place. The port's stop is the
    /// end of the run's keys and links: no end of theirs comes, and nothing
    /// is owed to them. Every secret of the run is erased; the network stays
    /// for the next [`Self::start`]. [`ApNotice::Stopped`] is still owed. A
    /// frame on its way is the port's until its end, across the next start,
    /// and keeps its place from another client.
    pub fn finish(&mut self) {
        if matches!(self.run, Run::Idle) {
            return;
        }
        self.run = Run::Ended;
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
            since: now,
            next: Instant::EPOCH,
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
    pub fn group_key_ended(&mut self) {
        self.run = match core::mem::replace(&mut self.run, Run::Idle) {
            Run::Keying(key, Asked::Out) => Run::Opening(GroupKey::Installed(key)),
            Run::Stopping(key) => Run::Stopping(key.ended()),
            run
            @ (Run::Idle | Run::Keying(..) | Run::Opening(_) | Run::Serving(_) | Run::Ended) => run,
        };
    }

    /// `client`'s last frame said `power` by its Power Management bit.
    pub fn power(&mut self, client: Index<CLIENTS>, power: PowerState) {
        client.slot(&mut self.places).power(power);
    }

    /// A data frame came from `address`, which has no link: a client that
    /// does not know that it is none.
    ///
    /// SOURCE: reasons 6 and 7, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_input` +0x1f0..0x20a and
    /// +0x5e6..0x5fa.
    pub fn stranger(&mut self, address: IndividualAddress) -> ApReceived {
        if !matches!(self.run, Run::Serving(_)) {
            return ApReceived::Dropped(ApDrop::NotServing);
        }
        let reason = match self.client_of(address.get()) {
            None => ReasonCode::INVALID_CLASS2_FRAME,
            Some(client) => match client.entry(&self.places).client {
                Client::Authenticated(_) => ReasonCode::INVALID_CLASS3_FRAME,
                Client::Free
                | Client::Associating(_)
                | Client::Handshaking(_)
                | Client::Authorized(_)
                | Client::Leaving(_) => return ApReceived::Dropped(ApDrop::State),
            },
        };
        self.say(address, Say::Deauthentication(reason))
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
        if !matches!(self.run, Run::Serving(_)) {
            return ApReceived::Dropped(ApDrop::NotServing);
        }
        let Some(header) = DecodedHeader::decode(frame) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        if header.control().is_data() {
            return self.receive_eapol(now, &header, integrity, lent.aes);
        }
        if header.control().protected() {
            // No client of this access point has a key for management
            // frames: a frame that says it is protected proves nothing.
            return ApReceived::Dropped(ApDrop::Unverified);
        }
        let Some(request) = parse_ap_management_request(
            &self.config.advertisement,
            frame,
            self.config.address.get(),
        ) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let heard = header.sequence_control();
        if let Some(peer) = self
            .client_of(header.transmitter())
            .and_then(|client| client.slot(&mut self.places).client.peer_mut())
        {
            if header.control().retry() && peer.heard == heard {
                return ApReceived::Dropped(ApDrop::Duplicate);
            }
            peer.heard = heard;
        }
        match request {
            ApManagementRequest::Probe { peer, ssid } => self.receive_probe(peer, ssid),
            ApManagementRequest::OpenAuthentication { peer } => {
                self.receive_open_authentication(now, peer, heard)
            }
            ApManagementRequest::Association {
                peer,
                kind,
                security,
                maximum_legacy_rate_500kbps,
                ht_capabilities,
                qos,
                preamble,
            } => self.receive_association(
                now,
                peer,
                kind,
                security,
                AssociationOffer {
                    rate_500kbps: maximum_legacy_rate_500kbps,
                    ht: ht_capabilities,
                    qos,
                    preamble,
                },
                lent.random,
            ),
            ApManagementRequest::Deauthentication { peer, .. } => self.departed(peer),
            ApManagementRequest::Disassociation { peer, .. } => {
                match self
                    .client_of(peer)
                    .map(|client| client.entry(&self.places))
                {
                    // It was not associated.
                    Some(Place {
                        client: Client::Authenticated(_),
                        ..
                    }) => ApReceived::Dropped(ApDrop::State),
                    _ => self.departed(peer),
                }
            }
            // No SAE and no management protection is served; Block Ack is
            // the holder's of the data.
            ApManagementRequest::SaeAuthentication { .. }
            | ApManagementRequest::BlockAck { .. }
            | ApManagementRequest::SaQuery { .. } => ApReceived::Dropped(ApDrop::NotServed),
        }
    }

    fn receive_probe(&mut self, peer: Eui48, ssid: &[u8]) -> ApReceived {
        if !probe::matches_ssid(self.beacon.advertisement(), ssid) {
            return ApReceived::Dropped(ApDrop::NotServed);
        }
        let Some(address) = IndividualAddress::new(peer) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        // One response is out at a time, whoever asks: what bounds a flood.
        if self.probe != Reply::None {
            return ApReceived::Dropped(ApDrop::ReplyBusy);
        }
        self.probe = Reply::Owed(address, ());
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
        if let Some(client) = self.client_of(peer) {
            return match &mut client.slot(&mut self.places).client {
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
                Client::Leaving(_) | Client::Free => ApReceived::Dropped(ApDrop::State),
            };
        }
        let Some(client) = self.place_for_newcomer() else {
            return self.say(
                address,
                Say::Authentication(StatusCode::DENIED_NO_MORE_STAS),
            );
        };
        client.slot(&mut self.places).client = Client::Authenticated(Authenticated {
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
        let Network::Given(profile) = &self.network else {
            return None;
        };
        let every = Index::<CLIENTS>::every();
        let taken = self
            .places
            .iter()
            .filter(|place| !matches!(place.client, Client::Free))
            .count();
        let vacant = every
            .into_iter()
            .find(|place| place.entry(&self.places).vacant());
        if taken < profile.limit.get() && vacant.is_some() {
            return vacant;
        }
        every
            .into_iter()
            .filter_map(|index| match index.entry(&self.places) {
                Place {
                    client: Client::Authenticated(client),
                    air: Air::Quiet,
                } => Some((client.until, index)),
                _ => None,
            })
            .min_by_key(|(until, _)| *until)
            .map(|(_, index)| index)
    }

    fn receive_association<R: RandomSource>(
        &mut self,
        now: Instant,
        peer: Eui48,
        kind: ApAssociationKind,
        security: ApAssociationSecurityObservation<'_>,
        offer: AssociationOffer,
        random: &mut R,
    ) -> ApReceived {
        let Some(address) = IndividualAddress::new(peer) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let Some(client) = self.client_of(peer) else {
            // SOURCE: pinned `libnet80211.a[ieee80211_hostap.o]::
            // hostap_recv_mgmt` +0x184..0x198: reason 9 to an address that
            // did not authenticate.
            return self.say(
                address,
                Say::Deauthentication(ReasonCode::NOT_AUTHENTICATED),
            );
        };
        if matches!(client.entry(&self.places).client, Client::Leaving(_)) {
            return ApReceived::Dropped(ApDrop::State);
        }
        match self.accept(address, security, offer, random) {
            // A client that is associated already begins anew: it asks since
            // it lost its association, and proves itself by its handshake.
            // SOURCE: ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
            // `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`
            // (`hostap_new_assoc_sta`: the present state machine is dropped
            // and a new one starts).
            Ok((facts, start)) => {
                let until = now.saturating_add(self.config.policy.values().association);
                client
                    .slot(&mut self.places)
                    .associate(kind, facts, start, until);
                ApReceived::Taken
            }
            // A refused request leaves its client as it is.
            Err(status) => self.say(address, Say::AssociationRefused(kind, status)),
        }
    }

    /// The association `offer` and `security` ask for, or the status that
    /// refuses it.
    fn accept<R: RandomSource>(
        &self,
        address: IndividualAddress,
        security: ApAssociationSecurityObservation<'_>,
        offer: AssociationOffer,
        random: &mut R,
    ) -> Result<(ClientFacts, Start), StatusCode> {
        // The machine serves only a network it was given.
        let Network::Given(profile) = &self.network else {
            return Err(StatusCode::UNSPECIFIED_FAILURE);
        };
        let admitted = profile
            .security
            .policy()
            .admit(security)
            .map_err(|_| StatusCode::INVALID_ELEMENT)?;
        let facts = offer.facts().ok_or(StatusCode::DENIED_RATES)?;
        let start = match (admitted, &profile.security) {
            (AdmittedSecurity::Open, _) => Start::Open,
            (AdmittedSecurity::Psk(ies), ApSecurity::Wpa2Personal { pmk }) => {
                // SOURCE: status 17 for what the access point lacks itself:
                // ESP-IDF `esp_hostap.c`, `hostap_new_assoc_sta`
                // (`WLAN_STATUS_AP_UNABLE_TO_HANDLE_NEW_STA`).
                let nonce = draw(random).map_err(|_| StatusCode::DENIED_NO_MORE_STAS)?;
                Start::Rsn(
                    RsnApHandshake::new(
                        Akm::Psk,
                        self.config.address.get(),
                        address.get(),
                        Nonce::new(nonce),
                        pmk.bind_association_security_ies(ies.as_bytes()),
                    )
                    // A nonce of zeros is no draw.
                    .map_err(|_| StatusCode::DENIED_NO_MORE_STAS)?,
                )
            }
            // An Open network admits no RSN request.
            (AdmittedSecurity::Psk(_), ApSecurity::Open) => {
                return Err(StatusCode::INVALID_ELEMENT);
            }
        };
        Ok((facts, start))
    }

    /// `peer` says it leaves.
    fn departed(&mut self, peer: Eui48) -> ApReceived {
        match self.client_of(peer) {
            Some(client) if !matches!(client.entry(&self.places).client, Client::Leaving(_)) => {
                client.slot(&mut self.places).leave(ApLeaveCause::Departed);
                ApReceived::Taken
            }
            _ => ApReceived::Dropped(ApDrop::State),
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
        let Some(client) = self.client_of(header.transmitter()) else {
            return ApReceived::Dropped(ApDrop::State);
        };
        let Some(body) = eapol(header) else {
            return ApReceived::Dropped(ApDrop::NotServed);
        };
        let (Network::Given(profile), place) = (&self.network, client.slot(&mut self.places))
        else {
            return ApReceived::Dropped(ApDrop::NotServing);
        };
        let Client::Handshaking(Handshaking {
            handshake, step, ..
        }) = &mut place.client
        else {
            // An authorized client's EAPOL asks nothing that is served: a
            // repeated Message 4 changes nothing, and no key is renewed.
            return ApReceived::Dropped(ApDrop::State);
        };
        let Some(pmk) = pairwise_master_key(handshake, profile) else {
            return ApReceived::Dropped(ApDrop::Handshake);
        };
        let Ok(frame) = OwnedEapolFrame::<
            { oer_protocols_ieee80211_core_security_rsn::DEFAULT_EAPOL_FRAME_CAPACITY },
        >::try_copy(RsnInterface::AccessPoint, header.transmitter(), body) else {
            return ApReceived::Dropped(ApDrop::Handshake);
        };
        match handshake.on_eapol(pmk, &frame, aes) {
            Ok(RsnApEapol::Keyed) => *step = Exchanging::WriteKey,
            Ok(RsnApEapol::Authorized) => place.authorize(now, self.config.policy.values()),
            Ok(RsnApEapol::SecurityIesMismatch) => place.leave(ApLeaveCause::SecurityMismatch),
            Ok(RsnApEapol::None) | Err(RsnApError::Rejected(_) | RsnApError::Engine(_)) => {
                return ApReceived::Dropped(ApDrop::Handshake);
            }
        }
        ApReceived::Taken
    }

    /// The place of the client `address`.
    fn client_of(&self, address: Eui48) -> Option<Index<CLIENTS>> {
        Index::every().into_iter().find(|client| {
            client
                .entry(&self.places)
                .client
                .peer()
                .is_some_and(|peer| peer.address.get() == address)
        })
    }

    fn say(&mut self, to: IndividualAddress, what: Say) -> ApReceived {
        if self.reply != Reply::None {
            return ApReceived::Dropped(ApDrop::ReplyBusy);
        }
        self.reply = Reply::Owed(to, what);
        ApReceived::Taken
    }

    /// The protection the present members require of every transmitter.
    ///
    /// A member without ERP-OFDM rates is non-ERP and requires ERP
    /// protection; Barker_Preamble_Mode follows a non-ERP member that cannot
    /// receive short preambles. A member without HT places the HT BSS in
    /// non-HT mixed mode; otherwise a 20 MHz member of a 40 MHz BSS selects
    /// 20 MHz protection. Overlapping legacy BSSs are not observed.
    pub fn bss_protection(&self) -> ApBssProtection {
        let mut non_erp_present = false;
        let mut barker_preamble = false;
        let mut non_ht_present = false;
        let mut twenty_mhz_only = false;
        let mut non_greenfield_present = false;
        for facts in self.places.iter().filter_map(|place| place.client.member()) {
            let non_erp = !facts.legacy_rate.is_ofdm();
            non_erp_present |= non_erp;
            barker_preamble |= non_erp && facts.preamble == DsssPreamble::Long;
            match facts.format {
                ClientFormat::NonHt => non_ht_present = true,
                ClientFormat::Ht(ht) => {
                    twenty_mhz_only |= !ht.supports_40_mhz();
                    non_greenfield_present |= !ht.supports_greenfield();
                }
            }
        }
        let wide = matches!(&self.network, Network::Given(profile)
            if profile.channel.width() != ChannelWidth::Mhz20);
        ApBssProtection {
            non_erp_present,
            erp: ErpProtection::new(
                ErpInformation::from_bytes([0])
                    .with_use_protection(non_erp_present)
                    .with_barker(barker_preamble),
            ),
            ht: HtOperationProtection {
                mode: if non_ht_present {
                    HtProtectionMode::NonHtMixed
                } else if wide && twenty_mhz_only {
                    HtProtectionMode::TwentyMhz
                } else {
                    HtProtectionMode::None
                },
                non_greenfield_present,
            },
        }
    }

    /// When the beacon is due on the owner's clock, while it is.
    fn beacon_due(&self) -> Option<Instant> {
        match (&self.run, self.tsf, self.beacon_air) {
            (Run::Serving(_), Tsf::Running { since, next }, BeaconAir::Quiet) => {
                Some(since.saturating_add(Duration::from_micros(next.as_micros())))
            }
            _ => None,
        }
    }

    /// When the machine next needs [`Self::poll_action`] without an input.
    /// What it owes now is not a deadline: poll it first.
    pub fn poll_deadline(&self) -> Option<Instant> {
        self.places
            .iter()
            .filter_map(|place| place.deadline())
            .chain(self.beacon_due())
            .min()
    }

    /// The next step at `now`, or `None` until an input or
    /// [`Self::poll_deadline`].
    ///
    /// The machine never owes for ever: each step it hands out moves what
    /// owed it to a state that waits, and a frame it could not make ends as
    /// one that did not go.
    #[must_use = "carry out the step before waiting"]
    pub fn poll_action(&mut self, now: Instant) -> Option<ApStep<'_, CLIENTS>> {
        let ready = loop {
            let owed = self.owes(now)?;
            if let Some(ready) = self.make(owed, now) {
                break ready;
            }
        };
        Some(match ready {
            Ready::Frame(encoded) => ApStep::Act(self.hand_out(encoded)),
            Ready::Act(action) => ApStep::Act(action),
            Ready::AskWaiting => ApStep::Ask(ApAsk::Waiting(AskWaiting { machine: self, now })),
            Ready::AskGroupNumber(client) => ApStep::Ask(ApAsk::GroupNumber(AskGroupNumber {
                machine: self,
                client,
                now,
            })),
            Ready::AskLastHeard(client) => ApStep::Ask(ApAsk::LastHeard(AskLastHeard {
                machine: self,
                client,
                now,
            })),
        })
    }

    /// What is owed first at `now`.
    fn owes(&mut self, now: Instant) -> Option<Owed<CLIENTS>> {
        match &self.run {
            Run::Idle | Run::Keying(_, Asked::Out) => return None,
            Run::Keying(_, Asked::Owed) => return Some(Owed::InstallGroupKey),
            Run::Opening(_) => return Some(Owed::Started),
            Run::Ended => return Some(Owed::Stopped),
            Run::Serving(_) => {
                if self.beacon_due().is_some_and(|due| due <= now) {
                    return Some(Owed::Beacon);
                }
                if self.group_window == GroupWindow::Owed {
                    return Some(Owed::GroupAfterBeacon);
                }
                let group = if self.places.iter().any(|place| {
                    matches!(&place.client, Client::Authorized(client)
                        if client.power == PowerState::Asleep)
                }) {
                    Carriage::Held
                } else {
                    Carriage::Carrying
                };
                if self.group != group {
                    return Some(Owed::Group(group));
                }
            }
            Run::Stopping(_) => {}
        }
        let policy = self.config.policy.values();
        for client in Index::every() {
            if let Some(owed) = client.slot(&mut self.places).owes(now, policy) {
                return Some(Owed::Client(client, owed));
            }
        }
        if let Reply::Owed(to, what) = self.reply {
            return Some(Owed::Reply(to, what));
        }
        if let Reply::Owed(to, ()) = self.probe {
            return Some(Owed::ProbeResponse(to));
        }
        if let Run::Stopping(key) = &self.run
            && self.beacon_air == BeaconAir::Quiet
            && self.reply == Reply::None
            && self.probe == Reply::None
            && self.places.iter().all(Place::vacant)
        {
            return match key {
                PortKey::None => {
                    self.run = Run::Ended;
                    Some(Owed::Stopped)
                }
                PortKey::Installed => Some(Owed::RemoveGroupKey),
                PortKey::Writing | PortKey::Removing => None,
            };
        }
        None
    }

    /// Make `owed` ready and record that it was handed out; `None` when its
    /// frame could not be made, which ends as a frame that did not go.
    fn make(&mut self, owed: Owed<CLIENTS>, now: Instant) -> Option<Ready<CLIENTS>> {
        let act = |action| Some(Ready::Act(action));
        match owed {
            Owed::InstallGroupKey => {
                let Run::Keying(key, asked) = &mut self.run else {
                    return None;
                };
                *asked = Asked::Out;
                act(ApAction::InstallGroupKey {
                    key_id: key.key_id(),
                    key: key.install_key(),
                })
            }
            Owed::RemoveGroupKey => {
                self.run = Run::Stopping(PortKey::Removing);
                act(ApAction::RemoveGroupKey)
            }
            Owed::Started => {
                self.run = match core::mem::replace(&mut self.run, Run::Idle) {
                    Run::Opening(key) => Run::Serving(key),
                    run @ (Run::Idle
                    | Run::Keying(..)
                    | Run::Serving(_)
                    | Run::Stopping(_)
                    | Run::Ended) => run,
                };
                act(ApAction::Notify(ApNotice::Started))
            }
            Owed::Stopped => {
                self.run = Run::Idle;
                act(ApAction::Notify(ApNotice::Stopped))
            }
            Owed::Beacon => Some(Ready::AskWaiting),
            Owed::Group(group) => {
                self.group = group;
                act(ApAction::Group(group))
            }
            Owed::GroupAfterBeacon => {
                self.group_window = GroupWindow::Shut;
                act(ApAction::GroupAfterBeacon)
            }
            Owed::Reply(to, what) => {
                self.reply = Reply::Out;
                let made = self.encode_reply(to, what);
                self.framed(
                    Heading {
                        tag: ApTxTag::Reply,
                        receiver: to.get(),
                        class: ApFrameClass::Management,
                        number: ApFrameNumber::Written,
                    },
                    made,
                    now,
                )
                .map(Ready::Frame)
            }
            Owed::ProbeResponse(to) => {
                self.probe = Reply::Out;
                let made = self.encode_probe_response(to, now);
                self.framed(
                    Heading {
                        tag: ApTxTag::ProbeResponse,
                        receiver: to.get(),
                        class: ApFrameClass::ProbeResponse,
                        number: ApFrameNumber::Written,
                    },
                    made,
                    now,
                )
                .map(Ready::Frame)
            }
            Owed::Client(client, owed) => self.make_client(client, owed, now),
        }
    }

    /// [`Self::make`] of what a client owes.
    fn make_client(
        &mut self,
        client: Index<CLIENTS>,
        owed: ClientOwes,
        now: Instant,
    ) -> Option<Ready<CLIENTS>> {
        let address = client.entry(&self.places).client.peer()?.address;
        let link = |link| Some(Ready::Act(ApAction::Link { client, link }));
        let ready = match owed {
            // The state moves when they are answered.
            ClientOwes::LastHeard => return Some(Ready::AskLastHeard(client)),
            ClientOwes::Message3 => return Some(Ready::AskGroupNumber(client)),
            ClientOwes::AuthenticationResponse => {
                let made = self.encode_authentication(address, StatusCode::SUCCESS);
                return self
                    .client_frame(
                        client,
                        owed,
                        client_heading(
                            client,
                            address,
                            ApFrameClass::Management,
                            ApFrameNumber::Written,
                        ),
                        made,
                        now,
                    )
                    .map(Ready::Frame);
            }
            ClientOwes::AssociationResponse => {
                let made = self.encode_association_response(client, address);
                return self
                    .client_frame(
                        client,
                        owed,
                        client_heading(
                            client,
                            address,
                            ApFrameClass::Management,
                            ApFrameNumber::Link,
                        ),
                        made,
                        now,
                    )
                    .map(Ready::Frame);
            }
            ClientOwes::Message1 => {
                let made = match &mut client.slot(&mut self.places).client {
                    Client::Handshaking(Handshaking { handshake, .. }) => {
                        match handshake.message() {
                            RsnApMessage::Message1(message) => message.build::<EAPOL_CAPACITY>(),
                            RsnApMessage::Message3(_) => None,
                        }
                    }
                    Client::Free
                    | Client::Authenticated(_)
                    | Client::Associating(_)
                    | Client::Authorized(_)
                    | Client::Leaving(_) => None,
                };
                let Some(message) = made else {
                    client
                        .slot(&mut self.places)
                        .leave(ApLeaveCause::Unbuildable);
                    return None;
                };
                let made = self.encode_eapol(address, &message);
                return self
                    .client_frame(
                        client,
                        owed,
                        client_heading(client, address, ApFrameClass::Eapol, ApFrameNumber::Link),
                        made,
                        now,
                    )
                    .map(Ready::Frame);
            }
            ClientOwes::Disassociation | ClientOwes::Deauthentication => {
                let Client::Leaving(leaving) = &client.entry(&self.places).client else {
                    return None;
                };
                let (kind, reason) = if owed == ClientOwes::Disassociation {
                    (
                        ApPeerDisconnectKind::Disassociation,
                        leaving.disassociation_reason(),
                    )
                } else {
                    (
                        ApPeerDisconnectKind::Deauthentication,
                        leaving.deauthentication_reason(),
                    )
                };
                let made = self.encode_disconnect(address, kind, reason);
                return self
                    .client_frame(
                        client,
                        owed,
                        client_heading(
                            client,
                            address,
                            ApFrameClass::Management,
                            ApFrameNumber::Written,
                        ),
                        made,
                        now,
                    )
                    .map(Ready::Frame);
            }
            ClientOwes::Link => {
                let (protection, facts) = match &client.entry(&self.places).client {
                    Client::Associating(Associating { facts, start, .. }) => (
                        match start {
                            Start::Open => LinkProtection::Open,
                            Start::Rsn(_) => LinkProtection::Ccmp,
                        },
                        *facts,
                    ),
                    Client::Free
                    | Client::Authenticated(_)
                    | Client::Handshaking(_)
                    | Client::Authorized(_)
                    | Client::Leaving(_) => return None,
                };
                link(ApLink::Make {
                    address,
                    protection,
                    facts,
                })
            }
            ClientOwes::Carry(carriage) => link(ApLink::Carry(carriage)),
            ClientOwes::EndLink => link(ApLink::End),
            ClientOwes::InstallKey => {
                let Client::Handshaking(Handshaking { handshake, .. }) =
                    &client.entry(&self.places).client
                else {
                    return None;
                };
                Some(Ready::Act(ApAction::InstallPairwiseKey {
                    client,
                    address,
                    key: handshake.ptk()?.install_key(),
                }))
            }
            ClientOwes::RemoveKey => Some(Ready::Act(ApAction::RemovePairwiseKey { client })),
            ClientOwes::Joined => Some(Ready::Act(ApAction::Notify(ApNotice::Joined {
                client,
                address,
            }))),
            ClientOwes::Left => {
                let Client::Leaving(Leaving { cause, .. }) = &client.entry(&self.places).client
                else {
                    return None;
                };
                Some(Ready::Act(ApAction::Notify(ApNotice::Left {
                    client,
                    address,
                    cause: *cause,
                })))
            }
        };
        client.slot(&mut self.places).went(owed);
        ready
    }

    /// A client's frame, `made` octets of it in the buffer: it is on its way
    /// from here.
    fn client_frame(
        &mut self,
        client: Index<CLIENTS>,
        owed: ClientOwes,
        heading: Heading<CLIENTS>,
        made: Option<usize>,
        now: Instant,
    ) -> Option<Encoded<CLIENTS>> {
        client.slot(&mut self.places).went(owed);
        self.framed(heading, made, now)
    }

    /// The frame of `heading`, already on its way by its state, `made` octets
    /// of it in the buffer. Every frame fits the buffer
    /// ([`AP_FRAME_CAPACITY`]); one that was not made ends here as not sent.
    fn framed(
        &mut self,
        heading: Heading<CLIENTS>,
        made: Option<usize>,
        now: Instant,
    ) -> Option<Encoded<CLIENTS>> {
        match made.map(Length::new) {
            Some(Ok(len)) => Some(Encoded { heading, len }),
            Some(Err(_)) | None => {
                self.frame_ended(heading.tag, ApFrameEnd::NotSent, now);
                None
            }
        }
    }

    fn hand_out(&mut self, encoded: Encoded<CLIENTS>) -> ApAction<'_, CLIENTS> {
        let Encoded {
            heading:
                Heading {
                    tag,
                    receiver,
                    class,
                    number,
                },
            len,
        } = encoded;
        ApAction::Transmit(ApTransmit {
            tag,
            receiver,
            class,
            number,
            bytes: len.prefix_mut(&mut self.frame.0),
        })
    }

    fn encode_probe_response(&mut self, to: IndividualAddress, now: Instant) -> Option<usize> {
        let tsf = match self.tsf {
            Tsf::Running { since, .. } => {
                TsfInstant::from_micros(now.saturating_duration_since(since).as_micros())
            }
            Tsf::Stopped => TsfInstant::EPOCH,
        };
        let sequence = self.sequence.take();
        probe::write_response(
            self.beacon.advertisement(),
            to.get(),
            sequence,
            tsf,
            &mut self.frame.0,
        )
        .ok()
    }

    fn encode_authentication(
        &mut self,
        to: IndividualAddress,
        status: StatusCode,
    ) -> Option<usize> {
        let sequence = self.sequence.take();
        write_open_authentication_response(
            &mut self.frame.0,
            self.config.address.get(),
            to.get(),
            status,
            sequence,
        )
        .ok()
    }

    fn encode_reply(&mut self, to: IndividualAddress, what: Say) -> Option<usize> {
        match what {
            Say::Authentication(status) => self.encode_authentication(to, status),
            Say::AssociationRefused(kind, status) => {
                let sequence = self.sequence.take();
                self.encode_association(
                    to,
                    kind,
                    ApAssociationAnswer::Refused(status),
                    sequence,
                    None,
                )
            }
            Say::Deauthentication(reason) => {
                self.encode_disconnect(to, ApPeerDisconnectKind::Deauthentication, reason)
            }
        }
    }

    fn encode_disconnect(
        &mut self,
        to: IndividualAddress,
        kind: ApPeerDisconnectKind,
        reason: ReasonCode,
    ) -> Option<usize> {
        let sequence = self.sequence.take();
        write_ap_peer_disconnect(
            &mut self.frame.0,
            self.config.address.get(),
            to.get(),
            kind,
            reason,
            sequence,
        )
        .ok()
    }

    /// The response of the accepted association of `client`, numbered by its
    /// link.
    fn encode_association_response(
        &mut self,
        client: Index<CLIENTS>,
        address: IndividualAddress,
    ) -> Option<usize> {
        let Client::Associating(Associating { kind, facts, .. }) =
            &client.entry(&self.places).client
        else {
            return None;
        };
        let (kind, ht) = (
            *kind,
            match facts.format {
                ClientFormat::NonHt => None,
                ClientFormat::Ht(ht) => Some(ht),
            },
        );
        self.encode_association(
            address,
            kind,
            ApAssociationAnswer::Accepted(association_id(client)),
            SequenceNumber::ZERO,
            ht,
        )
    }

    fn encode_association(
        &mut self,
        to: IndividualAddress,
        kind: ApAssociationKind,
        answer: ApAssociationAnswer,
        sequence: SequenceNumber,
        ht: Option<HtPeerCapabilities>,
    ) -> Option<usize> {
        let protection = self.bss_protection();
        let Network::Given(profile) = &self.network else {
            return None;
        };
        write_ht_association_response_frame_for_security(
            &self.config.advertisement,
            &mut self.frame.0,
            self.config.address.get(),
            to.get(),
            kind,
            answer,
            sequence,
            profile.channel,
            ht,
            profile.security.policy().advertisement(),
            protection,
        )
        .ok()
    }

    /// `message` as an unprotected data frame, numbered by its link.
    fn encode_eapol(
        &mut self,
        to: IndividualAddress,
        message: &RsnTxFrame<EAPOL_CAPACITY>,
    ) -> Option<usize> {
        ApDataFrame {
            access_point: self.config.address.get(),
            destination: to.get(),
            sequence_number: SequenceNumber::ZERO,
            ether_type: EtherType::EAPOL,
            payload: message.as_bytes(),
        }
        .encode(&mut self.frame.0)
        .ok()
    }
}

/// What an association request says of its sender, as the wire gives it.
struct AssociationOffer {
    rate_500kbps: u8,
    ht: Option<HtPeerCapabilities>,
    qos: PeerQos,
    preamble: DsssPreamble,
}

impl AssociationOffer {
    /// The facts of the client; `None` when it shares no legacy rate.
    fn facts(&self) -> Option<ClientFacts> {
        Some(ClientFacts {
            legacy_rate: match self.rate_500kbps {
                108.. => LegacyRate::Ofdm54M,
                96.. => LegacyRate::Ofdm48M,
                72.. => LegacyRate::Ofdm36M,
                48.. => LegacyRate::Ofdm24M,
                36.. => LegacyRate::Ofdm18M,
                24.. => LegacyRate::Ofdm12M,
                22..=23 => LegacyRate::Cck11M(self.preamble),
                18.. => LegacyRate::Ofdm9M,
                12.. => LegacyRate::Ofdm6M,
                11 => LegacyRate::Cck5M5(self.preamble),
                4.. => LegacyRate::Dsss2M(self.preamble),
                2.. => LegacyRate::Dsss1M,
                0..=1 => return None,
            },
            preamble: self.preamble,
            format: match self.ht {
                None => ClientFormat::NonHt,
                Some(ht) => ClientFormat::Ht(ht),
            },
            qos: self.qos,
        })
    }
}

/// A frame of `client`'s place.
const fn client_heading<const CLIENTS: usize>(
    client: Index<CLIENTS>,
    address: IndividualAddress,
    class: ApFrameClass,
    number: ApFrameNumber,
) -> Heading<CLIENTS> {
    Heading {
        tag: ApTxTag::Client(client),
        receiver: address.get(),
        class,
        number,
    }
}

/// The association identifier of a client's place.
const fn association_id<const CLIENTS: usize>(client: Index<CLIENTS>) -> AssociationId {
    AssociationId::of_place(client.to_u8())
}

/// The key `handshake` stands on, lent for a step: its suite says whose it
/// is, and the client holds no copy.
const fn pairwise_master_key<'p, const CLIENTS: usize>(
    handshake: &RsnApHandshake,
    profile: &'p ApProfile<CLIENTS>,
) -> Option<&'p Pmk> {
    match (handshake.akm(), &profile.security) {
        (Akm::Psk, ApSecurity::Wpa2Personal { pmk }) => Some(pmk),
        (Akm::Psk | Akm::PskSha256 | Akm::Sae, _) => None,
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
    /// does: the beacon that says so. `None` when it cannot be made; poll the
    /// machine again.
    pub fn answer(
        self,
        clients: impl Fn(Index<CLIENTS>) -> BufferedTraffic,
        group: BufferedTraffic,
    ) -> Option<ApAction<'a, CLIENTS>> {
        let Self { machine, now } = self;
        let Tsf::Running { since, next } = machine.tsf else {
            return None;
        };
        let tsf = Instant::from_micros(now.saturating_duration_since(since).as_micros());
        // A late beacon moves no later one: the schedule is the TSF's. Past
        // the end of time no beacon is due.
        machine.tsf = match next_tbtt(next, machine.beacon.interval(), tsf) {
            Some(next) => Tsf::Running { since, next },
            None => Tsf::Stopped,
        };
        let until = machine.beacon_due().unwrap_or(now);
        let sequence = machine.sequence.take();
        let AccessPoint {
            beacon,
            places,
            frame: FrameBuffer(buffer),
            ..
        } = machine;
        let waiting = Index::every().into_iter().filter(|client| {
            matches!(&client.entry(places).client, Client::Authorized(authorized)
                if authorized.power == PowerState::Asleep)
                && clients(*client) == BufferedTraffic::Buffered
        });
        let made = beacon.frame(tsf, sequence, waiting.map(association_id), group)?;
        let announced = made.group;
        let len = oer_portable_bounded::copy(buffer, made.bytes);
        machine.beacon_air = BeaconAir::Out(announced);
        let heading = Heading {
            tag: ApTxTag::Beacon,
            receiver: Eui48::BROADCAST,
            class: ApFrameClass::Beacon { until },
            number: ApFrameNumber::Written,
        };
        let encoded = machine.framed(heading, Some(len), now)?;
        Some(machine.hand_out(encoded))
    }
}

impl<'a, const CLIENTS: usize> AskGroupNumber<'a, CLIENTS> {
    /// The client whose Message 3 goes.
    pub const fn client(&self) -> Index<CLIENTS> {
        self.client
    }

    /// `last` is the last packet number the group key handed out: Message 3
    /// with it as its Key RSC, wrapped and signed on `aes`. `None` when it
    /// was not built; poll the machine again.
    pub fn answer<E: Aes128Engine>(
        self,
        last: CcmpPacketNumber,
        aes: &mut E,
    ) -> Option<ApAction<'a, CLIENTS>> {
        let Self {
            machine,
            client,
            now,
        } = self;
        let address = client.entry(&machine.places).client.peer()?.address;
        let made = machine.build_message3(client, last, aes);
        let place = client.slot(&mut machine.places);
        let message = match made {
            Ok(message) => message,
            // It ends as a frame that did not go: its window opens, and the
            // next attempt builds it again.
            Err(RsnApUnbuilt::Engine(_)) => {
                place.went(ClientOwes::Message3);
                place.frame_ended(ApFrameEnd::NotSent, now, machine.config.policy.values());
                return None;
            }
            Err(RsnApUnbuilt::ReplayCounterSpent | RsnApUnbuilt::KeyData) => {
                place.leave(ApLeaveCause::Unbuildable);
                return None;
            }
        };
        let made = machine.encode_eapol(address, &message);
        let heading = client_heading(client, address, ApFrameClass::Eapol, ApFrameNumber::Link);
        let encoded = machine.client_frame(client, ClientOwes::Message3, heading, made, now)?;
        Some(machine.hand_out(encoded))
    }
}

impl<const CLIENTS: usize> AccessPoint<CLIENTS> {
    fn build_message3<E: Aes128Engine>(
        &mut self,
        client: Index<CLIENTS>,
        last: CcmpPacketNumber,
        aes: &mut E,
    ) -> Result<RsnTxFrame<EAPOL_CAPACITY>, RsnApUnbuilt<E::Stop>> {
        // A keyed client's handshake runs only on a served, protected
        // network.
        let (
            Network::Given(profile),
            Run::Serving(GroupKey::Installed(gtk)),
            Client::Handshaking(Handshaking { handshake, .. }),
        ) = (
            &self.network,
            &self.run,
            &mut client.slot(&mut self.places).client,
        )
        else {
            return Err(RsnApUnbuilt::KeyData);
        };
        let RsnApMessage::Message3(message) = handshake.message() else {
            return Err(RsnApUnbuilt::KeyData);
        };
        let elements = profile.security.policy().advertisement().rsne;
        let key_data = RsnPlainKeyData::<RSN_PLAIN_KEY_DATA_CAPACITY>::build(elements, gtk, None)?;
        message.build(
            &Message3Material {
                key_data: &key_data,
                group_packet_number: last,
            },
            aes,
        )
    }
}

impl<const CLIENTS: usize> AskLastHeard<'_, CLIENTS> {
    /// The client asked after.
    pub const fn client(&self) -> Index<CLIENTS> {
        self.client
    }

    /// The client's last frame came at `at`: it stays, or it leaves for its
    /// inactivity. Poll the machine again.
    pub fn answer(self, at: Instant) {
        let Self {
            machine,
            client,
            now,
        } = self;
        client
            .slot(&mut machine.places)
            .heard(at, now, machine.config.policy.values());
    }
}

#[cfg(test)]
mod tests;
