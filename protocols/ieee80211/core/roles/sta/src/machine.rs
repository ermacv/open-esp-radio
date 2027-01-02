//! The station: one sans-IO machine for the whole lifecycle of an
//! infrastructure station, from its scan to its disconnect.
//!
//! The machine takes the port's events, the channel arbiter's answers and
//! notices, its commands and time as [`StaInput`] values, and leaves what
//! the port and the arbiter must do as [`StaAction`] values, in their own
//! terms (`oer-protocols-ieee80211-contracts-lower-mac`, `oer-protocols-ieee80211-core-arbiter`): a thin
//! service loop feeds it and carries its actions out, and holds no logic
//! of its own:
//!
//! ```text
//! loop {
//!     select(phase.next_event(), timer(deadline), commands)
//!     station.input(now, input)
//!     while let Some(action) = station.poll_action(now) { carry it out }
//! }
//! ```
//!
//! # Types
//!
//! The machine is generic over the types of its values ([`StaTypes`]): the
//! arbiter's path, the brand of the station's own command credits, the ticket and the block of its
//! commands to the engine, and the port's evidence of a received frame. It encodes each frame in
//! the block and gives it to the engine ([`StaAction::Command`]); the frame's end brings the block
//! back ([`StaInput::Ended`]). What it says of its link, its keys, its receive rule, its HE state
//! and where it is are commands too, each with one end; it waits for no other word of the engine's.
//! Management requests use the configured station address as transmitter;
//! the selected BSSID identifies the receiver and the BSS.
//!
//! The station has one block: a frame waits for the end of the one before it, which ends by its own
//! time at the latest.
//! Its keys go to the engine with the frame that they go with (`courier::With`): those of the first
//! handshake before its Message 4, those of a renewal as its Message 4 is delivered, a group key
//! before the answer to its message. So a key is with the engine from its frame on, and ends with the
//! link. A leave ends with the interface empty ([`StationCommand::Stop`]).
//!
//! # Channels
//!
//! The station never changes the port's channel: it asks the arbiter for a
//! lease of each channel it needs, inside [`Station::poll_action`], which is lent
//! the arbiter and is the one place where it asks. It listens and transmits
//! there only between the lease's start and its end, and gives it back. Beside an access point, its scan goes in absences. A
//! scan the application asked for ends with a partial result after
//! [`StaConfig::skipped_absences`] consecutive cancelled leases. Among the
//! network's access points, one on the channel of the access point beside
//! the station wins within [`StaConfig::access_point_margin`] of the
//! strongest, so a join rarely moves that access point ([follow
//! decision]).
//!
//! A connected station's background scan visits each other channel in an
//! absence announced with a Null (PM=1), and its network's own channel
//! without one: it widens its receive rules to the other networks'
//! management frames for the dwell, then narrows them again and waits until
//! that is done. The engine writes the Nulls ([`StationCommand::Is`]).
//!
//! A link of 40 MHz whose access point takes the reports looks for the networks that overlap it
//! (`overlap`), one short absence at a time, and nobody asks for it. An absence of it that is under way
//! goes before a background scan.
//!
//! # States
//!
//! Its state is an enum whose variants hold their own types. Transitions
//! borrow the resident phase and return a replacement description. Established
//! state and its RSN exchange are constructed in place and remain there across
//! D4 confirmation, inputs and actions. Each state names the action it owes,
//! so [`Station::poll_action`] hands it out and moves to the state that
//! awaits its end: there is no queue of actions to overflow.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule;
use oer_protocols_ieee80211_contracts_lower_mac::{LinkMetric, SignalMetadata};
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::management::AidField;
use oer_protocols_ieee80211_wire::management::ReasonCodeField;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::status::ReasonCode;
use oer_protocols_ieee80211_wire::status::StatusCode;

use crate::events::{ConnectStep, ScanOutcome, StaEvent};
use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_values_bounded::{Member, Set};
use oer_portable_values_power::{Dbm, Decibels};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ActiveChannel, FrameRoom, HeBssColor, Ieee80211Capabilities, InstanceChannel,
    InterfaceProtection, ManagementTxPlan, PhyFormat, RxEvidence, RxMetadata,
    Station as StationRole, StationHe, StationReceive, SupportedEdca, SupportedFilter,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_arbiter::{
    Arbiter, InTheWay, LeaveReason, NoRun, NotThere, Refusal, SleepEnd, StationNotice,
    StationPlaces, UpstreamFact,
};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryMatch;
use oer_protocols_ieee80211_core_security_rsn::{
    EapolKeyFrame, Pmk,
    announced::AnnouncedParameters,
    frames::{RsnFrameError, RsnSigned, RsnUnwritten},
    keys::{RsnKeyInstall, RsnKeyKind},
    nonce::SupplicantNonce,
    sae::station::{SaeComputing, StationAsker},
    sae::{SaePasswordIdentifier, computation::SaeStationCredential},
    supplicant::{
        RsnConnectedMessage3, RsnConnectedSupplicant, RsnConnectedSupplicantError,
        RsnGroupKeyInstallRequest, RsnPairwiseKeys, RsnStaAnswer, RsnStaAssociation,
        RsnStaConnected, RsnStaDeadlineEvent, RsnStaEapol, RsnStaEnd, RsnStaError, RsnStaHandshake,
        RsnStaResponseDeadline, RsnStaResponseWait, RsnSupplicantAssociation,
    },
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    BlockAckAdmission, Negotiator, RequestEnd, TxBlockAckPolicy,
};
use oer_protocols_ieee80211_core_upper_mac::management::management_rate;
use oer_protocols_ieee80211_core_upper_mac::management::{broadcast, unicast};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
use oer_protocols_ieee80211_core_upper_mac::qos::AcAdmission;
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::action::ActionCategory;
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::channel::{Band, Channel, ChannelWidth, Ghz2_4Primary};
use oer_protocols_ieee80211_wire::channel_switch::{
    ChannelSwitch, ChannelSwitchMode, SupportedOperatingClasses, parse_channel_switch_action,
};
use oer_protocols_ieee80211_wire::coexistence::{BssCoexistence, Coexistence};
use oer_protocols_ieee80211_wire::color_change::ColorChange;
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::{FrameProtection, ManagementSubtype};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::network_power::NetworkPower;
use oer_protocols_ieee80211_wire::phy::{LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::rates::{AdvertisedRate, SupportedRate};
use oer_protocols_ieee80211_wire::spectrum::{
    DialogToken, LinkMargin, MEASUREMENT_REPORTS_CAPACITY, MeasurementReports, SpectrumRequest,
    SupportedChannels, least_signal, tpc_report,
};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::transition::{transition_refusal, transition_request};
use oer_protocols_ieee80211_wire::tsf::TsfInstant;
use {
    crate::{
        scan::{BssObservation, Overriding, ScanRoom, ScanTable},
        security::{SaeMethods, StaSecurityError, StaSecurityPolicy, select_association_rsn},
    },
    oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy,
    oer_protocols_ieee80211_wire::{
        data::DataLinkEnds,
        management::{MANAGEMENT_HEADER_LEN, MAX_SSID_LEN, ProbeRequest},
        multiple_bssid::NamedBss,
        rates::MembershipSelector,
        scan::JoinRecord,
        security::{AssociationAkm, AssociationSecurity, LinkSecurity, RsnAssociation, SaePwe},
        sequence::SequenceNumber,
        station::{
            AssociationCapabilities, AssociationRequest, HeUlMuPowerCapability,
            OpenAuthenticationRequest, SelectedRsn, StaManagementFrame, StaManagementSubtype,
            StaPowerCapability,
        },
        station_beacon::{HeOperationSaid, HtOperationSaid, StaBeaconFrame, parse_sta_beacon},
        station_power_save::StaPowerManagement,
    },
};

use crate::association::{
    NotNegotiated, StaAssociatedPeer, StaAssociatedPeerError, StaHePeer, StaHePower, StaPhyRequest,
    erp_protection, negotiate,
};
use crate::epoch::{LinkEpoch, LinkEpochs};
use crate::join::sae::{StaSaeAuthentication, StaSaeEvent, StaSaeFailure, StaSaeMethod};
use crate::link_monitor::{LinkDue, LinkWatch, ProbeGoes, ProbeTo};
use crate::overlap::{self, Overlaps, REPORT_CAPACITY, Visited};
use crate::policy::{StaPolicy, UnmetHe};
use crate::receive::{Management, Received, observe_scan};
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee80211_core_datapath::engine::{
    Done as DataDone, EmptyLinkRoom, FrameClass, FrameEnd, FrameGoes, FrameOrder, GroupWord, Idles,
    LetGo, LinkFacts, LinkRoom, NewKey, SaysHow, StationCommand, StationEnd, StationIs, Unsent,
    Watched,
};
use oer_protocols_ieee80211_core_datapath::quiet::QuietInterval;
use oer_protocols_ieee80211_core_security_rsn::pmksa::{Pmksa, PmksaCache};
use quiet::{NetworkClock, Owes, Quiets, Said, Silence};

/// The station's PMKSA cache: per access point and SSID.
type StaPmksaCache = PmksaCache<Bssid, heapless::Vec<u8, MAX_SSID_LEN>>;
use crate::request::{PowerSave, Sleeps, StationListenInterval};
use oer_protocols_radio_contracts_installation::PoolPath;
mod beacons;
mod block_ack;
mod commands;
mod courier;
mod doze;
mod group_keys;
mod management;
mod quiet;
mod rights;
mod waiting_keys;
use crate::power_save::{NullOutcome, PowerSaveDecision, PowerSaveView};
use beacons::Believed;
pub use beacons::{BeaconContradiction, BeaconRefusal, BeaconRefusals, BeaconsStand};
use block_ack::SendRoom;
use commands::Commands;
pub use commands::{
    BackgroundScanEnd, CommandRefusal, ConnectCommand, DisconnectCommand, OfALink, ScanCommand,
    StaCommandCredit, StaCommandCredits, StaCommandOutcome, StaCommandPermission,
    StaCommandRefused, StaCommandTerminal, StaRequest,
};
use courier::{Brings, Command, Courier, Ended, NotMade, With};
pub use courier::{PermitsAt, StationPermits};
pub use doze::{Awake, KeepsAwake, MissedBeacon};
use doze::{Doze, Next, Sleeper, Until};
use group_keys::GroupKeys;
use management::{ManagementEvent, ManagementProtection, SaQueryUnanswered};
pub use quiet::AirStands;
use rights::{AbsenceRight, Asked, Gives, LeaseRight};
use waiting_keys::{Arrived, Kind, Place, WaitingKeys};

use crate::join::{
    association::{StaAssociationEvent, StaAssociationFailure, StaAssociationRuntime},
    authentication::{StaAuthenticationEvent, StaAuthenticationFailure, StaOpenAuthentication},
};

/// A refusal before admission, delivered by the service to the owning machine.
/// It is not a radio terminal and never updates transmission statistics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxRefusal {
    /// The link it goes by ended, or there is none.
    LinkChanged,
    /// The network's basic rates have none that its channel carries.
    NoRate,
    /// Its key is gone, or has no packet number left.
    NoKey,
}

/// The types of a station's values: what it shares with its arbiter and
/// its application and its engine, and what the port tells of a frame.
pub trait StaTypes {
    /// Component owning the station's channel arbiter and lease admission.
    type ArbiterPath: PoolPath;
    /// Installation component owning this interface's command credits.
    type ConfigurationPath: PoolPath;
    /// The ticket that a command to the engine goes with, and its end brings back.
    type Ticket;
    /// The buffer that the port lent for the station's frames.
    type Block: FrameRoom;
    /// The right to ask the curve's engine: spent by an operation, and back with its completion.
    type Curve;
    /// The metadata the port gives a received frame: with its signal over the noise floor, from
    /// which the rates of a link start.
    type RxMeta: SignalMetadata;
}

/// The network one connection joins: its SSID and how it protects its link.
/// A Connect is given it ([`Station::connect`]), and the station keeps a copy of
/// its own until one of another network; secrets erase themselves on drop.
pub struct StaProfile<K> {
    /// The network's SSID.
    pub ssid: heapless::Vec<u8, MAX_SSID_LEN>,
    /// How the network protects its link.
    pub security: StaSecurity,
    /// What the station asks this network's access points for: the formats
    /// it admits and its widest width; a 40 MHz join takes one of the
    /// configuration's wide channels.
    pub phy: StaPhyRequest<K>,
}

impl<K> core::fmt::Debug for StaProfile<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StaProfile")
            .field("ssid", &self.ssid)
            .field("policy", &self.security.policy())
            .field("phy", &self.phy)
            .finish_non_exhaustive()
    }
}

impl<K> StaProfile<K> {
    /// A second owner of the same, with its secrets.
    pub fn duplicate(&self) -> Self {
        Self {
            ssid: self.ssid.clone(),
            security: self.security.duplicate(),
            phy: self.phy,
        }
    }

    /// Whether `other` names the same network: the name, its protection with the secrets, which are compared in constant
    /// time, and the request.
    pub fn is(&self, other: &Self) -> bool {
        self.ssid == other.ssid && self.security.is(&other.security) && self.phy == other.phy
    }
}

/// The network that the station knows: that of its last Connect.
struct Known<K> {
    profile: StaProfile<K>,
    transition: PersonalTransition,
}

impl<K> Known<K> {
    /// Whether `network` is the one that this was made of. One whose transition is over has its pre-shared key no more, and
    /// of the same password it is the same network, so a Connect to it does not bring that key back.
    fn is(&self, network: &StaProfile<K>) -> bool {
        match (self.transition, &self.profile.security, &network.security) {
            (
                PersonalTransition::Over,
                StaSecurity::Wpa3 { credential },
                StaSecurity::Wpa2AndWpa3 {
                    credential: given, ..
                }
                | StaSecurity::Wpa3 { credential: given },
            ) => {
                self.profile.ssid == network.ssid
                    && credential.is(given)
                    && self.profile.phy == network.phy
            }
            (PersonalTransition::Over | PersonalTransition::Unsaid, _, _) => {
                self.profile.is(network)
            }
        }
    }
}

/// Which network a Connect was given, by what the station knew.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GivenNetwork {
    /// The one of the last Connect: what the station learnt of it holds.
    TheSame,
    /// Another, or the first.
    Another,
}

/// How the station protects its link.
pub enum StaSecurity {
    /// An open network.
    Open,
    /// By the pre-shared key alone: SAE is never taken.
    Wpa2 { pmk: Pmk },
    /// By either: the password with its token for the network's name is SAE's, the PMK is the
    /// pre-shared key's, and both are derived before the profile is given. SAE is taken wherever the
    /// access point offers it.
    Wpa2AndWpa3 {
        credential: SaeStationCredential,
        pmk: Pmk,
    },
    /// By SAE alone, over protected management frames: an access point that has only a pre-shared key
    /// is not joined.
    Wpa3 { credential: SaeStationCredential },
}

impl StaSecurity {
    fn duplicate(&self) -> Self {
        match self {
            Self::Open => Self::Open,
            Self::Wpa2 { pmk } => Self::Wpa2 {
                pmk: pmk.duplicate(),
            },
            Self::Wpa2AndWpa3 { credential, pmk } => Self::Wpa2AndWpa3 {
                credential: credential.duplicate(),
                pmk: pmk.duplicate(),
            },
            Self::Wpa3 { credential } => Self::Wpa3 {
                credential: credential.duplicate(),
            },
        }
    }

    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Open, Self::Open) => true,
            (Self::Wpa2 { pmk }, Self::Wpa2 { pmk: another }) => pmk.is(another),
            (
                Self::Wpa2AndWpa3 { credential, pmk },
                Self::Wpa2AndWpa3 {
                    credential: others,
                    pmk: another,
                },
            ) => credential.is(others) && pmk.is(another),
            (Self::Wpa3 { credential }, Self::Wpa3 { credential: others }) => credential.is(others),
            (Self::Open | Self::Wpa2 { .. } | Self::Wpa2AndWpa3 { .. } | Self::Wpa3 { .. }, _) => {
                false
            }
        }
    }

    /// The security policy the scan selects and the join associates with.
    pub const fn policy(&self) -> StaSecurityPolicy {
        const fn methods(credential: &SaeStationCredential) -> SaeMethods {
            match credential.identifier {
                Some(_) => SaeMethods::HashToElement,
                None => SaeMethods::Either,
            }
        }
        match self {
            Self::Open => StaSecurityPolicy::Open,
            Self::Wpa2 { .. } => StaSecurityPolicy::Wpa2,
            Self::Wpa2AndWpa3 { credential, .. } => {
                StaSecurityPolicy::Wpa2AndWpa3(methods(credential))
            }
            Self::Wpa3 { credential } => StaSecurityPolicy::Wpa3(methods(credential)),
        }
    }
}

/// What the application asks of the station.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaCommand {
    /// Connect to the configured network.
    Connect,
    /// Leave the network and stay idle.
    Disconnect,
    /// Scan the channel list while connected.
    BackgroundScan,
}

/// One input of the station.
pub enum StaInput<'id, T: StaTypes, C: InstanceChannel> {
    /// A deadline the station named passed.
    Tick,
    /// A command that the station gave ended, and its ticket came back.
    Ended(StationEnd<T::Ticket, T::Block, C::Caps>),
    /// A notice of the arbiter.
    Arbiter(StationNotice<'id, C, T::ArbiterPath>),
}

/// What a connect's scan covered: every channel, or it ended early after
/// cancelled absences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanCoverage {
    Complete,
    Partial,
}

/// One action of the station, which the service carries out at once.
#[must_use = "carry out the action"]
pub enum StaAction<'a, 'id, T: StaTypes, C: InstanceChannel> {
    /// Give the engine this command ([`StaInput::Ended`] follows).
    Command(StationCommand<T::Ticket, T::Block, C::Caps>),
    /// Start an operation of the join's SAE exchange on the curve engine
    /// ([`Station::computed`] follows). The right to ask goes with it: one is out at a time.
    Compute(Operation<'a, StationAsker>, T::Curve),
    /// The station associated with `Peer`: the rates of its frames start
    /// from what the association made known, the handshake's EAPOL
    /// included. A [`StaNotice::Disconnected`] ends it.
    Associated(Peer),
    /// Tell the application what happened.
    Notify(StaNotice),
    /// Return one accepted application's request and its final outcome.
    CommandCompleted(StaCommandTerminal<'id, T::ConfigurationPath>),
}

/// The identity of one station frame: the connection it was made in and
/// what it is for. No frame parsing or current-state guess assigns an end
/// to a handshake, power transition or link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StaTxTag {
    epoch: LinkEpoch,
    purpose: TxPurpose,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TxPurpose {
    Probe,
    Authentication,
    SaeAuthentication,
    Association,
    HandshakeResponse,
    HandshakeLast,
    Deauthentication(Ends),
    Connected(Sending),
}

/// What a Deauthentication of the station's ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ends {
    /// The link, under whose key it goes.
    Link,
    /// Nothing: the link ended before it, or there was none.
    Nothing,
}

/// A frame refused by admission or by the authenticated RSN protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaRxError<S> {
    Frame(oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason),
    Security(RsnConnectedSupplicantError<S>),
    /// An engine stopped as a scanned access point's parameters were digested: the scan keeps what it had
    /// of it, and takes the next of its frames.
    Engine(S),
}

impl<S> From<oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason> for StaRxError<S> {
    fn from(reason: oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason) -> Self {
        Self::Frame(reason)
    }
}

impl<S> From<RsnConnectedSupplicantError<S>> for StaRxError<S> {
    fn from(reason: RsnConnectedSupplicantError<S>) -> Self {
        Self::Security(reason)
    }
}

/// What the station tells the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaNotice {
    /// The station is connected to `bssid` on `channel` in `phy`.
    Connected {
        /// The access point.
        bssid: Bssid,
        /// Its primary channel number.
        channel: Channel,
        /// The PHY the station associated in.
        phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode,
        /// How the link is protected.
        security: LinkSecurity,
    },
    /// The network of the link says that each of its access points has WPA3
    /// ([`PersonalTransition::Over`]). The station takes its pre-shared key no more: from now on its
    /// profile is [`StaSecurity::Wpa3`], until the next is given.
    TransitionOver,
    /// The network of the link has its channel so; until the first word of a link it is [`AirStands::Open`].
    Air(AirStands),
    /// The beacons of the link are read so from now on; until the first word of a link they are
    /// [`BeaconsStand::Open`]. It is said once as a silence without a proven one has gone by, and once as one is
    /// proven again.
    Beacons(BeaconsStand),
    /// The station left its network, or failed to join one.
    Disconnected(StaDisconnectReason),
}

/// Why the station is not connected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaDisconnectReason {
    /// A required frame was refused before admission.
    TransmitRefused(TxRefusal),
    /// The application asked it to leave.
    Requested,
    /// No access point of the network answered the scan, which covered
    /// every channel or ended early after cancelled absences.
    NotFound { scan: ScanCoverage },
    /// Access points of the network answered, and none offers a format the
    /// profile's request admits; `scan` as for [`Self::NotFound`].
    NoAdmittedFormat { scan: ScanCoverage },
    /// Access points of the network answered, and one of them asks this of its members, which the station
    /// does not meet or does not know ([`NotNegotiated::NotAMember`]).
    NotAMember {
        asked: MembershipSelector,
        scan: ScanCoverage,
    },
    /// As [`Self::NoAdmittedFormat`], and one of them offers HE without HT
    /// Capabilities ([`NotNegotiated::HeWithoutHtCapabilities`]).
    HeWithoutHtCapabilities { scan: ScanCoverage },
    /// Access points of the network answered, none was joined, and one of them has SAE without hash to element, which a
    /// password with an identifier needs (IEEE Std 802.11-2024, 12.4.4.2.3). The password itself was not tried.
    NoHashToElement { scan: ScanCoverage },
    /// The arbiter did not let the station on a channel.
    Refused(Refusal),
    /// The arbiter told the station to leave its network.
    Arbiter(LeaveReason),
    /// The access point refused or never answered the authentication.
    AuthenticationFailed,
    /// The selected SAE exchange ended with its concrete cause.
    Sae(StaSaeFailure),
    /// The access point refused or never answered the association, or it has no rate that
    /// the station sends on their channel.
    AssociationFailed,
    /// The access point answered an HE20 request without setting up the HE
    /// association: its Association Response lacks, repeats or malforms an
    /// HE element, or no longer admits HE20. The station keeps no other
    /// link in its place.
    HeNotGranted,
    /// The access point answered an HT request without HT Capabilities, and the profile's request
    /// admits no non-HT link.
    HtNotGranted,
    /// The access point's EDCA set in its Association Response contradicts
    /// itself (an ECWmin above its ECWmax) or holds an AIFSN or a TXOP limit
    /// past the interface's ([`SupportedEdca::received`]): the station sends
    /// nothing in that BSS.
    UnsupportedEdca,
    /// The access point deauthenticated or disassociated the station.
    Peer {
        /// The reason code it gave.
        reason_code: ReasonCode,
    },
    /// The BSS's admission control closes every access category, so the
    /// station's EAPOL has none to contend in.
    NoAdmittedAccessCategory,
    /// The four-way handshake, or a group key's handshake, failed or timed
    /// out.
    HandshakeFailed,
    /// The source of random octets gave none for a nonce of a handshake or for the number of an SA
    /// Query. The Commit of an SAE exchange says so itself ([`StaSaeFailure::NoRandom`]).
    NoRandom,
    /// The peer did not confirm its protected association within SA Query timeout.
    SaQueryTimeout,
    /// Nothing was heard of the access point any more, and it answered no probe ([`StaLinkPolicy`]).
    Lost,
    /// The same, and since the last beacon that the access point's key proved so many came in its name that it did
    /// not.
    BeaconsRefused(BeaconRefusals),
    /// The first beacon that verified says otherwise than the open frames by which the station joined.
    BeaconContradicts(BeaconContradiction),
}

impl StaDisconnectReason {
    /// Whether the key that an SAE exchange with the access point made is forgotten with a link that ends
    /// so: the access point may not know it any more, and the next join makes another.
    ///
    /// SOURCE: ESP-IDF 4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d
    /// `components/wpa_supplicant/esp_supplicant/src/esp_wpa_main.c` (`wpa_sta_disconnected_cb`): the
    /// access point's farewell with 2, 6, 7, 15, 49, 50 or 51, a failed authentication, association or
    /// handshake. A lost beacon is not among them.
    const fn forgets_the_key(self) -> bool {
        match self {
            Self::AuthenticationFailed | Self::AssociationFailed | Self::HandshakeFailed => true,
            Self::Peer { reason_code } => matches!(
                reason_code,
                ReasonCode::PREVIOUS_AUTHENTICATION_INVALID
                    | ReasonCode::INVALID_CLASS2_FRAME
                    | ReasonCode::INVALID_CLASS3_FRAME
                    | ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT
                    | ReasonCode::INVALID_PMKID
                    | ReasonCode::INVALID_MDE
                    | ReasonCode::INVALID_FTE
            ),
            Self::TransmitRefused(_)
            | Self::Requested
            | Self::NotFound { .. }
            | Self::NoAdmittedFormat { .. }
            | Self::NotAMember { .. }
            | Self::HeWithoutHtCapabilities { .. }
            | Self::NoHashToElement { .. }
            | Self::Refused(_)
            | Self::Arbiter(_)
            | Self::Sae(_)
            | Self::HeNotGranted
            | Self::HtNotGranted
            | Self::UnsupportedEdca
            | Self::NoAdmittedAccessCategory
            | Self::NoRandom
            | Self::SaQueryTimeout
            | Self::Lost
            | Self::BeaconsRefused(_)
            | Self::BeaconContradicts(_) => false,
        }
    }
}

/// The BSSs a scan keeps at most.
const SCAN_CAPACITY: usize = 16;

/// What a step of the station is lent: the engines by which it computes, AES-128's and the hashes', and
/// the source of its nonces.
///
/// An engine that stops fails the operation as a handled error: an unwrap like corrupted key data, a
/// received management frame like one that does not verify, an SAE exchange by the engine
/// ([`StaSaeFailure::EngineStopped`]). A draw that the source refuses ends what needed it
/// ([`StaDisconnectReason::NoRandom`]).
pub struct StaLent<'l, E, R> {
    pub engines: &'l mut E,
    pub random: &'l mut R,
}

/// The longest frame that the station's machine encodes, without its FCS: the least that the block of its
/// frames holds.
pub const STA_FRAME_CAPACITY: usize = {
    use crate::join::sae::STA_SAE_BODY_CAPACITY;
    use oer_protocols_ieee80211_core_security_rsn::frames::RSN_ASSOC_SECURITY_IES_CAPACITY;
    use oer_protocols_ieee80211_wire::{
        ccmp::CCMP_HEADER_LEN,
        data::{IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN},
        management::{AuthenticationFields, MANAGEMENT_HEADER_LEN},
        station::ASSOCIATION_REQUEST_CAPACITY,
    };
    /// The IEEE 802.1X header and the EAPOL-Key fields before the Key Data
    /// (IEEE Std 802.11-2024, 12.7.2, with a 16-octet MIC).
    const EAPOL_KEY_LEN: usize = 99;
    const fn longer(one: usize, other: usize) -> usize {
        if one > other { one } else { other }
    }
    // Message 2, whose key data is the station's own elements.
    let eapol = IEEE80211_QOS_DATA_HEADER_LEN
        + CCMP_HEADER_LEN
        + LLC_SNAP_HEADER_LEN
        + EAPOL_KEY_LEN
        + RSN_ASSOC_SECURITY_IES_CAPACITY;
    let sae = MANAGEMENT_HEADER_LEN + size_of::<AuthenticationFields>() + STA_SAE_BODY_CAPACITY;
    longer(longer(eapol, sae), ASSOCIATION_REQUEST_CAPACITY)
};

/// A channel the scan visits, with the power elements an HE Association
/// Request carries on it: the Power Capability states the powers of the
/// current channel (IEEE Std 802.11-2024, 9.4.2.13), so each channel has its
/// own, which the composition computes from that channel's ceiling when it
/// builds the configuration. They are the scanned primary's because HE is
/// offered at 20 MHz only: an HE join is on the channel it was scanned on.
///
/// A set without HE has the least and the most power alone:
///
/// ```no_run
/// # use oer_portable_values_bounded::Set;
/// # use oer_protocols_ieee80211_contracts_lower_mac::{
/// #     FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, StationChannel,
/// # };
/// # use oer_protocols_ieee80211_core_roles_sta::machine::ScanChannel;
/// # use oer_protocols_ieee80211_testing_model::ModelCaps;
/// # use oer_protocols_ieee80211_wire::station::StaPowerCapability;
/// struct WithoutHe;
/// impl Ieee80211Capabilities for WithoutHe {
///     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
///         formats: FormatWidths { he: Set::EMPTY, ..ModelCaps::CAPS.formats },
///         ..ModelCaps::CAPS
///     };
/// }
/// fn scanned(
///     channel: StationChannel<WithoutHe>,
///     power: StaPowerCapability,
/// ) -> ScanChannel<StationChannel<WithoutHe>> {
///     ScanChannel::new(channel, power)
/// }
/// # let _ = scanned as fn(_, _) -> _;
/// ```
///
/// One that has HE does not build without them:
///
/// ```compile_fail,E0080
/// # use oer_portable_values_bounded::Set;
/// # use oer_protocols_ieee80211_contracts_lower_mac::{
/// #     FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, StationChannel,
/// # };
/// # use oer_protocols_ieee80211_core_roles_sta::machine::ScanChannel;
/// # use oer_protocols_ieee80211_testing_model::ModelCaps;
/// # use oer_protocols_ieee80211_wire::station::StaPowerCapability;
/// struct WithoutHe;
/// impl Ieee80211Capabilities for WithoutHe {
///     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
///         formats: FormatWidths { he: Set::EMPTY, ..ModelCaps::CAPS.formats },
///         ..ModelCaps::CAPS
///     };
/// }
/// fn scanned(
///     channel: StationChannel<ModelCaps>,
///     power: StaPowerCapability,
/// ) -> ScanChannel<StationChannel<ModelCaps>> {
///     ScanChannel::new(channel, power)
/// }
/// # let _ = scanned as fn(_, _) -> _;
/// ```
pub struct ScanChannel<C: InstanceChannel> {
    channel: C,
    /// The least and the most power of a request on it.
    power: StaPowerCapability,
    /// `None`: the image's set has no HE.
    he_power: Option<HeUlMuPowerCapability>,
}

impl<C: InstanceChannel> ScanChannel<C> {
    /// `channel` of a set without HE, and the least and the most `power` on it, which a network that manages the spectrum
    /// is told. A set that has HE does not build with it: [`Self::with_he`].
    pub const fn new(channel: C, power: StaPowerCapability) -> Self {
        const {
            if !C::Caps::CAPS.formats.of(PhyFormat::He).is_empty() {
                panic!("a set with HE says the powers of each channel");
            }
        }
        Self {
            channel,
            power,
            he_power: None,
        }
    }

    /// `channel` of a set with HE, and the power elements of a request on it. A set without HE does not
    /// build with it: [`Self::new`].
    pub const fn with_he(channel: C, power: StaHePower) -> Self {
        const {
            if C::Caps::CAPS.formats.of(PhyFormat::He).is_empty() {
                panic!("a set without HE sends no powers of HE");
            }
        }
        Self {
            channel,
            power: power.power_capability,
            he_power: Some(power.ul_mu_power),
        }
    }

    /// The one of the two above that fits the set, for code that is written once for both: what of `power` is HE's is
    /// left out where the set has no HE.
    pub const fn of_set(channel: C, power: StaHePower) -> Self {
        let he = !C::Caps::CAPS.formats.of(PhyFormat::He).is_empty();
        Self {
            channel,
            power: power.power_capability,
            he_power: if he { Some(power.ul_mu_power) } else { None },
        }
    }

    /// The channel.
    pub const fn channel(self) -> C {
        self.channel
    }
}

impl<C: InstanceChannel> Clone for ScanChannel<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: InstanceChannel> Copy for ScanChannel<C> {}

/// The channels that a scan visits, in their order: one at least. They are lent for good: a
/// composition has them in a constant, or fills a place of a static's as it starts, for the country
/// that it read, and lends that.
///
/// ```
/// use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
/// use oer_protocols_ieee80211_core_roles_sta::machine::{ScanChannel, ScanChannels};
/// const fn none<C: InstanceChannel>() -> bool {
///     ScanChannels::<C>::new(&[]).is_none()
/// }
/// fn filled<C: InstanceChannel>(
///     place: &'static mut [Option<ScanChannel<C>>; 1],
///     channel: ScanChannel<C>,
/// ) -> Option<ScanChannels<C>> {
///     ScanChannels::new(core::slice::from_ref(place[0].insert(channel)))
/// }
/// ```
///
/// A hole that could end a scan before its later channels is not representable:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
/// use oer_protocols_ieee80211_core_roles_sta::machine::{ScanChannel, ScanChannels};
/// fn holes<C: InstanceChannel>(
///     list: &'static [Option<ScanChannel<C>>],
/// ) -> Option<ScanChannels<C>> {
///     ScanChannels::new(list)
/// }
/// ```
pub struct ScanChannels<C: InstanceChannel> {
    list: &'static [ScanChannel<C>],
    /// The list's first, which is the proof that it has one.
    first: &'static ScanChannel<C>,
}

impl<C: InstanceChannel> Clone for ScanChannels<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: InstanceChannel> Copy for ScanChannels<C> {}

impl<C: InstanceChannel> ScanChannels<C> {
    /// The channels of `list`; `None` of an empty one.
    pub const fn new(list: &'static [ScanChannel<C>]) -> Option<Self> {
        match list.first() {
            Some(first) => Some(Self { list, first }),
            None => None,
        }
    }

    fn iter(self) -> core::slice::Iter<'static, ScanChannel<C>> {
        self.list.iter()
    }
}

/// Where the scan of a connect ends. The application's choice: the library has none of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanEnds {
    /// Behind the last channel: the best access point of all is joined.
    BehindTheLast,
    /// Behind the first channel where an access point that may be joined was heard at this level or
    /// above it: the connect takes less time, and a better one on a later channel is not looked for.
    ///
    /// One whose level is not known ends nothing. Beside an access point of ours only one on its channel
    /// does, so that no client of it loses its own for a join that would move it. The scan behind a
    /// join that came to no link goes to the last channel all the same: it would find the one that
    /// refused first again.
    AtACandidate { from: Dbm },
}

/// What the station connects to and how.
pub struct StaConfig<C: InstanceChannel> {
    /// The interface's own address.
    pub address: OwnAddress,
    /// The channels the scan visits, in order, each with the power elements
    /// of an HE join on it.
    pub channels: ScanChannels<C>,
    /// The 40 MHz channels an HT40 join may tune: the one whose primary is
    /// the access point's scanned channel and whose secondary its HT
    /// Operation names. Without one, the join stays on the scanned channel.
    pub wide_channels: &'static [C],
    /// How long the scan listens on each channel, from the moment its
    /// receive rules are in place, within the visit's lease.
    pub dwell: Duration,
    /// Where a connect's scan ends.
    pub scan_ends: ScanEnds,
    /// The consecutive cancelled leases after which a scan ends with a
    /// partial result.
    pub skipped_absences: u8,
    /// The margin within which a candidate on the channel of the
    /// access point beside the station wins over the strongest candidate.
    /// The composition chooses this policy for its deployment.
    pub access_point_margin: Decibels,
    /// The rates the Probe Request offers. Without any the station sends none, and its scan listens alone.
    pub supported_rates: Set<SupportedRate>,
    /// Those of them that it marks as basic.
    pub basic_rates: Set<SupportedRate>,
    /// The capabilities the Association Request offers.
    pub association: &'static AssociationCapabilities,
    /// Whether the radio sleeps while the station is connected.
    pub power_save: PowerSave,
    /// The nonzero number of beacon intervals advertised in Association, for which a station that wakes once a listen
    /// interval sleeps at the most.
    pub listen_interval: StationListenInterval,
    /// The composition's policy for the station's transmit agreements; `None` negotiates none.
    pub tx_block_ack: Option<&'static TxBlockAckPolicy>,
    /// The application's numbers.
    pub policy: StaPolicy,
}

/// The receive rules a station uses, which its port must offer: checked
/// when the station's type is built, so a port without them builds no
/// station.
struct Rules<K>(PhantomData<fn() -> K>);

impl<K: Ieee80211Capabilities> Rules<K> {
    /// The network's frames alone.
    const MEMBER: SupportedFilter<K, StationRole> = {
        match SupportedFilter::new(ReceiveRule::BSS_MEMBER) {
            Some(filter) => filter,
            None => panic!("a station's port receives its network's frames"),
        }
    };
    /// The network's frames and the other networks' management frames:
    /// the network's own channel in a background scan.
    const WIDENED: SupportedFilter<K, StationRole> = {
        match SupportedFilter::new(
            ReceiveRule::BSS_MEMBER.union(ReceiveRule::OtherBssManagement.set()),
        ) {
            Some(filter) => filter,
            None => panic!("a station's port hears the other networks beside its own"),
        }
    };
}

/// The station: its state and the progress of what it asked of the port.
///
/// Its tables lie in the room it was built in ([`StationRoom`]), and it holds them.
pub struct Station<'r, 'id, T: StaTypes, C: InstanceChannel> {
    config: Occupied<'r, StaConfig<C>>,
    network: Option<Known<C::Caps>>,
    state: State<C>,
    keys: Keys,
    /// The tickets of its commands to the engine, and its frame's block.
    courier: Courier<T, C::Caps>,
    lease: LeaseRight<'id, C, T::ArbiterPath>,
    absence: AbsenceRight<'id, T::ArbiterPath>,
    /// Each admitted application request reserves its own terminal cell.
    commands: Commands<'id, T::ConfigurationPath>,
    scan: ScanTable<'r, SCAN_CAPACITY>,
    pmksa: Occupied<'r, StaPmksaCache>,
    /// Its transmit agreements; none of a station that negotiates none.
    tx_agreements: Option<Occupied<'r, Negotiator>>,
    /// The measurements that the access point asked for and has no answer to.
    reports: &'r mut MeasurementReports,
    /// The last connection attempt is the one that owns new frames ([`connection`]).
    epochs: LinkEpochs,
    /// Who holds the connected link.
    link: LinkCustody<C::Caps>,
    /// The HE BSS or association that the port holds of the station's
    /// ([`StationCommand::He`]), which it sets `Off` at its leave; every join
    /// sets the port's HE state again before authentication.
    he: HeldHe,
    /// What the port was told last that the network lets the station send at ([`StationCommand::Power`]), nothing behind
    /// the leave.
    power: NetworkPower,
    past: Past,
}

/// The places of a [`Station`] and its tables, made where they stay
/// ([`Ground`](oer_portable_memory_placement::Ground)): safe code writes no field of a value that is
/// not there yet, so each table has a place of its own.
pub struct StationRoom<'r, 'id, T: StaTypes, C: InstanceChannel> {
    station: MaybeUninit<Station<'r, 'id, T, C>>,
    config: MaybeUninit<StaConfig<C>>,
    scan: ScanRoom<SCAN_CAPACITY>,
    pmksa: MaybeUninit<StaPmksaCache>,
    tx_agreements: MaybeUninit<Negotiator>,
    reports: MeasurementReports,
}

impl<T: StaTypes, C: InstanceChannel> StationRoom<'_, '_, T, C> {
    /// The room with nothing in it.
    const EMPTY: Self = Self {
        station: MaybeUninit::uninit(),
        config: MaybeUninit::uninit(),
        scan: ScanRoom::EMPTY,
        pmksa: MaybeUninit::uninit(),
        tx_agreements: MaybeUninit::uninit(),
        reports: MeasurementReports::NONE,
    };
}

/// What the port holds of an HE BSS of the station's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeldHe {
    None,
    /// One of this color, as the port was told last.
    Of(HeBssColor),
}

/// Where the station's link with its access point is.
enum LinkCustody<K> {
    /// The engine has none. While the station is associated it is to be told of the link, which the
    /// association makes ([`link_data`]).
    None,
    /// The engine has it.
    Lent {
        data: DataGoes,
        /// The network's rules of the air that it was last told.
        bss: BssData<K>,
    },
    /// It ends, and its keys with it.
    Ending,
}

/// Whether the engine was told that the link's data goes, or that it goes as the access point shows
/// that it has our Message 4. An absence is between it and the access
/// point ([`StationIs`]) and changes nothing here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DataGoes {
    NotYet,
    Goes,
}

// Written out: a derive would ask `K` itself to be `Copy`.
impl<K> Clone for LinkCustody<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for LinkCustody<K> {}

/// Terminal-only output; finalization never requests a port operation.
pub enum StaFinalOutput<'id, T: StaTypes, C: InstanceChannel> {
    CommandCompleted(StaCommandTerminal<'id, T::ConfigurationPath>),
    Notify(StaNotice),
    /// What its commands to the engine go with, once each came back. It is the last output, and
    /// [`Rested::restart`] takes it.
    Permits(StationPermits<T, C::Caps>),
}

/// Why a station does not restart now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotRested {
    /// It is not finished ([`Station::finish`]).
    Runs,
    Out(StillOut),
}

/// Where the things are without which a finished station does not restart, one of them at least not
/// where it is to be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StillOut {
    pub lease: PlaceAt,
    pub absence: PlaceAt,
    pub permits: PermitsAt,
}

/// Where a place of the arbiter's is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceAt {
    Home,
    /// The arbiter's notice brings it ([`StaInput::Arbiter`]).
    Out,
}

/// A finished station whose places are home and which gave its permits, and so everything that its run
/// owed before them ([`Station::rested`]).
pub struct Rested<'s, 'r, 'id, T: StaTypes, C: InstanceChannel>(&'s mut Station<'r, 'id, T, C>);

impl<T: StaTypes, C: InstanceChannel> Rested<'_, '_, '_, T, C> {
    /// Start the next run in place, with the station's permits: idle, as the first run, with nothing of
    /// the last run's keys or configuration to undo.
    pub fn restart(self, permits: StationPermits<T, C::Caps>) {
        let Self(station) = self;
        station.courier = Courier::new(permits);
        station.state = State::Idle;
        station.scan.clear();
    }
}

/// The notice a finished run owes its application.
#[derive(Clone, Copy, Debug)]
enum FinalNotice {
    /// None: the station was idle.
    None,
    /// Owed.
    Owed(StaNotice),
    /// Handed out ([`Station::poll_output`]).
    Given,
}

impl FinalNotice {
    /// The notice still owed, which is then given.
    fn give(&mut self) -> Option<StaNotice> {
        let Self::Owed(notice) = *self else {
            return None;
        };
        *self = Self::Given;
        Some(notice)
    }
}

/// The keys of the link, as the station gave them to the engine.
struct Keys {
    /// Whether the engine has a pairwise key of the link, or writes it before anything that the
    /// station gives from now on.
    pairwise: PairwiseKey,
    groups: GroupKeys,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PairwiseKey {
    None,
    Installed,
}

impl Keys {
    const fn new() -> Self {
        Self {
            pairwise: PairwiseKey::None,
            groups: GroupKeys::new(),
        }
    }

    /// Whether a frame may go under the pairwise key.
    const fn keyed(&self) -> bool {
        matches!(self.pairwise, PairwiseKey::Installed)
    }

    /// `brings` goes to the engine, or was installed by it.
    fn told(&mut self, brings: &Brings) {
        if brings.link_key.is_some() {
            self.pairwise = PairwiseKey::Installed;
        }
        if let Some(word) = &brings.group_word {
            self.groups.told(word);
        }
    }

    /// The link ended, or the port's run: none is installed.
    fn rest(&mut self) {
        self.pairwise = PairwiseKey::None;
        self.groups.rest();
    }
}

/// What a step makes of the state, where that is small. A join, a handshake and a connection are written
/// into the state by who makes them ([`State::join`], [`State::associated`], [`Link::begins`],
/// [`RsnStep::connects`]): they are too large to go by here.
enum Change<C: InstanceChannel> {
    Keep,
    Idle,
    Scan(Scan<C>),
    Leave {
        reason: StaDisconnectReason,
        step: LeaveStep,
    },
    Report(StaDisconnectReason),
}

impl<C: InstanceChannel> State<C> {
    /// The access point of `network` on `channel` took the station, as its `association` says: its own frames go at `rate`. The
    /// link is open: what a protected one is, is written behind it into its field ([`Link::begins`]).
    ///
    /// Of its own, over a state that has nothing to let go: so the membership is made where it stays, field by field, and
    /// not beside the state and moved there, however much it holds.
    #[inline(never)]
    fn associated(
        &mut self,
        (network, channel, rate, qos): (NamedBss, C, LegacyRate, PeerQos),
        association_id: AidField,
        peer: &Peer,
        edca: SupportedEdca<C::Caps>,
        (power, spectrum): (NetworkPower, Spectrum),
    ) {
        *self = Self::Idle;
        *self = Self::Associated(Associated {
            member: Membership {
                network,
                channel,
                rate,
                association_id,
                qos,
                peer: *peer,
                bss: bss_data(peer, channel.channel(), (edca, rate)),
                recolors: Recolors::No,
                power,
                spectrum,
                quiets: Quiets::NONE,
            },
            link: Link::Open(Connected::new(Standing::Tells)),
        });
    }

    /// The access point that the station is in or on its way into.
    const fn joined(&self) -> Option<Bssid> {
        match self {
            Self::Join(join) => Some(join.access_point.bssid()),
            Self::Associated(associated) => Some(associated.member.network.bssid()),
            Self::Idle | Self::Scan(_) | Self::Leave(_) | Self::Report(_) | Self::Finished(_) => {
                None
            }
        }
    }

    #[inline(never)]
    fn apply(&mut self, change: Change<C>) {
        match change {
            Change::Keep => {}
            Change::Idle => *self = Self::Idle,
            Change::Scan(scan) => *self = Self::Scan(scan),
            Change::Report(reason) => *self = Self::Report(reason),
            Change::Leave { reason, step } => self.leave(reason, step),
        }
    }
    /// The join of the access point that `observation` heard. It keeps of the scan's record what it reads
    /// ([`JoinRecord`]).
    #[inline(never)]
    fn join(
        &mut self,
        observation: &BssObservation,
        rsn: SelectedRsn,
        channel: C,
        (phy, power): (NegotiatedPhy, StaPowerCapability),
    ) {
        *self = Self::Join(Join {
            access_point: JoinRecord::of(&observation.record),
            erp: observation.erp,
            overriding: observation.overriding,
            rsn,
            channel,
            phy,
            power,
            step: JoinStep::NeedLease,
        });
    }

    #[inline(never)]
    fn leave(&mut self, reason: StaDisconnectReason, step: LeaveStep) {
        *self = Self::Leave(Leave { reason, step });
    }
}

/// The connection attempt that `state` is of, the last of `epochs`: the end of a frame of any other
/// changes nothing.
const fn connection<C: InstanceChannel>(
    state: &State<C>,
    epochs: &LinkEpochs,
) -> Option<LinkEpoch> {
    match state {
        State::Idle | State::Report(_) | State::Finished(_) => None,
        State::Scan(_) | State::Join(_) | State::Associated(_) | State::Leave(_) => {
            Some(epochs.current())
        }
    }
}

/// The protocol state. Key-cell ownership remains in Station while these
/// states change, including while an installation response is outstanding.
#[expect(
    clippy::large_enum_variant,
    reason = "phase payloads stay resident and are never passed through transitions by value"
)]
enum State<C: InstanceChannel> {
    /// Not connected and not trying.
    Idle,
    /// Visiting the scan list.
    Scan(Scan<C>),
    /// Joining the chosen access point.
    Join(Join<C>),
    /// The access point took the station.
    Associated(Associated<C>),
    /// Leaving the network.
    Leave(Leave),
    /// Telling the application why it is not connected, then idle.
    Report(StaDisconnectReason),
    /// The port stopped: the run ended ([`Station::finish`]) and the
    /// station waits for its restart.
    Finished(FinalNotice),
}

/// The channel that a scan visits, and what is left behind it.
struct ScanVisit<C: InstanceChannel> {
    channel: C,
    /// What is left of the list behind the channels that were visited in its order.
    left: &'static [ScanChannel<C>],
    /// The primary channel that the scan began on, out of the list's order where the last link was
    /// there: it is visited once.
    began: Channel,
}

// Written out: a derive would ask `C` itself to be `Copy`.
impl<C: InstanceChannel> Clone for ScanVisit<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: InstanceChannel> Copy for ScanVisit<C> {}

impl<C: InstanceChannel> ScanVisit<C> {
    /// The first of `channels`, and the others behind it in their order.
    fn first(channels: ScanChannels<C>) -> Self {
        Self::beginning(channels.first.channel, channels)
    }

    /// The one of `channels` that the last link was on, and the others behind it in their order;
    /// their first where no link was, or on none of them.
    fn from(channels: ScanChannels<C>, linked: LinkedOn) -> Self {
        let on = channels
            .iter()
            .find(|scanned| linked.is_on(scanned.channel.channel()));
        Self::beginning(on.unwrap_or(channels.first).channel, channels)
    }

    fn beginning(channel: C, channels: ScanChannels<C>) -> Self {
        Self {
            channel,
            left: channels.list,
            began: channel.channel().primary(),
        }
    }

    /// `channel`, and no other behind it.
    fn alone(channel: C) -> Self {
        Self {
            channel,
            left: &[],
            began: channel.channel().primary(),
        }
    }

    /// The next one, when there is any.
    fn next(self) -> Option<Self> {
        let mut left = self.left;
        while let Some((scanned, behind)) = left.split_first() {
            left = behind;
            if scanned.channel.channel().primary() != self.began {
                return Some(Self {
                    channel: scanned.channel,
                    left,
                    ..self
                });
            }
        }
        None
    }
}

/// Where the station's last link was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkedOn {
    /// It had none to this network.
    Nowhere,
    On(Channel),
}

impl LinkedOn {
    /// Whether it was on `channel`, as wide as either may be.
    fn is_on(self, channel: Channel) -> bool {
        match self {
            Self::Nowhere => false,
            Self::On(linked) => linked.primary() == channel.primary(),
        }
    }
}

/// What the station keeps of its connects to the network of its profile.
struct Past {
    linked: LinkedOn,
    last_join: LastJoin,
}

/// What the last join came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LastJoin {
    /// A link, or there was no join yet.
    Linked,
    /// No link, or none yet.
    NoLink,
}

impl Past {
    /// Of a network that was not joined yet.
    const NONE: Self = Self {
        linked: LinkedOn::Nowhere,
        last_join: LastJoin::Linked,
    };

    /// A link stands on `channel`.
    const fn linked(&mut self, channel: Channel) {
        *self = Self {
            linked: LinkedOn::On(channel),
            last_join: LastJoin::Linked,
        };
    }
}

/// A visit of one scan channel.
struct Scan<C: InstanceChannel> {
    visit: ScanVisit<C>,
    /// Consecutive cancelled leases.
    skipped: u8,
    step: ScanStep,
    /// The channel of the access point beside the station, as the last
    /// lease named it.
    access_point: Option<C>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScanStep {
    /// Ask the arbiter for the visit's channel.
    NeedLease,
    /// The lease is granted; the port moves at its start.
    AwaitStart,
    NeedConfigure,
    AwaitConfigured,
    /// The receive rules are in place; the visit listens until `until`.
    NeedProbe {
        until: Instant,
    },
    /// Listening until `until`, or the lease's end if that comes first.
    Listen {
        until: Instant,
    },
    /// The window ended: the lease goes back.
    NeedRelease,
    /// The lease is given back and its end is due.
    AwaitEnd,
}

/// Why an access point of the network that was heard is no candidate.
#[derive(Clone, Copy, Eq, PartialEq)]
enum NoCandidate {
    NotNegotiated(NotNegotiated),
    /// Its SAE is without hash to element, and the password has an identifier.
    NoHashToElement,
}

/// The join of one access point.
/// A candidate of the network's access points: its observation and what the
/// join decided of it before any frame.
#[derive(Clone, Copy)]
struct Candidate<'s, C: InstanceChannel> {
    observation: &'s BssObservation,
    rsn: SelectedRsn,
    channel: C,
    phy: NegotiatedPhy,
    power: StaPowerCapability,
}

struct Join<C: InstanceChannel> {
    access_point: JoinRecord,
    /// The ERP protection the access point's ERP elements ask for.
    erp: oer_protocols_ieee80211_wire::protection::ErpProtection,
    overriding: Overriding,
    rsn: SelectedRsn,
    channel: C,
    /// The PHY the join associates with, on `channel`, decided once from the
    /// access point's scan record with what its request carries.
    phy: NegotiatedPhy,
    /// The powers that the request says.
    power: StaPowerCapability,
    step: JoinStep<C>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "an SAE exchange changes in the join's place, sized for it; the station has no allocator"
)]
enum JoinStep<C: InstanceChannel> {
    NeedLease,
    /// The access point beside the station followed a join too recently:
    /// the station asks again at this instant.
    RetryAt(Instant),
    AwaitStart,
    /// The port's HE state is to be set before authentication: the HE BSS of an HE20 join, `Off`
    /// for another.
    NeedHe,
    /// What the network lets its stations send at is told before the first frame to it.
    NeedPower,
    NeedConfigure,
    AwaitConfigured,
    /// The key is what an association behind it goes on with.
    Authenticate(StaOpenAuthentication, AssociationKey),
    /// The SAE exchange: what it computes, sends and awaits is its own.
    Sae(StaSaeAuthentication),
    Associate(StaAssociationRuntime, AssociationKey),
    /// The access point took the station.
    Associated(Association<C>, AssociationOwes),
}

/// An association that was granted, its EDCA set checked where it entered.
struct Association<C: InstanceChannel> {
    association_id: AidField,
    peer: Peer,
    edca: SupportedEdca<C::Caps>,
    key: AssociationKey,
}

/// What an association that was granted owes next, in this order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AssociationOwes {
    /// The word that it is there.
    Notice,
    /// Its HE association, of one that is HE.
    He,
    /// Its link: the handshake, or an open connection.
    Link,
}

/// The access point as the association made it: what it negotiated, and
/// the signal of its Association Response, from which rate selection starts: the port measures one
/// ([`StaTypes::RxMeta`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Peer {
    /// What the association negotiated.
    pub associated: StaAssociatedPeer,
    /// The Association Response's signal.
    pub metric: LinkMetric,
}

enum AssociationKey {
    Open,
    Protected(Pmk),
}

impl AssociationKey {
    /// A second owner of the same key, for the step that follows the one that has it.
    fn duplicate(&self) -> Self {
        match self {
            Self::Open => Self::Open,
            Self::Protected(pmk) => Self::Protected(pmk.duplicate()),
        }
    }
}

/// An association: what it made, which stays here for as long as it lasts, and how far its link is.
struct Associated<C: InstanceChannel> {
    member: Membership<C>,
    link: Link<C>,
}

/// What the association made.
struct Membership<C: InstanceChannel> {
    /// The network, and whose beacons tell of it.
    network: NamedBss,
    channel: C,
    /// The rate of the station's own frames, which every station of the BSS receives.
    rate: LegacyRate,
    association_id: AidField,
    /// The access point's BSS is a QoS BSS (it advertised WMM).
    qos: PeerQos,
    /// The access point as the association made it.
    peer: Peer,
    /// The network's rules of the air: the association's, and what its beacons announced since the link
    /// stands. The engine is told each change ([`StationCommand::Link`]).
    bss: BssData<C::Caps>,
    /// Whether the network counts down to another color.
    recolors: Recolors,
    /// What the network lets the station send at, as its last beacon says.
    power: NetworkPower,
    spectrum: Spectrum,
    /// The silences that the network asks for while it stays: they bind the station from its association on
    /// (IEEE Std 802.11-2024, 11.8.3).
    quiets: Quiets,
}

/// What the station answers of its power and of its channel by, where its access point asks (IEEE Std 802.11-2024, 11.7.7,
/// 11.8.7).
#[derive(Clone, Copy)]
struct Spectrum {
    /// Whether the network manages the spectrum: then the station does, and has to answer (11.7.1).
    managed: bool,
    /// The least and the most power that the station said in its request.
    power: StaPowerCapability,
    /// The network's clock beside ours; `None` before the first beacon of the link.
    clock: Option<NetworkClock>,
}

impl Spectrum {
    /// The network's time at `now`.
    fn time(&self, now: Instant) -> Option<TsfInstant> {
        self.clock.as_ref().map(|clock| clock.time(now))
    }

    /// What the station radiates in a network that lets it send at `limit`. An answer may be 5 dB off (9.4.2.15): that covers
    /// the antenna's gain, which these powers leave out, and the rate, which they name the strongest of.
    fn radiates(&self, limit: NetworkPower) -> Dbm {
        match limit {
            NetworkPower::Unlimited => self.power.maximum(),
            NetworkPower::AtMost(most) => most.min(self.power.maximum()).max(self.power.minimum()),
        }
    }
}

/// Another color of an HE network's, as it announces it (IEEE Std 802.11-2024, 26.17.3.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recolors {
    No,
    /// It has this one from then on, whether the beacon of that time is heard or not.
    At(BssColor, Instant),
}

impl Recolors {
    const fn at(self) -> Option<Instant> {
        match self {
            Self::No => None,
            Self::At(_, at) => Some(at),
        }
    }
}

impl<C: InstanceChannel> Membership<C> {
    /// A beacon of the network, `said` so, says its time and when it is silent. It came in a frame of so many
    /// octets at this rate, and is read at `now`.
    fn hears_its_time(
        &mut self,
        beacon: &StaBeaconFrame<'_>,
        said: Said,
        (octets, rate): (usize, RxEvidence<PhyRate>),
        now: Instant,
    ) {
        let rate = match rate {
            RxEvidence::HardwareObserved(rate) | RxEvidence::ProtocolValidated(rate) => Some(rate),
            RxEvidence::Unavailable => None,
        };
        self.spectrum.clock = Some(NetworkClock::heard(
            self.spectrum.clock,
            beacon.observation.timestamp,
            quiet::behind_the_timestamp(rate, octets),
            now,
        ));
        // Another network's word of it binds nobody: its stations have not the bit that says they know it
        // (IEEE Std 802.11-2024, 9.4.1.4, 11.7.1).
        if self.spectrum.managed {
            self.quiets.said(beacon, said);
        }
    }

    /// The network says at `now` that it goes to another color, so many of its beacons from now.
    fn recolored(&mut self, change: ColorChange, now: Instant) {
        if self.peer.associated.format.he().is_some() {
            let at = now.saturating_add(change.ends_in(self.peer.associated.beacons));
            self.recolors = Recolors::At(change.color(), at);
        }
    }

    /// The count to an announced color is over by `now`: the network has it.
    fn takes_announced_color(&mut self, now: Instant) {
        let Recolors::At(color, at) = self.recolors else {
            return;
        };
        if at > now {
            return;
        }
        self.recolors = Recolors::No;
        let associated = &mut self.peer.associated;
        if let Some(he) = associated.format.he() {
            associated.hears_color(he.association.color().changed_to(color));
            self.bss.color = color_of(associated);
        }
    }
}

/// How far the link of an association is.
#[expect(
    clippy::large_enum_variant,
    reason = "a link changes in the association's place, sized for it; the station has no allocator"
)]
enum Link<C: InstanceChannel> {
    /// It has no keys, and stands from the association on.
    Open(Connected<C>),
    /// It goes under keys, or will: what the association fixed for them, and how far they are.
    Rsn(RsnKept, RsnStep<C>),
}

/// What an association fixes for the keys of its link, from the first handshake to the link's end. It is written once and
/// stays where it is, and a handshake or the connected station is lent it.
struct RsnKept {
    association: RsnSupplicantAssociation,
    pmk: Pmk,
    spp: oer_protocols_ieee80211_wire::security::Spp,
}

/// How far the keys of a protected link are. What a handshake has of keys is erased as a connection takes its
/// place, or as the association ends.
#[expect(
    clippy::large_enum_variant,
    reason = "a link changes in the association's place, sized for it; the station has no allocator"
)]
enum RsnStep<C: InstanceChannel> {
    /// The four-way handshake runs.
    Handshake(Handshake),
    /// They are there.
    Connected(Connected<C>, ConnectedRsn),
}

/// An association as an input finds it, to change.
enum Now<'l, C: InstanceChannel> {
    Handshake(&'l mut Membership<C>, &'l RsnKept, &'l mut Handshake),
    Up(&'l mut Membership<C>, Up<'l, C>),
}

/// The connected station's link, to change: what every link has ([`Connected`]), and its keys.
struct Up<'l, C: InstanceChannel> {
    connected: &'l mut Connected<C>,
    protected: Protected<'l>,
}

/// The same, to read.
struct Seen<'l, C: InstanceChannel> {
    connected: &'l Connected<C>,
    rsn: Option<(&'l RsnKept, &'l ConnectedRsn)>,
}

impl<C: InstanceChannel> Clone for Seen<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<C: InstanceChannel> Copy for Seen<'_, C> {}

impl<C: InstanceChannel> core::ops::Deref for Up<'_, C> {
    type Target = Connected<C>;
    fn deref(&self) -> &Connected<C> {
        self.connected
    }
}

impl<C: InstanceChannel> core::ops::DerefMut for Up<'_, C> {
    fn deref_mut(&mut self) -> &mut Connected<C> {
        self.connected
    }
}

impl<C: InstanceChannel> core::ops::Deref for Seen<'_, C> {
    type Target = Connected<C>;
    fn deref(&self) -> &Connected<C> {
        self.connected
    }
}

impl<C: InstanceChannel> Up<'_, C> {
    fn seen(&self) -> Seen<'_, C> {
        Seen {
            connected: self.connected,
            rsn: match &self.protected {
                Protected::Open => None,
                Protected::Rsn(kept, rsn) => Some((kept, rsn)),
            },
        }
    }
}

impl<C: InstanceChannel> Associated<C> {
    /// It with its link, to change.
    fn now(&mut self) -> Now<'_, C> {
        let member = &mut self.member;
        match &mut self.link {
            Link::Open(connected) => Now::Up(
                member,
                Up {
                    connected,
                    protected: Protected::Open,
                },
            ),
            Link::Rsn(kept, RsnStep::Handshake(handshake)) => {
                Now::Handshake(member, kept, handshake)
            }
            Link::Rsn(kept, RsnStep::Connected(connected, rsn)) => Now::Up(
                member,
                Up {
                    connected,
                    protected: Protected::Rsn(kept, rsn),
                },
            ),
        }
    }
}

impl<C: InstanceChannel> Link<C> {
    /// The connected station's, to read; `None` while the first handshake runs.
    const fn seen(&self) -> Option<Seen<'_, C>> {
        match self {
            Self::Open(connected) => Some(Seen {
                connected,
                rsn: None,
            }),
            Self::Rsn(_, RsnStep::Handshake(_)) => None,
            Self::Rsn(kept, RsnStep::Connected(connected, rsn)) => Some(Seen {
                connected,
                rsn: Some((kept, rsn)),
            }),
        }
    }

    /// Whether the station is connected: nothing of a handshake is awaited.
    const fn stands(&self) -> bool {
        match self.seen() {
            Some(seen) => seen.connected.stands(),
            None => false,
        }
    }

    /// How its management frames go: under its keys, once they are there, where both ends agreed on it.
    const fn management(&self) -> FrameProtection {
        match self {
            Self::Rsn(kept, _) if kept.association.group_management().is_some() => {
                FrameProtection::Protected
            }
            Self::Rsn(..) | Self::Open(_) => FrameProtection::Unprotected,
        }
    }
}

impl<C: InstanceChannel> Link<C> {
    /// The link is protected, and its first handshake runs.
    #[inline(never)]
    fn begins(&mut self, kept: RsnKept, handshake: Handshake) {
        *self = Self::Rsn(kept, RsnStep::Handshake(handshake));
    }
}

impl<C: InstanceChannel> RsnStep<C> {
    /// The connection that a handshake's Message 3 made, which waits for the delivery of Message 4 until `deadline`.
    #[inline(never)]
    fn connects(
        &mut self,
        deadline: RsnStaResponseDeadline,
        response: EapolResponse,
        (supplicant, transition): (RsnConnectedSupplicant, PersonalTransition),
        management: ManagementFrames,
        brings: Brings,
    ) {
        *self = Self::Connected(
            Connected::new(Standing::Confirms(deadline)),
            ConnectedRsn {
                management,
                supplicant,
                transition,
                pairwise: PairwiseResponse::Message4(response),
                rekey: Rekey::None,
                brings,
                waiting: WaitingKeys::nothing(),
            },
        );
    }
}

/// The four-way handshake with the joined access point.
struct Handshake {
    supplicant: RsnStaHandshake,
    /// The deadline of the message the station waits for.
    deadline: RsnStaResponseDeadline,
}

/// The connected station.
struct Connected<C: InstanceChannel> {
    standing: Standing,
    /// Whether the network goes to another channel.
    moves: Moves<C>,
    /// The silence that the network asked for until it goes.
    rests: Rests,
    /// What the access point knows of the station's power state.
    power: PowerSaveView,
    /// A Null with PM=0 the station owes its access point.
    wake: Owing,
    /// Admission: at most one connected control transmission at a time.
    transmission: Transmission,
    /// Its absences from its network's channel.
    background: Absences<C>,
    /// The sleep of its radio.
    sleeper: Sleeper,
    /// The search for the networks that overlap this one.
    overlaps: Overlaps,
    /// The access point asked last at what power the station sends: the dialog, and how well the question was heard.
    asked: Option<(DialogToken, LinkMargin)>,
    /// It asked last that the station go to another network, and was not answered yet.
    sent_away: Option<DialogToken>,
}

impl<C: InstanceChannel> Connected<C> {
    /// A link without keys, `standing` so.
    #[inline(always)]
    const fn new(standing: Standing) -> Self {
        Self {
            standing,
            moves: Moves::Stays,
            rests: Rests::No,
            power: PowerSaveView::Awake,
            wake: Owing::Clear,
            transmission: Transmission::Free,
            background: Absences::None,
            sleeper: Sleeper::NEW,
            overlaps: Overlaps::None,
            asked: None,
            sent_away: None,
        }
    }
}

impl<C: InstanceChannel> Seen<'_, C> {
    /// When the link's data goes, where the engine is to be told so. The delivery of the first Message 4
    /// opens a protected link by itself; behind one that was not delivered the access point may show
    /// yet that it has it.
    fn lets_go(&self) -> Option<LetGo> {
        match (self.rsn, self.standing) {
            (None, _) => Some(LetGo::Now),
            (Some((_, rsn)), Standing::Confirms(_))
                if matches!(rsn.pairwise, PairwiseResponse::None) =>
            {
                Some(LetGo::AsShown)
            }
            (Some(_), _) => None,
        }
    }

    /// How the link is protected.
    const fn security(&self) -> LinkSecurity {
        match self.rsn {
            None => LinkSecurity::Open,
            Some((_, rsn)) => LinkSecurity::Rsn {
                akm: rsn.supplicant.akm(),
                management: rsn.management.protection(),
            },
        }
    }
}

/// Where the network of a link goes, as its beacons say.
enum Moves<C: InstanceChannel> {
    Stays,
    /// It goes there, and the arbiter has yet to hear of it.
    Announced {
        target: C,
        mode: ChannelSwitchMode,
        at: Instant,
    },
    /// The arbiter heard that it goes there: the port goes with it.
    Told(C),
    /// The port went, and the access point was not heard there yet: until it is the station says nothing.
    Arrived,
    /// It stays on its primary channel, and runs on a second one that the port does not hear, as its last beacon said. The
    /// arbiter is to hear of it from `from` on: what the beacon announced to the group comes first. Each beacon says it
    /// anew until the port is there.
    Widens {
        target: C,
        from: Instant,
    },
}

/// The silence that a network asks of its stations until it goes: nothing of theirs may go meanwhile
/// (IEEE Std 802.11-2024, 11.8.9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rests {
    No,
    /// Until then, and the engine is to be told so.
    Owed(Instant),
    /// The engine was. It is told of the end at that time, whatever came of the move: an announcement
    /// that was forged is as good as it says and no longer.
    Until(Instant),
}

impl Rests {
    /// It is asked for until `at`.
    const fn asked(&mut self, at: Instant) {
        *self = match self {
            Self::No | Self::Owed(_) => Self::Owed(at),
            Self::Until(_) => Self::Until(at),
        };
    }

    const fn until(self) -> Option<Instant> {
        match self {
            Self::No => None,
            Self::Owed(at) | Self::Until(at) => Some(at),
        }
    }
}

impl<C: InstanceChannel> Moves<C> {
    /// A beacon says that the network goes to `target`. Each beacon until the switch says so, and the
    /// first one alone is news.
    fn announced(&mut self, target: C, mode: ChannelSwitchMode, at: Instant) {
        let known = match self {
            Self::Stays | Self::Arrived | Self::Widens { .. } => false,
            Self::Announced { target: known, .. } | Self::Told(known) => *known == target,
        };
        if !known {
            *self = Self::Announced { target, mode, at };
        }
    }

    /// A beacon says that the network runs on `target`, of our primary channel; `None`: on no more than the port
    /// hears. A move of the network goes before it.
    fn widens(&mut self, target: Option<C>, from: Instant) {
        match (&*self, target) {
            (Self::Announced { .. } | Self::Told(_) | Self::Arrived, _) => {}
            (Self::Widens { target: known, .. }, Some(target)) if *known == target => {}
            (Self::Stays | Self::Widens { .. }, Some(target)) => {
                *self = Self::Widens { target, from };
            }
            (Self::Stays | Self::Widens { .. }, None) => *self = Self::Stays,
        }
    }

    /// The port went to `to` from a channel of this primary number.
    fn went(&mut self, to: C, from: Channel) {
        match self {
            _ if to.channel().primary() != from.primary() => *self = Self::Arrived,
            Self::Widens { target, .. } if *target == to => *self = Self::Stays,
            // What was heard since is still to be done.
            Self::Stays
            | Self::Arrived
            | Self::Announced { .. }
            | Self::Told(_)
            | Self::Widens { .. } => {}
        }
    }
}

/// How far a connection stands.
#[derive(Clone, Copy)]
enum Standing {
    /// The keys are there, and the first Message 4 is to be delivered by then.
    Confirms(RsnStaResponseDeadline),
    /// It stands. The application has yet to hear of it, and then the arbiter.
    Tells,
    /// The arbiter has yet to hear of it.
    Reports,
    Stands(LinkWatch),
}

impl<C: InstanceChannel> Connected<C> {
    /// Whether nothing of a station's with `member` may go: the engine sees to it, and what is given it
    /// meanwhile ends by its time, so nothing is.
    fn is_silent(&self, member: &Membership<C>) -> bool {
        self.goes_with_the_network() || member.quiets.runs()
    }

    /// The same for a move of the network alone.
    const fn goes_with_the_network(&self) -> bool {
        !matches!(self.rests, Rests::No) || matches!(self.moves, Moves::Arrived)
    }

    /// Whether the station is connected: nothing of its handshake is awaited.
    const fn stands(&self) -> bool {
        match self.standing {
            Standing::Confirms(_) => false,
            Standing::Tells | Standing::Reports | Standing::Stands(_) => true,
        }
    }
}

/// Whether the connected station still owes a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owing {
    Owed,
    Clear,
}

/// The connected station's one control transmission at a time: none, one,
/// or a Null with PM=0, whose outstanding transition beacons need not
/// request again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Transmission {
    Free,
    Busy,
    Waking,
}

/// How a lease or an absence ended: at its own end, or cancelled before it
/// began.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LeaseEnd {
    Ended,
    Cancelled,
}

/// What the connected station's transmission in flight is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sending {
    /// A Probe Request of the background scan.
    Probe,
    /// A Probe Request that asks for a silent access point.
    LinkProbe,
    /// Group Message 2.
    GroupResponse,
    /// Message 4 answering the exact completed Message 3, or Message 2 of a
    /// renewal of the pairwise key.
    PairwiseResponse,
    /// Message 4 of a renewal: its delivery is what the new key waits for.
    RenewalMessage4,
    /// A protected SA Query Request or Response.
    SaQuery,
    /// A DELBA ending one of the station's transmit agreements.
    Delba,
    /// The answer to a question of the access point's: for the station's power, for measurements, or whether it goes to
    /// another network.
    Answer,
    /// The report of the networks that overlap this one.
    Overlaps,
}

/// Whether the association of `peer` admits Block Ack agreements.
fn block_ack_admission(qos: PeerQos, peer: &Peer) -> BlockAckAdmission {
    if qos == PeerQos::Qos && peer.associated.format.ht().is_some() {
        BlockAckAdmission::Admitted
    } else {
        BlockAckAdmission::Refused
    }
}

/// The protection of the connected station's robust management frames:
/// protected once the association protects management frames.
fn management_frame_protection<C: InstanceChannel>(link: Seen<'_, C>) -> FrameProtection {
    match management_protection(link) {
        Some(_) => FrameProtection::Protected,
        None => FrameProtection::Unprotected,
    }
}

/// The protection of a link's management frames.
fn management_protection<C: InstanceChannel>(link: Seen<'_, C>) -> Option<&ManagementProtection> {
    link.rsn.and_then(|(_, rsn)| rsn.management.protects())
}

/// The beacons of a link that were refused since the last one that verified.
fn refused_beacons<C: InstanceChannel>(link: Seen<'_, C>) -> BeaconRefusals {
    management_protection(link).map_or(BeaconRefusals::NONE, |protection| {
        protection.beacons.refused()
    })
}

/// Whether the connected link carries data now: confirmed, home and awake. A
/// protected network's station is connected once its pairwise key is
/// installed.
fn data_link_up<P: PoolPath, C: InstanceChannel>(
    connected: &Connected<C>,
    absence: &AbsenceRight<'_, P>,
) -> bool {
    connected.stands() && absence.is_home() && !connected.power.asleep()
}

/// The network's rules of the air on `channel` as the association of `peer` found them, with the EDCA set in
/// force and the rate of the station's own frames.
fn bss_data<K: Ieee80211Capabilities>(
    peer: &Peer,
    channel: Channel,
    (edca, rate): (SupportedEdca<K>, LegacyRate),
) -> BssData<K> {
    let associated = &peer.associated;
    BssData {
        // The access point's contention, the standard's MSDU lifetimes.
        edca,
        protection: associated.protection,
        widest: associated.widest(channel),
        color: color_of(associated),
        own: unicast(rate),
    }
}

/// The color of what is sent to `associated`, zero without HE.
fn color_of(associated: &StaAssociatedPeer) -> BssColor {
    associated
        .format
        .he()
        .map_or(BssColor::ZERO, |he| he.association.color().transmit_color())
}

/// The rules of the air behind a beacon of the network on `channel`, which were `rules` before it.
///
/// - **ERP protection** is this beacon's: without an ERP element the network asks for none
///   (IEEE Std 802.11-2024, Table 10-26).
/// - **HT Protection** is that of the last HT Operation element: a beacon without one leaves it.
/// - **The width** is of what the access point, `associated`, said last ([`StaAssociatedPeer::widest`]),
///   this beacon included.
/// - **The threshold of time** is the last HE Operation element's that said one (26.2.1), and holds
///   for a station that associated as an HE one.
/// - **The color** is that of the last HE Operation element (26.11.4), which `associated` has already.
fn ruled<C: InstanceChannel>(
    rules: BssData<C::Caps>,
    beacon: &StaBeaconFrame<'_>,
    channel: C,
    associated: &StaAssociatedPeer,
) -> BssData<C::Caps> {
    let said = beacon.observation.operation;
    let mut next = rules;
    next.protection.erp = erp_protection(beacon.erp);
    if let HtOperationSaid::Operates { protection, .. } = said.ht {
        next.protection.ht = protection;
    }
    next.widest = associated.widest(channel.channel());
    if associated.format.he().is_some()
        && let HeOperationSaid::Operates { txop_rts, .. } = said.he
    {
        let threshold = rules.protection.he_txop_rts_threshold;
        next.protection.he_txop_rts_threshold = threshold.after(txop_rts);
    }
    next.color = color_of(associated);
    next
}

/// The data plane's state of the link of the station `own` to the access point that it is associated `of`: its
/// header template, what its rate controller is made of, the network's rules of the air, the retry of the transmit
/// agreements `tx` and the access point's A-MPDU limits; no agreement is
/// operational yet. It is laid in `room`.
// Of its own, so that it is written into the room and into no place before it.
#[inline(never)]
fn link_made<C: InstanceChannel>(
    room: EmptyLinkRoom<C::Caps>,
    own: OwnAddress,
    of: &Associated<C>,
    tx: Option<&Negotiator>,
) -> LinkRoom<C::Caps> {
    let member = &of.member;
    let peer = &member.peer;
    let associated = &peer.associated;
    // How its data is protected is the interface's to say, by the receive rule that the join set before
    // its Authentication: open data has no way through a protected one before its key.
    let ends = if associated.format.he().is_some() {
        DataLinkEnds::to_he_access_point(own, member.network.bssid(), member.qos)
    } else {
        DataLinkEnds::to_access_point(own, member.network.bssid(), member.qos)
    };
    let made = LinkFacts::Made(oer_protocols_ieee80211_core_datapath::plane::DataLink {
        bss: member.bss,
        peer: oer_protocols_ieee80211_core_datapath::plane::PeerLink {
            ends,
            retry: tx.map(|tx| oer_protocols_ieee80211_core_datapath::AggregateRetry {
                attempts: tx.policy().member_attempts().get(),
            }),
            ht: associated.format.ht().map(|ht| {
                let parameters = ht.ampdu_parameters();
                oer_protocols_ieee80211_core_datapath::plane::HtLimits {
                    spacing: parameters.spacing(),
                    max_length: parameters.max_ampdu_length(),
                }
            }),
            windows: [None; 8],
            management: of.link.management(),
            sleeps: Duration::ZERO,
        },
        rates: oer_protocols_ieee80211_core_datapath::plane::LinkRates {
            peer: associated.rate_peer(),
            metric: peer.metric,
        },
    });
    Occupied::fill(room, made)
}

/// The keys of a connected station's link, to change.
enum Protected<'l> {
    Open,
    Rsn(&'l RsnKept, &'l mut ConnectedRsn),
}

impl Protected<'_> {
    /// The protection of the management frames, to change; `None` where they go open.
    const fn management_mut(&mut self) -> Option<&mut ManagementProtection> {
        match self {
            Self::Rsn(
                _,
                ConnectedRsn {
                    management: ManagementFrames::Protected(protection),
                    ..
                },
            ) => Some(protection),
            Self::Rsn(..) | Self::Open => None,
        }
    }
}

/// How the management frames of a protected link go.
enum ManagementFrames {
    /// Open: the two ends agreed on no protection of them.
    Open,
    Protected(ManagementProtection),
}

impl ManagementFrames {
    /// Their protection, where they have one.
    const fn protects(&self) -> Option<&ManagementProtection> {
        match self {
            Self::Open => None,
            Self::Protected(protection) => Some(protection),
        }
    }

    const fn protection(&self) -> FrameProtection {
        match self {
            Self::Open => FrameProtection::Unprotected,
            Self::Protected(_) => FrameProtection::Protected,
        }
    }
}

/// A protected link's supplicant and its group key's handshake.
struct ConnectedRsn {
    management: ManagementFrames,
    supplicant: RsnConnectedSupplicant,
    /// What the access point said of its network in a Message 3.
    transition: PersonalTransition,
    rekey: Rekey,
    /// The keys that the engine has yet to get: they go before the next answer, whichever it is.
    brings: Brings,
    pairwise: PairwiseResponse,
    /// The group keys whose turn is yet to come.
    waiting: WaitingKeys,
}

impl ConnectedRsn {
    /// Whether a handshake goes on, an answer of one is owed, or keys wait for their turn.
    const fn is_busy(&self) -> bool {
        !matches!(
            (&self.rekey, &self.pairwise),
            (Rekey::None, PairwiseResponse::None)
        ) || !self.waiting.is_empty()
    }

    /// The waiting keys whose turn it is, once no answer of theirs is out: they are installed from where they wait.
    fn due(&self) -> Option<(Kind, &Arrived)> {
        if !matches!(self.rekey, Rekey::None)
            || matches!(self.pairwise, PairwiseResponse::AwaitSent)
        {
            return None;
        }
        self.waiting.first()
    }

    /// The keys that wait of `kind` are installed: `group` is told to the engine before the answer that they are owed.
    /// Their place is free then, so what comes from now on waits behind that answer.
    #[inline(never)]
    fn installs(&mut self, kind: Kind, group: Option<GroupWord>) {
        let Place::Waits(Arrived { keys, protection }) = self.waiting.of(kind) else {
            return;
        };
        if let ManagementFrames::Protected(management) = &mut self.management {
            management.install(keys.igtk(), keys.bigtk());
        }
        self.rekey = Rekey::Send(EapolResponse {
            answer: keys.response(),
            protection: *protection,
        });
        *self.waiting.of(kind) = Place::Empty;
        // One that is told already keeps what was to go before the last answer.
        if group.is_some() {
            self.brings = Brings {
                group_word: group,
                ..core::mem::take(&mut self.brings)
            };
        }
    }

    #[inline(never)]
    fn receive_eapol<E: Engines, R: RandomSource>(
        &mut self,
        (eapol, kept, name): (EapolKeyFrame<'_>, &RsnKept, &[u8]),
        protection: EapolProtection,
        (now, message3): (Instant, Duration),
        lent: &mut StaLent<'_, E, R>,
    ) -> Result<(), EapolRefused<E::Stop>> {
        use oer_protocols_ieee80211_core_security_rsn::EapolKeyMessage;
        let message = eapol.message();
        match (message, protection) {
            // It carries no MIC: one that came open may be anybody's.
            (EapolKeyMessage::PairwiseMessage1, EapolProtection::Pairwise) => {
                let nonce = SupplicantNonce::draw(lent.random)
                    .map_err(|RandomRefused| EapolRefused::ends(StaDisconnectReason::NoRandom))?;
                self.supplicant.on_message1(
                    eapol,
                    (&kept.association, &kept.pmk),
                    nonce,
                    lent.engines,
                )?;
                // A Message 4 still to be sent again is of a handshake the
                // access point has left.
                self.pairwise = PairwiseResponse::Message2;
                return Ok(());
            }
            (EapolKeyMessage::PairwiseMessage3, _) => {
                match self
                    .supplicant
                    .on_message3(eapol, (&kept.association, name), lent.engines)?
                {
                    RsnConnectedMessage3::Renewed(keys) => self.renewed(keys, (now, message3)),
                    RsnConnectedMessage3::Again(keys) => {
                        self.message3_again(Arrived { keys, protection });
                    }
                }
            }
            (EapolKeyMessage::GroupMessage1, EapolProtection::Pairwise) => {
                let keys =
                    self.supplicant
                        .on_group_message1(eapol, &kept.association, lent.engines)?;
                self.waiting.group(Arrived { keys, protection });
            }
            _ => return Err(RsnConnectedSupplicantError::UnsupportedMessage.into()),
        }
        Ok(())
    }

    /// A Message 3 came again: that of the renewal under way owes its Message 4 under the new counter, and
    /// another's keys wait for their turn.
    fn message3_again(&mut self, arrived: Arrived) {
        if let Rekey::Renewal(Renewal { keys, answer, .. }) = &mut self.rekey {
            match answer {
                RenewalAnswer::Owed | RenewalAnswer::Unheard => {
                    keys.group = arrived.keys;
                    *answer = RenewalAnswer::Owed;
                }
                RenewalAnswer::Out => *answer = RenewalAnswer::OutAndOwed(arrived.keys),
                RenewalAnswer::OutAndOwed(newer) => *newer = arrived.keys,
            }
            return;
        }
        if self.pairwise.owed() {
            // The AP has advanced; an unsent older M4 is obsolete.
            self.pairwise = PairwiseResponse::None;
        }
        self.waiting.message3(arrived);
    }

    /// The keys of a renewal's Message 3, verified at `now`: what the station
    /// still owed of an earlier handshake is obsolete, since the access point
    /// now takes what the new PTK authenticates.
    fn renewed(&mut self, keys: RsnPairwiseKeys, (now, within): (Instant, Duration)) {
        let deadline = RsnStaResponseDeadline::start(RsnStaResponseWait::Message3, within, now);
        if let PersonalTransition::Over = keys.transition {
            self.transition = PersonalTransition::Over;
        }
        self.waiting.clear();
        if self.pairwise.owed() {
            self.pairwise = PairwiseResponse::None;
        }
        self.rekey = Rekey::Renewal(Renewal {
            keys,
            answer: RenewalAnswer::Owed,
            deadline,
        });
    }

    /// The time by which the renewal's Message 4 is to be delivered.
    fn renewal_deadline(&self) -> Option<&RsnStaResponseDeadline> {
        match &self.rekey {
            Rekey::Renewal(Renewal { deadline, .. }) => Some(deadline),
            Rekey::None | Rekey::Send(_) | Rekey::AwaitSent => None,
        }
    }

    /// The renewal's Message 4 ended as `outcome` says. One of a renewal that
    /// a newer one replaced changes nothing.
    ///
    /// A delivered one's keys are the engine's: the access point has it and changes its keys, and so
    /// did the station. The renewal stays in its place until [`TransitionContext::renewed`] has read them.
    fn renewal_answered(&mut self, outcome: NullOutcome) -> Option<Delivered> {
        let Rekey::Renewal(renewal) = &mut self.rekey else {
            return None;
        };
        let newer = match core::mem::replace(&mut renewal.answer, RenewalAnswer::Unheard) {
            RenewalAnswer::Owed => {
                renewal.answer = RenewalAnswer::Owed;
                return None;
            }
            RenewalAnswer::OutAndOwed(newer) => Some(newer),
            RenewalAnswer::Out | RenewalAnswer::Unheard => None,
        };
        match (outcome, newer) {
            (NullOutcome::Delivered, newer) => {
                let went = &renewal.keys.group;
                if let ManagementFrames::Protected(management) = &mut self.management {
                    management.install(went.igtk(), went.bigtk());
                }
                Some(Delivered { newer })
            }
            (NullOutcome::Unconfirmed, Some(newer)) => {
                renewal.keys.group = newer;
                renewal.answer = RenewalAnswer::Owed;
                None
            }
            (NullOutcome::Unconfirmed, None) => None,
        }
    }
}

/// What the access point is told of a handshake that ended so. Elements that are not its beacon's have a
/// code of their own (IEEE Std 802.11-2024, 9.4.1.7 and 12.7.6.4, a)).
const fn end_code<S>(end: &RsnStaEnd<S>) -> ReasonCode {
    match end {
        RsnStaEnd::KeyData(
            RsnFrameError::RsnIeMismatch
            | RsnFrameError::RsnxeMismatch
            | RsnFrameError::MissingRsnIe
            | RsnFrameError::MissingRsnxe
            | RsnFrameError::UnexpectedRsnxe
            | RsnFrameError::UnexpectedOverride
            | RsnFrameError::OverriddenMismatch
            | RsnFrameError::MissingName
            | RsnFrameError::DuplicateName
            | RsnFrameError::NameMismatch,
        ) => ReasonCode::HANDSHAKE_ELEMENT_MISMATCH,
        RsnStaEnd::KeyDataTooLong
        | RsnStaEnd::KeyUnwrap(_)
        | RsnStaEnd::KeyData(_)
        | RsnStaEnd::Engine(_) => ReasonCode::UNSPECIFIED,
    }
}

/// What a connected station does with an EAPOL frame that it does not take.
enum EapolRefused<S> {
    /// It drops the frame, and its caller counts it.
    Drops(RsnConnectedSupplicantError<S>),
    /// The link ends for this, and the access point is told so, if anything.
    Ends(StaDisconnectReason, Option<ReasonCode>),
}

impl<S> EapolRefused<S> {
    const fn ends(reason: StaDisconnectReason) -> Self {
        Self::Ends(reason, fault_code(reason))
    }
}

impl<S: Copy> From<RsnConnectedSupplicantError<S>> for EapolRefused<S> {
    fn from(error: RsnConnectedSupplicantError<S>) -> Self {
        if let RsnConnectedSupplicantError::RenewalEnded(end) = &error {
            return Self::Ends(StaDisconnectReason::HandshakeFailed, Some(end_code(end)));
        }
        Self::Drops(error)
    }
}

/// What the access point is told of a protected link that ends by `reason`: a
/// renewal that the station can no longer finish. Every other reason says nothing.
const fn fault_code(reason: StaDisconnectReason) -> Option<ReasonCode> {
    match reason {
        StaDisconnectReason::HandshakeFailed | StaDisconnectReason::NoRandom => {
            Some(ReasonCode::UNSPECIFIED)
        }
        _ => None,
    }
}

/// At most one response of the pairwise handshake is retained: to the
/// completed M3, whose further exact duplicates coalesce while it waits or is in
/// flight, or, once the access point renews the key, to the renewal's M1. A
/// pending response precedes the next group-handshake TX, after any current
/// control TX ends.
enum PairwiseResponse {
    None,
    /// The Message 2 of the pairwise key's renewal, under the key in use.
    Message2,
    /// The Message 4 of the first handshake.
    Message4(EapolResponse),
    AwaitSent,
}

impl PairwiseResponse {
    /// Whether one is to go.
    const fn owed(&self) -> bool {
        matches!(self, Self::Message2 | Self::Message4(_))
    }
}

/// How the MPDU that carried an EAPOL frame was protected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EapolProtection {
    /// It came open, or under the group's key, which every member of the network has: nobody
    /// vouches for its sender.
    Open,
    /// It came to the station alone under the pairwise key.
    Pairwise,
}

/// A message of the connected station's that is owed: it is written and signed as it goes.
#[derive(Clone, Copy)]
struct EapolResponse {
    answer: RsnStaAnswer,
    /// It goes as what it answers came.
    protection: EapolProtection,
}

/// The pairwise key's renewal, from its verified Message 3 to the group key
/// that came with it.
struct Renewal {
    keys: RsnPairwiseKeys,
    /// Message 4, which brings the keys as it is delivered.
    answer: RenewalAnswer,
    /// It is delivered by this deadline, or the station leaves.
    deadline: RsnStaResponseDeadline,
}

/// Where a renewal's Message 4 is.
enum RenewalAnswer {
    /// To be sent.
    Owed,
    /// Out.
    Out,
    /// Out, and Message 3 came again meanwhile with these keys: sent again with them unless the one
    /// that is out is delivered. What is out brings the keys that it was sent with.
    OutAndOwed(RsnGroupKeyInstallRequest),
    /// It ended undelivered: the access point, whose key is probably still
    /// the old one, sends Message 3 again.
    Unheard,
}

/// A renewal's Message 4 was delivered.
struct Delivered {
    /// The group keys of a Message 3 that came again meanwhile.
    newer: Option<RsnGroupKeyInstallRequest>,
}

/// The group key's handshake, or the pairwise key's renewal from its Message 3
/// on, which brings a group key too.
#[expect(
    clippy::large_enum_variant,
    reason = "a renewal changes in the connection's place, sized for it; the station has no allocator"
)]
enum Rekey {
    None,
    /// Group Message 2.
    Send(EapolResponse),
    AwaitSent,
    /// The pairwise key's renewal.
    Renewal(Renewal),
}

/// Whose absences are under way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Whose {
    /// The application's scan: one visit per channel.
    Scan,
    /// One visit of the search for overlapping networks, and what is behind it.
    Overlaps(Behind),
}

/// What waits for a visit of the search to be over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Behind {
    Nothing,
    /// The application's scan, which was asked for meanwhile.
    Scan,
}

/// Whether a connected station visits other channels.
enum Absences<C: InstanceChannel> {
    None,
    Of(Background<C>),
}

/// A connected station's absences: its background scan, or one visit of its search for overlapping networks.
struct Background<C: InstanceChannel> {
    whose: Whose,
    visit: ScanVisit<C>,
    skipped: u8,
    step: BackgroundStep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackgroundStep {
    NeedAbsence,
    /// The last channel was visited.
    Over,
    /// The stay does not run any more: its end's notice follows, and the scan ends with the link.
    AwaitLinkEnd,
    /// Tell the access point the station leaves.
    NeedSleep,
    AwaitSleep,
    NeedReady,
    AwaitStart,
    NeedConfigure,
    AwaitConfigured,
    NeedProbe,
    Listen,
    /// Back home: the network's receive rules, then PM=0.
    NeedHome,
    AwaitHome,
    NeedWake,
    AwaitWake,
    /// The network's own channel: the widened receive rules, a probe and
    /// the dwell, then the network's rules again.
    AwaitWidened,
    HomeProbe {
        until: Instant,
    },
    HomeListen {
        until: Instant,
    },
    Narrow,
    AwaitNarrowed,
}

/// The station leaving its network, and why.
struct Leave {
    reason: StaDisconnectReason,
    step: LeaveStep,
}

/// A Deauthentication to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Deauthentication {
    bssid: Bssid,
    rate: LegacyRate,
    reason_code: ReasonCode,
    protection: FrameProtection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LeaveStep {
    /// The disabled port cannot execute cleanup. Its owner and every retained
    /// frame return through the terminal resource bank.
    Disabled,
    /// The absence's terminal proves the port returned to the home channel.
    AwaitAbsenceEnd(Option<Deauthentication>),
    /// The link ends, and its keys with it. Then the Deauthentication, if any.
    EndLink(Option<Deauthentication>),
    /// A protected one goes under the link's key, before the link ends.
    NeedDeauthentication(Deauthentication),
    AwaitDeauthentication,
    /// The link and its key stay through the protected terminal.
    AwaitProtectedDeauthentication,
    /// The interface is to be left empty.
    NeedStop,
    AwaitStopped,
    NeedRelease,
    /// The lease ends with its notice, which gives the place back.
    AwaitEnd,
}

impl LeaveStep {
    /// Whether the link has a use yet: a protected Deauthentication goes
    /// under its key.
    const fn uses_link(self) -> bool {
        match self {
            Self::AwaitAbsenceEnd(Some(deauthentication))
            | Self::NeedDeauthentication(deauthentication) => {
                matches!(deauthentication.protection, FrameProtection::Protected)
            }
            // It ends the link itself.
            Self::AwaitProtectedDeauthentication => true,
            Self::AwaitAbsenceEnd(None)
            | Self::Disabled
            | Self::EndLink(_)
            | Self::AwaitDeauthentication
            | Self::NeedStop
            | Self::AwaitStopped
            | Self::NeedRelease
            | Self::AwaitEnd => false,
        }
    }
}

/// What the end of a word to the access point says of it.
const fn null_outcome(end: FrameEnd) -> NullOutcome {
    match end {
        FrameEnd::Delivered => NullOutcome::Delivered,
        FrameEnd::NotAcknowledged | FrameEnd::NotSent(_) => NullOutcome::Unconfirmed,
    }
}

/// The pairwise key that the engine installs for `bssid`.
fn new_key(bssid: Bssid, key: Ccmp128Key) -> NewKey {
    NewKey {
        peer: bssid.individual(),
        key,
    }
}

/// Whether `frame` is addressed to one device.
fn to_one(frame: &[u8]) -> bool {
    oer_protocols_ieee80211_wire::frame::DecodedHeader::decode(frame)
        .is_some_and(|header| IndividualAddress::new(header.receiver()).is_some())
}

/// A checked management disconnect from the selected BSS.
fn peer_disconnect(frame: &[u8], local: OwnAddress, bssid: Bssid) -> Option<ReasonCode> {
    oer_protocols_ieee80211_wire::station::parse_sta_disconnect(frame, local, bssid)
        .map(|disconnect| disconnect.reason_code)
}

/// An authenticated message's group key is no key to install: it names a
/// pairwise one, or it is new and its Key RSC is no packet number.
struct NoGroupKey;

impl From<NoGroupKey> for StaDisconnectReason {
    fn from(NoGroupKey: NoGroupKey) -> Self {
        Self::HandshakeFailed
    }
}

/// A group key's checked wire ID and temporal key.
fn group_key(install: &RsnKeyInstall) -> Option<(GroupKeyId, Ccmp128Key)> {
    let RsnKeyKind::Group(key_id) = install.kind() else {
        return None;
    };
    Some((key_id, Ccmp128Key::new(install.key().as_bytes())))
}

/// What ended in the station's world.
#[derive(Clone, Copy)]
enum Done {
    /// The frame of this purpose came to this.
    Frame {
        purpose: TxPurpose,
        end: FrameEnd,
    },
    Command(StaCommand),
    Tick,
    /// The receive rule is set.
    Configured,
    /// The link's data goes.
    Opened,
    /// The interface is empty.
    Stopped,
    /// The access point was told so far where the station is.
    Is(StationIs, FrameEnd),
}

/// An action a state owes.
enum Owed<T: StaTypes, C: InstanceChannel> {
    Command(Command<T, C::Caps>),
    Associated(Peer),
    Notify(StaNotice),
}

/// An action, an internal transition to drain, or an actual wait for input.
enum ActionProgress<A> {
    Action(A),
    Transition,
    Wait,
}

impl<A> From<Option<A>> for ActionProgress<A> {
    fn from(action: Option<A>) -> Self {
        match action {
            Some(action) => Self::Action(action),
            None => Self::Wait,
        }
    }
}

type ActionStep<T, C> = (Change<C>, ActionProgress<Owed<T, C>>);

/// What composition grants one station: its places with the channel
/// arbiter.
pub struct StationResources<'id, T: StaTypes, C: InstanceChannel> {
    /// As the arbiter made them.
    pub places: StationPlaces<'id, T::ArbiterPath>,
    /// What its commands to the engine go with.
    pub permits: StationPermits<T, C::Caps>,
}

/// The proof that a personal station's group-key capacity `GROUPS` is
/// nonzero: a protected station installs the GTK into one of these slots.
///
/// A composition creates it in a `const` item, where a zero capacity fails
/// the build:
///
/// ```
/// use oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity;
/// const GROUPS: GroupCapacity<1> = GroupCapacity::new();
/// # let _ = GROUPS;
/// ```
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity;
/// const GROUPS: GroupCapacity<0> = GroupCapacity::new();
/// ```
#[derive(Clone, Copy, Debug)]
pub struct GroupCapacity<const GROUPS: usize> {
    _proof: (),
}

impl<const GROUPS: usize> GroupCapacity<GROUPS> {
    /// The proof, checked when the constant is evaluated.
    ///
    /// The inline constant also rejects a zero capacity during code
    /// generation when called outside a constant expression.
    #[expect(
        clippy::new_without_default,
        reason = "the proof is made in a const item, not by a default value"
    )]
    pub const fn new() -> Self {
        const {
            if GROUPS == 0 {
                panic!("a station needs a group slot for any protected profile");
            }
        }
        Self { _proof: () }
    }
}

impl<'r, 'id, T: StaTypes, C: InstanceChannel> Station<'r, 'id, T, C> {
    /// End this run after the port's stop: every accepted command ends, and what the station holds of
    /// the channel goes back to `arbiter`, whose own end of the run may lie before this or behind it. A
    /// lease that is not over yet, or whose end was not told yet, comes to the finished station as
    /// every other, by [`StaInput::Arbiter`]. The port's stop is the
    /// end of the run's keys, its receive rule and its values: the station
    /// owes no configuration, key removal or frame to a port which stopped,
    /// and forgets its keys, an operation out included, its configuration
    /// and its HE association, so that the next run starts as the first.
    /// An operation of the curve engine is not the port's: this does not wait
    /// for it, and its completion says nothing. The permits do: they are given with the right that it
    /// brings back ([`Self::computed`]).
    /// It keeps its profile for [`Self::restart`] and its terminal outputs
    /// for [`Self::poll_output`].
    pub fn finish(
        &mut self,
        reason: StaDisconnectReason,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
    ) {
        let notice = match self.finish_commands(reason) {
            Some(notice) => FinalNotice::Owed(notice),
            None => FinalNotice::None,
        };
        self.state = State::Finished(notice);
        self.absence.give_back(arbiter);
        self.lease.give_back(arbiter);
        // The stop rested every key place and the receive rule, and left
        // the values as before the start.
        self.keys.rest();
        self.he = HeldHe::None;
        self.power = NetworkPower::Unlimited;
        // A command on its way ends yet, and its ticket comes back: then the station gives them all
        // ([`StaFinalOutput::Permits`]).
        self.link = LinkCustody::None;
    }

    fn finish_commands(&mut self, reason: StaDisconnectReason) -> Option<StaNotice> {
        self.complete_commands();
        let notice = match self.state {
            State::Idle => None,
            State::Report(existing) => Some(StaNotice::Disconnected(existing)),
            State::Scan(_)
            | State::Join(_)
            | State::Associated(_)
            | State::Leave(_)
            | State::Finished(_) => Some(StaNotice::Disconnected(reason)),
        };
        self.commands.over(reason);
        notice
    }

    /// A finished station's terminal outputs: its accepted requests' ends,
    /// then the one lifecycle notice, and its permits once each command that was on its way ended
    /// ([`StaInput::Ended`]).
    pub fn poll_output(&mut self) -> Option<StaFinalOutput<'id, T, C>> {
        if let Some(terminal) = self.commands.poll() {
            return Some(StaFinalOutput::CommandCompleted(terminal));
        }
        match &mut self.state {
            State::Finished(notice) => match notice.give() {
                Some(notice) => Some(StaFinalOutput::Notify(notice)),
                None => self.courier.give().map(StaFinalOutput::Permits),
            },
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Associated(_)
            | State::Leave(_)
            | State::Report(_) => None,
        }
    }

    /// The finished station with both its places home and its permits given, which alone restarts.
    ///
    /// # Errors
    ///
    /// The station runs, or what is out, and what brings it.
    pub fn rested(&mut self) -> Result<Rested<'_, 'r, 'id, T, C>, NotRested> {
        let State::Finished(_) = &self.state else {
            return Err(NotRested::Runs);
        };
        let still = StillOut {
            lease: match &self.lease {
                LeaseRight::Home(_) => PlaceAt::Home,
                LeaseRight::Visits(_) | LeaseRight::Stays(_) | LeaseRight::Returning => {
                    PlaceAt::Out
                }
            },
            absence: match &self.absence {
                AbsenceRight::Home(_) => PlaceAt::Home,
                AbsenceRight::Away(_) | AbsenceRight::Asleep | AbsenceRight::Returning => {
                    PlaceAt::Out
                }
            },
            permits: self.courier.whereabouts(),
        };
        match still {
            StillOut {
                lease: PlaceAt::Home,
                absence: PlaceAt::Home,
                permits: PermitsAt::Given,
            } => Ok(Rested(self)),
            _ => Err(NotRested::Out(still)),
        }
    }

    /// Build the station in `room`, where it stays. It has no profile until
    /// [`Self::connect`]; `capacity` proves the group-key slots every
    /// protected profile needs. Its keys are erased as its handle is let go.
    #[doc = include_str!("machine/resources_contracts.md")]
    pub fn build<const GROUPS: usize>(
        room: &'r mut MaybeUninit<StationRoom<'r, 'id, T, C>>,
        config: StaConfig<C>,
        resources: StationResources<'id, T, C>,
        _capacity: GroupCapacity<GROUPS>,
    ) -> (
        Occupied<'r, Self>,
        StaCommandCredits<'id, T::ConfigurationPath>,
    ) {
        const {
            let _: (
                SupportedFilter<C::Caps, StationRole>,
                SupportedFilter<C::Caps, StationRole>,
            ) = (Rules::<C::Caps>::MEMBER, Rules::<C::Caps>::WIDENED);
            if <C::Caps as Ieee80211Capabilities>::CAPS
                .max_mpdu_length
                .get()
                < STA_FRAME_CAPACITY
            {
                panic!("a transmit buffer of the port holds the station's longest frame");
            }
        }
        let StationResources { places, permits } = resources;
        let StationRoom {
            station,
            config: config_place,
            scan,
            pmksa,
            tx_agreements,
            reports,
        } = room.write(StationRoom::EMPTY);
        let negotiates = config.tx_block_ack;
        let (commands, credits) = Commands::new();
        (
            Occupied::fill(
                station,
                Self {
                    config: Occupied::fill(config_place, config),
                    network: None,
                    state: State::Idle,
                    keys: Keys::new(),
                    courier: Courier::new(permits),
                    lease: LeaseRight::Home(places.lease),
                    absence: AbsenceRight::Home(places.absence),
                    commands,
                    scan: ScanTable::new(scan),
                    pmksa: Occupied::fill(pmksa, StaPmksaCache::new()),
                    tx_agreements: negotiates
                        .map(|policy| Occupied::fill(tx_agreements, Negotiator::new(policy))),
                    reports,
                    epochs: LinkEpochs::new(),
                    link: LinkCustody::None,
                    he: HeldHe::None,
                    power: NetworkPower::Unlimited,
                    past: Past::NONE,
                },
            ),
            credits,
        )
    }

    /// The channel that the scan of the next Connect begins on: where a radio that does not run is to
    /// begin for it.
    pub fn begins_on(&self) -> C {
        ScanVisit::from(self.config.channels, self.past.linked).channel
    }

    /// Where the permits of its commands to the engine are: none is on its way unless they are
    /// [`PermitsAt::Out`].
    pub const fn permits_at(&self) -> PermitsAt {
        self.courier.whereabouts()
    }

    /// Whether the station is connected.
    pub const fn is_connected(&self) -> bool {
        match &self.state {
            State::Associated(associated) => associated.link.stands(),
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => false,
        }
    }

    /// The access point of the associated station, as its association made
    /// it: during the handshake and once connected.
    pub const fn peer(&self) -> Option<&Peer> {
        match &self.state {
            State::Associated(associated) => Some(&associated.member.peer),
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => None,
        }
    }

    /// The next word that the engine is owed of the link: that it is made, once the station
    /// associated; that its data goes, on an open network, where no message says so; other rules of the
    /// air; and its end, once the station left. Each waits for the ticket of its kind.
    fn owe_link(&mut self) -> Option<Command<T, C::Caps>> {
        let (used, associated) = match &self.state {
            State::Associated(associated) => (true, Some(associated)),
            State::Leave(leave) => (leave.step.uses_link(), None),
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Report(_)
            | State::Finished(_) => (false, None),
        };
        match &mut self.link {
            LinkCustody::None => {
                let associated = associated?;
                let (own, tx) = (self.config.address, self.tx_agreements.as_deref());
                let made = |room| link_made(room, own, associated, tx);
                let bss = associated.member.bss;
                let command = self.courier.link(made)?;
                self.link = LinkCustody::Lent {
                    data: DataGoes::NotYet,
                    bss,
                };
                Some(command)
            }
            LinkCustody::Lent { .. } if !used => {
                let command = self.courier.unlink()?;
                self.link = LinkCustody::Ending;
                Some(command)
            }
            LinkCustody::Lent { data, bss, .. } => {
                let member = &associated?.member;
                let link = associated?.link.seen()?;
                if *data == DataGoes::NotYet
                    && let Some(when) = link.lets_go()
                {
                    let command = self.courier.release(when)?;
                    *data = DataGoes::Goes;
                    return Some(command);
                }
                if *bss == member.bss {
                    return None;
                }
                // What the engine starts from now on goes by what the access point announced.
                let command = self
                    .courier
                    .link(|room| Occupied::fill(room, LinkFacts::Follows(member.bss)))?;
                *bss = member.bss;
                Some(command)
            }
            LinkCustody::Ending => None,
        }
    }

    /// The next word that the port is owed of the network's color: another one than it was told, once a beacon of the
    /// network named it.
    fn owe_color(&mut self) -> Option<Command<T, C::Caps>> {
        let State::Associated(Associated { member, .. }) = &self.state else {
            return None;
        };
        let color = member.peer.associated.format.he()?.association.color();
        if self.he == HeldHe::Of(color) {
            return None;
        }
        let command = self.courier.he(StationHe::Color(color))?;
        self.he = HeldHe::Of(color);
        Some(command)
    }

    /// The next word that the port is owed of what the network lets the station send at.
    fn owe_power(&mut self) -> Option<Command<T, C::Caps>> {
        let State::Associated(Associated { member, .. }) = &self.state else {
            return None;
        };
        let limit = member.power;
        if self.power == limit {
            return None;
        }
        let command = self.courier.power(limit)?;
        self.power = limit;
        Some(command)
    }

    /// The next word that the engine is owed about the station's transmit agreements: what a TID has, at
    /// every end of its negotiation, whatever it came to, and of its agreement; then which TIDs it
    /// watches, once nothing else is owed or awaited of them.
    fn owe_agreement(&mut self, now: Instant) -> Option<Command<T, C::Caps>> {
        let State::Associated(Associated { link, .. }) = &self.state else {
            return None;
        };
        let connected = link.seen()?;
        let LinkCustody::Lent { .. } = &self.link else {
            return None;
        };
        let tx = self.tx_agreements.as_deref_mut()?;
        // Here, and not with what it owes the access point: a station that is silent waits no longer
        // for an answer than another.
        tx.tick(now);
        if let Some((tid, agreed)) = tx.tells() {
            let command = self.courier.agreement(tid, agreed)?;
            tx.told(tid);
            return Some(command);
        }
        let of = tx.watch().filter(|_| connected.stands())?;
        self.courier.watch(self.epochs.current(), of)
    }

    #[cfg(test)]
    /// The security policy of the current profile, if any.
    fn policy(&self) -> Option<StaSecurityPolicy> {
        self.network
            .as_ref()
            .map(|known| known.profile.security.policy())
    }

    /// Join `network`. The station keeps a copy of it, and what it knows of it where it is the one that it knows
    /// ([`StaProfile::is`]): its PMKSAs, the channel of the last link, and that its transition is over. Those of another are
    /// forgotten.
    ///
    /// # Errors
    ///
    /// The station is not idle: the credit comes back, and it keeps the network that it has.
    #[inline(never)]
    pub fn connect(
        &mut self,
        now: Instant,
        correlation: u64,
        credit: StaCommandCredit<'id, T::ConfigurationPath, ConnectCommand>,
        network: &StaProfile<C::Caps>,
    ) -> Result<GivenNetwork, StaCommandRefused<'id, T::ConfigurationPath>> {
        self.complete_commands();
        let request = StaRequest::new(correlation, credit);
        let reason = match &self.state {
            State::Idle => None,
            State::Associated(associated) if associated.link.stands() => {
                Some(CommandRefusal::AlreadyConnected)
            }
            State::Scan(_)
            | State::Join(_)
            | State::Associated(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => Some(CommandRefusal::Transitioning),
        };
        if let Some(reason) = reason {
            return Err(StaCommandRefused { request, reason });
        }
        let given = match &self.network {
            Some(known) if known.is(network) => GivenNetwork::TheSame,
            known => {
                if let Some(previous) = known {
                    self.pmksa.forget_context(&previous.profile.ssid);
                }
                self.network = Some(Known {
                    profile: network.duplicate(),
                    transition: PersonalTransition::Unsaid,
                });
                self.past = Past::NONE;
                GivenNetwork::Another
            }
        };
        self.admits(now, request)?;
        Ok(given)
    }

    /// Ask what a link is for: a scan beside it, or its end. Reserves its terminal before changing protocol state.
    ///
    /// # Errors
    ///
    /// Why not: the same request comes back, and owes no terminal.
    #[inline(never)]
    pub fn command(
        &mut self,
        now: Instant,
        correlation: u64,
        asked: OfALink<'id, T::ConfigurationPath>,
    ) -> Result<(), StaCommandRefused<'id, T::ConfigurationPath>> {
        self.complete_commands();
        let reason = match (&asked, &self.state) {
            (OfALink::Disconnect(_), State::Associated(_) | State::Scan(_) | State::Join(_)) => {
                None
            }
            (OfALink::Disconnect(_), State::Idle) => Some(CommandRefusal::NotConnected),
            (OfALink::Disconnect(_), _) => Some(CommandRefusal::Transitioning),
            (OfALink::BackgroundScan(_), State::Associated(associated))
                if associated.link.stands() =>
            {
                None
            }
            (OfALink::BackgroundScan(_), _) => Some(CommandRefusal::NotConnected),
        };
        let request = StaRequest::new(correlation, asked);
        if let Some(reason) = reason {
            return Err(StaCommandRefused { request, reason });
        }
        self.admits(now, request)
    }

    /// Take the step of `request`, whose state was looked at.
    fn admits(
        &mut self,
        now: Instant,
        request: StaRequest<'id, T::ConfigurationPath>,
    ) -> Result<(), StaCommandRefused<'id, T::ConfigurationPath>> {
        let command = request.command();
        // A station without a network has no link, and no step to take.
        let Some((mut context, state)) = self.transition() else {
            let reason = CommandRefusal::NotConnected;
            return Err(StaCommandRefused { request, reason });
        };
        context.commands.reserve(request);
        let change = context.step(state, now, Done::Command(command));
        context.change(state, change);
        self.complete_commands();
        Ok(())
    }

    /// Record terminal outcomes before a later input can change their state.
    fn complete_commands(&mut self) {
        match &self.state {
            State::Associated(Associated { member, link })
                if let Some(connected) = link.seen()
                    && connected.stands() =>
            {
                if let Some(connect) = self.commands.awaited(StaCommand::Connect) {
                    connect.ends(StaCommandOutcome::Connected {
                        bssid: member.network.bssid(),
                        channel: member.channel.channel(),
                        phy: member.peer.associated.format.mode(),
                        demand: member.peer.associated.demand,
                        security: connected.security(),
                    });
                }
            }
            State::Leave(leave) => {
                let interrupted = Some(BackgroundScanEnd::LinkEnded(leave.reason));
                self.commands.scan_ends(interrupted);
            }
            State::Report(reason) => self.commands.over(*reason),
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Associated(_)
            | State::Finished(_) => {}
        }
    }

    /// Take one input at `now`.
    pub fn input(
        &mut self,
        now: Instant,
        input: StaInput<'id, T, C>,
        events: &mut impl EventSink<StaEvent>,
    ) {
        let Some((mut context, state)) = self.transition() else {
            self.comes_home(input);
            return;
        };
        context.input_event(state, now, input, events);
        context.report_step(state, now, events);
        self.complete_commands();
    }

    /// The input of a station without a network, which never asked for anything: what it brings is kept,
    /// and there is no state that it changes.
    fn comes_home(&mut self, input: StaInput<'id, T, C>) {
        match input {
            StaInput::Ended(end) => {
                let _: Option<Ended> = self.courier.ended(end);
            }
            StaInput::Arbiter(
                StationNotice::LeaseEnded(place) | StationNotice::LeaseCancelled(_, place),
            ) => self.lease = LeaseRight::Home(place),
            StaInput::Arbiter(
                StationNotice::AbsenceEnded(place)
                | StationNotice::AbsenceCancelled(_, place)
                | StationNotice::SleepEnded(_, place),
            ) => self.absence = AbsenceRight::Home(place),
            StaInput::Tick
            | StaInput::Arbiter(
                StationNotice::LeaseStarted
                | StationNotice::AbsenceStarted
                | StationNotice::Moved(_)
                | StationNotice::Leave(_),
            ) => {}
        }
    }

    /// The operation of [`StaAction::Compute`] ended, and the `right` that it was asked with is back. It
    /// comes for every one, also after the join that asked for it and after the end of a run. One that finds
    /// no exchange with an operation out says nothing: an exchange that began since has none out, for it had
    /// no right to ask. Our Commit draws its numbers from what is `lent`, and its keys are hashed there.
    pub fn computed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        (completion, right): (Completion<StationAsker>, T::Curve),
        lent: StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) {
        self.courier.curve_ended(right);
        let Some((mut context, state)) = self.transition() else {
            return;
        };
        context.computed(state, completion, lent);
        context.report_step(state, now, events);
        self.complete_commands();
    }

    /// Take a received frame that is the station's: a management frame, or an
    /// EAPOL frame of its access point. The data engine hands over both, an
    /// EAPOL frame once its key and its packet number were checked; the
    /// station judges the EAPOL-Key frame in it by its MIC and its replay
    /// counter.
    ///
    /// # Errors
    ///
    /// The frame is neither, or the station's RSN refused it.
    #[inline(never)]
    pub fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        frame: &[u8],
        meta: T::RxMeta,
        mut lent: StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<(), StaRxError<E::Stop>> {
        let Some((mut context, state)) = self.transition() else {
            return Err(
                oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason::NotConnected.into(),
            );
        };
        let result = context.receive_frame(state, now, frame, meta, &mut lent, events);
        context.report_step(state, now, events);
        self.complete_commands();
        result
    }

    /// The next action to carry out at `now`, if any. `None` means a wait
    /// for an input, a returned resource, or the state's deadline.
    ///
    /// What the station wants of the channel it asks of `arbiter` here, and nowhere else. So behind
    /// this the arbiter may owe something, and its deadline may be another. Behind a refusal the
    /// station asks again only once something came to it.
    ///
    /// Internal transitions form an acyclic graph. Join completion enters
    /// Handshake/Connected; preparation failure enters Leave; Leave moves
    /// through EndLink, NeedDeauthentication and NeedStop, or from
    /// NeedRelease to Report. The longest path is five steps: connected
    /// failure, an already ended absence, returned key slots, failed frame
    /// encoding, configuration. Every back edge requires an external
    /// completion or a new command. Associated is its own join step before
    /// either Connected or the first handshake action.
    #[must_use = "perform the returned action before waiting for another input"]
    #[inline(never)]
    pub fn poll_action<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        mut lent: StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Option<StaAction<'_, 'id, T, C>> {
        let owed = loop {
            self.complete_commands();
            if let Some(terminal) = self.commands.poll() {
                return Some(StaAction::CommandCompleted(terminal));
            }
            if let Some(notice) = self
                .takes_wpa3_alone()
                .or_else(|| self.beacons_news())
                .or_else(|| self.air_news(now))
            {
                return Some(StaAction::Notify(notice));
            }
            // The link's change comes first, also after a transition of
            // this call: a station that left asks for its link back before
            // it owes anything that needs it.
            if let State::Associated(Associated { member, .. }) = &mut self.state {
                member.takes_announced_color(now);
            }
            if let Some(command) = self.owe_link() {
                return Some(StaAction::Command(command));
            }
            if let Some(command) = self.owe_color() {
                return Some(StaAction::Command(command));
            }
            if let Some(command) = self.owe_power() {
                return Some(StaAction::Command(command));
            }
            if let Some(command) = self.owe_agreement(now) {
                return Some(StaAction::Command(command));
            }
            let (mut context, state) = self.transition()?;
            // The step is the call's own return place, read in place: an
            // unchanged state's wait, the connected link's every turn,
            // moves neither change nor action.
            let step = context.owe(state, now, arbiter, &mut lent, events);
            let changed = !matches!(step.0, Change::Keep);
            if changed {
                context.change(state, step.0);
            }
            context.report_step(state, now, events);
            match step.1 {
                ActionProgress::Action(owed) => break owed,
                ActionProgress::Transition => continue,
                ActionProgress::Wait => {
                    if changed && let Some(command) = self.owe_link() {
                        return Some(StaAction::Command(command));
                    }
                    // The step may have ended what the engine's watch waited for.
                    if let Some(command) = self.owe_agreement(now) {
                        return Some(StaAction::Command(command));
                    }
                    return self
                        .operation()
                        .map(|(operation, right)| StaAction::Compute(operation, right));
                }
            }
        };
        Some(match owed {
            Owed::Command(command) => StaAction::Command(command),
            Owed::Notify(notice) => StaAction::Notify(notice),
            Owed::Associated(peer) => StaAction::Associated(peer),
        })
    }

    /// A silence of the network begins or ends by `now`; told where the application would wait and not know
    /// for what.
    fn air_news(&mut self, now: Instant) -> Option<StaNotice> {
        let State::Associated(associated) = &mut self.state else {
            return None;
        };
        let lasted = associated.member.quiets.passes(now);
        let Now::Up(member, Up { connected, .. }) = associated.now() else {
            return None;
        };
        let Standing::Stands(watch) = &mut connected.standing else {
            return None;
        };
        if let Some(lasted) = lasted {
            // The access point was silent too, and nothing could be asked of it.
            watch.delayed(lasted);
        }
        member.quiets.news().map(StaNotice::Air)
    }

    /// The beacons of the link that stands are read otherwise than the application was told last.
    fn beacons_news(&mut self) -> Option<StaNotice> {
        let State::Associated(Associated {
            link:
                Link::Rsn(
                    _,
                    RsnStep::Connected(
                        Connected {
                            standing: Standing::Stands(_),
                            ..
                        },
                        ConnectedRsn {
                            management: ManagementFrames::Protected(protection),
                            ..
                        },
                    ),
                ),
            ..
        }) = &mut self.state
        else {
            return None;
        };
        protection.beacons.news().map(StaNotice::Beacons)
    }

    /// The network of the link that stands said that its transition is over: the profile loses its
    /// pre-shared key, whose erasure is its drop. A profile without one has nothing to lose, so this is said
    /// once.
    ///
    /// SOURCE: Wi-Fi Alliance, WPA3 Specification 4.0, 9.3.2. The bits of modes that no station of ours has change
    /// nothing.
    fn takes_wpa3_alone(&mut self) -> Option<StaNotice> {
        let State::Associated(Associated {
            link:
                Link::Rsn(
                    _,
                    RsnStep::Connected(
                        Connected {
                            standing: Standing::Stands(_),
                            ..
                        },
                        ConnectedRsn {
                            transition: PersonalTransition::Over,
                            ..
                        },
                    ),
                ),
            ..
        }) = &self.state
        else {
            return None;
        };
        let Known {
            profile,
            transition,
        } = self.network.as_mut()?;
        let StaSecurity::Wpa2AndWpa3 { credential, .. } = &profile.security else {
            return None;
        };
        let credential = credential.duplicate();
        profile.security = StaSecurity::Wpa3 { credential };
        *transition = PersonalTransition::Over;
        Some(StaNotice::TransitionOver)
    }

    /// The operation that the join's SAE exchange computes next, with the right to ask for it: none while
    /// the right is out, with an operation of this exchange or of one before it.
    fn operation(&mut self) -> Option<(Operation<'_, StationAsker>, T::Curve)> {
        let State::Join(Join {
            step: JoinStep::Sae(authentication),
            ..
        }) = &mut self.state
        else {
            return None;
        };
        if !self.courier.may_compute() {
            return None;
        }
        let operation = authentication.operation()?;
        // It is here, so it goes with the operation.
        Some((operation, self.courier.curve()?))
    }

    /// When the station next needs a [`StaInput::Tick`], even without an
    /// event.
    /// What it owes now is not a deadline: poll it first ([`Self::poll_action`]).
    pub fn poll_deadline(&self) -> Option<Instant> {
        match &self.state {
            State::Join(Join {
                step: JoinStep::Authenticate(authentication, _),
                ..
            }) => authentication.next_deadline(),
            State::Join(Join {
                step: JoinStep::Associate(runtime, _),
                ..
            }) => runtime.next_deadline(),
            State::Join(Join {
                step: JoinStep::Sae(authentication),
                ..
            }) => authentication.next_deadline(),
            State::Join(Join {
                step: JoinStep::RetryAt(at),
                ..
            }) => Some(*at),
            State::Scan(Scan {
                step: ScanStep::NeedProbe { until } | ScanStep::Listen { until },
                ..
            }) => Some(*until),
            State::Associated(Associated {
                member,
                link: Link::Rsn(_, RsnStep::Handshake(Handshake { deadline, .. })),
            }) => crate::time::earliest(Some(deadline.deadline()), member.quiets.deadline()),
            State::Associated(Associated { member, link }) => {
                let connected = link.seen()?;
                let recolors = member.recolors.at();
                if let Standing::Confirms(deadline) = connected.standing {
                    return crate::time::earliest(
                        crate::time::earliest(Some(deadline.deadline()), recolors),
                        member.quiets.deadline(),
                    );
                }
                let background = match &connected.background {
                    Absences::Of(Background {
                        step:
                            BackgroundStep::HomeProbe { until } | BackgroundStep::HomeListen { until },
                        ..
                    }) => Some(*until),
                    Absences::Of(_) | Absences::None => None,
                };
                let room = frame_room((member, &connected), &self.absence, &self.courier);
                let management = management_protection(connected)
                    .and_then(|management| management.deadline(room));
                let agreements =
                    agreements_room((member, &connected), &self.absence, &self.courier);
                let tx_block_ack = self
                    .tx_agreements
                    .as_deref()
                    .and_then(|tx| match agreements {
                        SendRoom::Free => crate::time::earliest(tx.deadline(), tx.asks_at()),
                        SendRoom::Blocked => tx.deadline(),
                    });
                let renewal = connected
                    .rsn
                    .and_then(|(_, rsn)| rsn.renewal_deadline())
                    .map(RsnStaResponseDeadline::deadline);
                let watch = match &connected.standing {
                    Standing::Stands(watch) => {
                        let goes = match room {
                            SendRoom::Blocked if !connected.is_silent(member) => ProbeGoes::Later,
                            SendRoom::Free | SendRoom::Blocked => ProbeGoes::Now,
                        };
                        let widens = match connected.moves {
                            Moves::Widens { from, .. } => Some(from),
                            _ => None,
                        };
                        let watch = match member.quiets.runs() {
                            true => None,
                            false => watch.deadline(goes, &self.config.policy.link),
                        };
                        crate::time::earliest(
                            crate::time::earliest(watch, connected.rests.until()),
                            crate::time::earliest(widens, member.quiets.deadline()),
                        )
                    }
                    Standing::Confirms(_) | Standing::Tells | Standing::Reports => None,
                };
                let overlaps = if matches!(connected.background, Absences::Of(_))
                    || !connected.stands()
                    || connected.is_silent(member)
                {
                    None
                } else {
                    connected.overlaps.deadline()
                };
                let sleeps = connected.sleeper.deadline(&self.config.power_save);
                let absences = crate::time::earliest(background, overlaps);
                let absences = crate::time::earliest(absences, sleeps);
                crate::time::earliest(
                    crate::time::earliest(crate::time::earliest(absences, watch), management),
                    crate::time::earliest(crate::time::earliest(tx_block_ack, renewal), recolors),
                )
            }
            State::Join(Join {
                step:
                    JoinStep::NeedLease
                    | JoinStep::AwaitStart
                    | JoinStep::NeedHe
                    | JoinStep::NeedPower
                    | JoinStep::NeedConfigure
                    | JoinStep::AwaitConfigured
                    | JoinStep::Associated(..),
                ..
            })
            | State::Scan(Scan {
                step:
                    ScanStep::NeedLease
                    | ScanStep::AwaitStart
                    | ScanStep::NeedConfigure
                    | ScanStep::AwaitConfigured
                    | ScanStep::NeedRelease
                    | ScanStep::AwaitEnd,
                ..
            })
            | State::Idle
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => None,
        }
    }

    /// The station's state and what its steps are lent; `None` without a network, where there is no step to
    /// take.
    fn transition(&mut self) -> Option<Transition<'_, 'r, 'id, T, C>> {
        let profile = &self.network.as_ref()?.profile;
        Some((
            TransitionContext {
                config: &self.config,
                profile,
                keys: &mut self.keys,
                courier: &mut self.courier,
                lease: &mut self.lease,
                absence: &mut self.absence,
                commands: &mut self.commands,
                scan: &mut self.scan,
                pmksa: &mut self.pmksa,
                tx_agreements: self.tx_agreements.as_deref_mut(),
                reports: self.reports,
                epochs: &mut self.epochs,
                link: &mut self.link,
                he: &mut self.he,
                power: &mut self.power,
                past: &mut self.past,
            },
            &mut self.state,
        ))
    }
}

/// The station's state, and what a step of it is lent.
type Transition<'s, 'r, 'id, T, C> = (TransitionContext<'s, 'r, 'id, T, C>, &'s mut State<C>);

/// Disjoint resource loans used while the resident phase is mutably borrowed.
struct TransitionContext<'s, 'r, 'id, T: StaTypes, C: InstanceChannel> {
    config: &'s StaConfig<C>,
    /// The network that its Connect was admitted with: only an idle station takes another.
    profile: &'s StaProfile<C::Caps>,
    keys: &'s mut Keys,
    /// The tickets of its commands to the engine, and its frame's block.
    courier: &'s mut Courier<T, C::Caps>,
    lease: &'s mut LeaseRight<'id, C, T::ArbiterPath>,
    absence: &'s mut AbsenceRight<'id, T::ArbiterPath>,
    /// Each admitted application request reserves its own terminal cell.
    commands: &'s mut Commands<'id, T::ConfigurationPath>,
    scan: &'s mut ScanTable<'r, SCAN_CAPACITY>,
    pmksa: &'s mut StaPmksaCache,
    /// Its transmit agreements; none of a station that negotiates none.
    tx_agreements: Option<&'s mut Negotiator>,
    reports: &'s mut MeasurementReports,
    epochs: &'s mut LinkEpochs,
    /// Who holds the connected link.
    link: &'s mut LinkCustody<C::Caps>,
    /// The HE BSS or association that the port holds of the station's.
    he: &'s mut HeldHe,
    /// What the port was told last that the network lets the station send at.
    power: &'s mut NetworkPower,
    past: &'s mut Past,
}

impl<'s, 'r, 'id, T: StaTypes, C: InstanceChannel> TransitionContext<'s, 'r, 'id, T, C> {
    /// Apply `change` to `state`, the one way a state gives way to another.
    fn change(&mut self, state: &mut State<C>, change: Change<C>) {
        if let Change::Leave { reason, .. } = &change
            && reason.forgets_the_key()
            && let Some(bssid) = state.joined()
        {
            self.pmksa.remove(bssid);
        }
        state.apply(change);
    }

    /// The security policy the scan selects and the join associates with.
    const fn policy(&self) -> StaSecurityPolicy {
        self.profile.security.policy()
    }

    /// `channel` as the station may stand on it: its primary alone where it may not at 40 MHz. `None`:
    /// not at all.
    fn tuned(&self, channel: Channel) -> Option<C> {
        let scanned = self.config.channels.iter().map(|scanned| scanned.channel);
        let mut wide = self.config.wide_channels.iter().copied();
        let stands = |other: &C| other.channel().primary() == channel.primary();
        wide.find(|wide| wide.channel() == channel)
            .or_else(|| scanned.into_iter().find(stands))
    }

    /// Report `state`'s step of a connect at `now`.
    #[inline(always)]
    fn report_step(&self, state: &State<C>, now: Instant, events: &mut impl EventSink<StaEvent>) {
        report(events, || {
            let (step, channel) = self.connect_step(state);
            StaEvent::ConnectStep {
                at: now,
                step,
                channel,
            }
        });
    }

    /// `state`'s step of a connect and the channel it is on.
    fn connect_step(&self, state: &State<C>) -> (ConnectStep, Option<Channel>) {
        match state {
            State::Scan(scan) => (
                match scan.step {
                    ScanStep::NeedLease => ConnectStep::ScanAsk,
                    ScanStep::AwaitStart => ConnectStep::ScanTune,
                    ScanStep::NeedConfigure | ScanStep::AwaitConfigured => {
                        ConnectStep::ScanConfigure
                    }
                    ScanStep::NeedProbe { .. } => ConnectStep::ScanProbe,
                    ScanStep::Listen { .. } | ScanStep::NeedRelease | ScanStep::AwaitEnd => {
                        ConnectStep::ScanListen
                    }
                },
                Some(scan.visit.channel.channel()),
            ),
            State::Join(join) => (
                match join.step {
                    JoinStep::NeedLease | JoinStep::RetryAt(_) => ConnectStep::JoinAsk,
                    JoinStep::AwaitStart => ConnectStep::JoinTune,
                    JoinStep::NeedHe
                    | JoinStep::NeedPower
                    | JoinStep::NeedConfigure
                    | JoinStep::AwaitConfigured => ConnectStep::JoinConfigure,
                    JoinStep::Authenticate(..) | JoinStep::Sae(_) => ConnectStep::Authenticate,
                    JoinStep::Associate(..) => ConnectStep::Associate,
                    JoinStep::Associated(..) => ConnectStep::StartLink,
                },
                Some(join.channel.channel()),
            ),
            State::Associated(associated) => (
                match associated.link {
                    Link::Rsn(_, RsnStep::Handshake(_)) => ConnectStep::Handshake,
                    Link::Rsn(_, RsnStep::Connected(..)) | Link::Open(_) => ConnectStep::Connected,
                },
                None,
            ),
            State::Idle | State::Leave(_) | State::Report(_) | State::Finished(_) => {
                (ConnectStep::Rest, None)
            }
        }
    }

    #[inline(never)]
    fn input_event(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        input: StaInput<'id, T, C>,
        events: &mut impl EventSink<StaEvent>,
    ) {
        let done = match input {
            // What went with the command is the next one's whatever the state.
            StaInput::Ended(end) => match self.courier.ended(end) {
                Some(Ended::Frame(tag, end)) => {
                    if tag.purpose == TxPurpose::Deauthentication(Ends::Link) {
                        self.unlinked();
                    }
                    if Some(tag.epoch) != connection(state, self.epochs) {
                        return;
                    }
                    if tag.purpose == TxPurpose::Probe {
                        report(events, || StaEvent::ScanProbeEnded { at: now, end });
                    }
                    Done::Frame {
                        purpose: tag.purpose,
                        end,
                    }
                }
                Some(Ended::Asked(epoch, end)) => {
                    if Some(epoch) == connection(state, self.epochs)
                        && let Some(tx) = self.tx_agreements.as_deref_mut()
                    {
                        let end = match end {
                            FrameEnd::Delivered => RequestEnd::Delivered,
                            FrameEnd::NotAcknowledged => RequestEnd::Unanswered,
                            FrameEnd::NotSent(_) => RequestEnd::NotSent,
                        };
                        tx.asked(end, now);
                    }
                    return;
                }
                Some(Ended::Watched(epoch, what)) => {
                    if Some(epoch) == connection(state, self.epochs)
                        && let Some(tx) = self.tx_agreements.as_deref_mut()
                    {
                        match what {
                            Watched::Wants(tids) => tx.wants(tids, now),
                            Watched::Idle(tids) => tx.idle(tids),
                            // The link is over, and what it had with it.
                            Watched::Over => tx.associate(BlockAckAdmission::Refused),
                        }
                    }
                    return;
                }
                Some(Ended::Unlinked) => {
                    self.unlinked();
                    return;
                }
                Some(Ended::Receives(epoch)) => {
                    // A leave waits for no rule: it ends them all.
                    if Some(epoch) != connection(state, self.epochs)
                        || matches!(state, State::Leave(_))
                    {
                        return;
                    }
                    Done::Configured
                }
                Some(Ended::Is(is, end)) => Done::Is(is, end),
                Some(Ended::Idle(epoch)) => {
                    if Some(epoch) == connection(state, self.epochs) {
                        idle(state);
                    }
                    return;
                }
                Some(Ended::Stopped) => Done::Stopped,
                Some(Ended::Released(DataDone::Done)) => Done::Opened,
                // The link was over before anything opened it: its end is told by another word.
                Some(Ended::Released(DataDone::Stopped) | Ended::Told) | None => return,
            },
            StaInput::Tick => Done::Tick,
            StaInput::Arbiter(notice) => {
                self.noticed(state, now, notice);
                return;
            }
        };
        let change = self.step(state, now, done);
        self.change(state, change);
    }

    /// The background scan's step after its absence ended (`end`), cancelled or
    /// not.
    fn absence_over(&mut self, state: &mut State<C>, end: LeaseEnd) {
        let limit = self.config.skipped_absences;
        let connected = match state {
            State::Associated(associated) if associated.link.stands() => {
                let Now::Up(_, up) = associated.now() else {
                    return;
                };
                up.connected
            }
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Associated(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => return,
        };
        let Absences::Of(background) = &mut connected.background else {
            return;
        };
        background.step = if end == LeaseEnd::Cancelled {
            background.skipped = background.skipped.saturating_add(1);
            if connected.power.asleep() {
                // A PM=1 may have reached the access point: wake first.
                BackgroundStep::NeedWake
            } else if let Whose::Overlaps(_) = background.whose {
                BackgroundStep::Over
            } else if background.skipped >= limit {
                connected.background = Absences::None;
                self.commands
                    .scan_ends(Some(BackgroundScanEnd::CancelledAbsences));
                return;
            } else {
                BackgroundStep::NeedAbsence
            }
        } else {
            background.skipped = 0;
            BackgroundStep::NeedHome
        };
        self.background_done(connected);
    }

    /// A notice of the arbiter.
    #[inline(never)]
    fn noticed(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        notice: StationNotice<'id, C, T::ArbiterPath>,
    ) {
        let change = match notice {
            StationNotice::AbsenceStarted => {
                if let State::Associated(associated) = &mut *state
                    && let Now::Up(_, Up { connected, .. }) = associated.now()
                    && connected.stands()
                    && let Absences::Of(background) = &mut connected.background
                    && background.step == BackgroundStep::AwaitStart
                {
                    background.step = BackgroundStep::NeedConfigure;
                    if let Whose::Overlaps(_) = background.whose {
                        connected.overlaps.began(now);
                    }
                }
                Change::Keep
            }
            StationNotice::AbsenceEnded(place) => {
                *self.absence = AbsenceRight::Home(place);
                self.absence_over(state, LeaseEnd::Ended);
                Change::Keep
            }
            StationNotice::AbsenceCancelled(_, place) => {
                *self.absence = AbsenceRight::Home(place);
                self.absence_over(state, LeaseEnd::Cancelled);
                Change::Keep
            }
            StationNotice::SleepEnded(end, place) => {
                *self.absence = AbsenceRight::Home(place);
                woke(state, end);
                Change::Keep
            }
            StationNotice::LeaseStarted => {
                match &mut *state {
                    State::Scan(scan) if scan.step == ScanStep::AwaitStart => {
                        scan.skipped = 0;
                        scan.step = ScanStep::NeedConfigure;
                    }
                    State::Join(join) if matches!(join.step, JoinStep::AwaitStart) => {
                        join.step = JoinStep::NeedHe;
                    }
                    State::Idle
                    | State::Scan(_)
                    | State::Join(_)
                    | State::Associated(_)
                    | State::Leave(_)
                    | State::Report(_)
                    | State::Finished(_) => {}
                }
                Change::Keep
            }
            StationNotice::LeaseEnded(place) => {
                *self.lease = LeaseRight::Home(place);
                self.lease_ended(state, LeaseEnd::Ended)
            }
            StationNotice::LeaseCancelled(_, place) => {
                *self.lease = LeaseRight::Home(place);
                self.lease_ended(state, LeaseEnd::Cancelled)
            }
            // The stay went along, whatever the link has come to on it.
            StationNotice::Moved(channel) => {
                match &mut *state {
                    State::Join(join) => join.channel = channel,
                    State::Associated(associated) => {
                        let from = associated.member.channel.channel();
                        associated.member.channel = channel;
                        match associated.now() {
                            // No beacon says it before the link stands.
                            Now::Handshake(member, ..) => {
                                if from.primary() != channel.channel().primary() {
                                    member.quiets.left();
                                }
                                member.bss.widest =
                                    member.peer.associated.widest(channel.channel());
                            }
                            Now::Up(member, Up { connected, .. }) => {
                                connected.moves.went(channel, from);
                                if from.primary() != channel.channel().primary() {
                                    member.quiets.left();
                                }
                                if from.primary() == channel.channel().primary() {
                                    let associated = &member.peer.associated;
                                    member.bss.widest = associated.widest(channel.channel());
                                }
                                self.past.linked(channel.channel());
                            }
                        }
                    }
                    State::Idle
                    | State::Scan(_)
                    | State::Leave(_)
                    | State::Report(_)
                    | State::Finished(_) => {}
                }
                Change::Keep
            }
            StationNotice::Leave(reason) => {
                let reason_code = match reason {
                    // Behind a move that did not come about the access point is elsewhere.
                    LeaveReason::Stopped | LeaveReason::PortFailed | LeaveReason::NotMoved => None,
                    LeaveReason::AnotherBand => Some(ReasonCode::DEAUTH_LEAVING),
                };
                match &mut *state {
                    State::Associated(Associated { member, link }) => match link.seen() {
                        Some(link) => leave_connected(
                            member,
                            link,
                            StaDisconnectReason::Arbiter(reason),
                            reason_code,
                        ),
                        None => leave_keyed(
                            StaDisconnectReason::Arbiter(reason),
                            reason_code.map(|reason_code| Deauthentication {
                                bssid: member.network.bssid(),
                                rate: member.rate,
                                reason_code,
                                // It has no key yet to go under.
                                protection: FrameProtection::Unprotected,
                            }),
                        ),
                    },
                    State::Join(_) | State::Scan(_) => {
                        leave_unkeyed(StaDisconnectReason::Arbiter(reason))
                    }
                    State::Idle | State::Leave(_) | State::Report(_) | State::Finished(_) => {
                        Change::Keep
                    }
                }
            }
        };
        self.change(state, change);
    }

    /// The state after the lease ended (`end`): at its own end or cancelled.
    fn lease_ended(&mut self, state: &mut State<C>, end: LeaseEnd) -> Change<C> {
        let lost = StaDisconnectReason::Arbiter(LeaveReason::PortFailed);
        match state {
            // A skipped absence: the same channel again, until too many in
            // a row end the scan with what it found.
            State::Scan(scan) if end == LeaseEnd::Cancelled => {
                let skipped = scan.skipped.saturating_add(1);
                if skipped >= self.config.skipped_absences {
                    let access_point = scan.access_point;
                    self.select(state, ScanCoverage::Partial, access_point)
                } else {
                    Change::Scan(Scan {
                        skipped,
                        step: ScanStep::NeedLease,
                        visit: scan.visit,
                        access_point: scan.access_point,
                    })
                }
            }
            // The visit's listening is over: the next channel.
            State::Scan(scan) => {
                let (visit, access_point) = (scan.visit, scan.access_point);
                self.visited(state, visit, access_point)
            }
            State::Leave(leave) if leave.step == LeaveStep::AwaitEnd => {
                Change::Report(leave.reason)
            }
            // A terminal may arrive while an earlier leave action is still
            // owed. Only AwaitEnd proves that deauthentication and the
            // interface's stop completed; all preceding steps retain their payload.
            State::Leave(_) => Change::Keep,
            // The lease ended without the station's release: the port left;
            // the station leaves, its keys first.
            State::Associated(Associated { member, link }) => match link.seen() {
                Some(link) => leave_connected(member, link, lost, None),
                None => leave_keyed(lost, None),
            },
            State::Join(_) => leave_unkeyed(lost),
            State::Idle | State::Report(_) | State::Finished(_) => Change::Keep,
        }
    }

    /// The state after `done` in `state`.
    #[inline(never)]
    fn step(&mut self, state: &mut State<C>, now: Instant, done: Done) -> Change<C> {
        if let Done::Frame {
            purpose,
            end: FrameEnd::NotSent(why),
        } = done
            && let Some(reason) = refusal(why)
        {
            return self.unsent(state, now, purpose, reason);
        }
        match (&mut *state, done) {
            (State::Idle | State::Report(_), Done::Command(StaCommand::Connect)) => {
                self.epochs.begin();
                self.scan.clear();
                let first = ScanVisit::from(self.config.channels, self.past.linked);
                self.visit(state, Some(first), 0, None)
            }
            (State::Scan(_), Done::Command(StaCommand::Disconnect)) => {
                leave_unkeyed(StaDisconnectReason::Requested)
            }
            (State::Join(_), Done::Command(StaCommand::Disconnect)) => {
                leave_unkeyed(StaDisconnectReason::Requested)
            }
            (State::Scan(scan), Done::Configured) if scan.step == ScanStep::AwaitConfigured => {
                // An absence has its own time, the radio's way there in it.
                let back = self.lease.back();
                scan.step = ScanStep::NeedProbe {
                    until: back.unwrap_or(now.saturating_add(self.config.dwell)),
                };
                Change::Keep
            }
            (State::Join(join), done) => self.join_step(join, now, done),
            (State::Associated(associated), done) => match associated.now() {
                Now::Up(member, up) => self.up_step(member, up, now, done),
                Now::Handshake(member, _, handshake) => match done {
                    Done::Command(StaCommand::Disconnect) => leave_handshake_because(
                        member,
                        StaDisconnectReason::Requested,
                        ReasonCode::DEAUTH_LEAVING,
                    ),
                    Done::Tick
                        if matches!(
                            handshake.deadline.poll(now),
                            RsnStaDeadlineEvent::Expired { .. }
                        ) =>
                    {
                        leave_handshake(member, ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT)
                    }
                    _ => Change::Keep,
                },
            },
            (State::Leave(leave), done) => {
                leave.step = match (leave.step, done) {
                    (
                        LeaveStep::AwaitDeauthentication,
                        Done::Frame {
                            purpose: TxPurpose::Deauthentication(_),
                            ..
                        },
                    ) => LeaveStep::NeedStop,
                    (
                        LeaveStep::AwaitProtectedDeauthentication,
                        Done::Frame {
                            purpose: TxPurpose::Deauthentication(_),
                            ..
                        },
                    ) => LeaveStep::EndLink(None),
                    (LeaveStep::AwaitStopped, Done::Stopped) => LeaveStep::NeedRelease,
                    (step, _) => step,
                };
                Change::Keep
            }
            (_, _) => Change::Keep,
        }
    }

    /// Refusal is a protocol input of its own. In particular, refusing M4
    /// never executes the transition for an accepted TX completion.
    #[inline(never)]
    fn unsent(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        purpose: TxPurpose,
        reason: TxRefusal,
    ) -> Change<C> {
        match (state, purpose) {
            (State::Associated(associated), purpose) => match associated.now() {
                // Every later frame under its key would be refused too, so the link ends, without a
                // Deauthentication under that key.
                Now::Up(member, up) if reason == TxRefusal::NoKey => leave_connected(
                    member,
                    up.seen(),
                    StaDisconnectReason::TransmitRefused(reason),
                    None,
                ),
                Now::Up(member, up)
                    if !up.connected.stands() && purpose == TxPurpose::HandshakeLast =>
                {
                    leave_connected(
                        member,
                        up.seen(),
                        StaDisconnectReason::HandshakeFailed,
                        Some(ReasonCode::UNSPECIFIED),
                    )
                }
                Now::Up(member, mut up)
                    if up.connected.stands()
                        && matches!(
                            purpose,
                            TxPurpose::Connected(_) | TxPurpose::HandshakeLast
                        ) =>
                {
                    let end = FrameEnd::NotAcknowledged;
                    self.confirming_step(member, &mut up, now, Done::Frame { purpose, end })
                }
                Now::Handshake(member, ..)
                    if matches!(
                        purpose,
                        TxPurpose::HandshakeResponse | TxPurpose::HandshakeLast
                    ) =>
                {
                    leave_handshake(member, ReasonCode::UNSPECIFIED)
                }
                Now::Up(..) | Now::Handshake(..) => Change::Keep,
            },
            (State::Join(join), TxPurpose::Authentication) => match &join.step {
                JoinStep::Authenticate(authentication, _) if authentication.request_out() => {
                    leave_unkeyed(StaDisconnectReason::TransmitRefused(reason))
                }
                // It is of an attempt that is over.
                _ => Change::Keep,
            },
            (State::Join(join), TxPurpose::Association) => match &join.step {
                JoinStep::Associate(runtime, _) if runtime.request_out() => {
                    leave_unkeyed(StaDisconnectReason::TransmitRefused(reason))
                }
                // It is of an attempt that is over.
                _ => Change::Keep,
            },
            (State::Join(_), TxPurpose::SaeAuthentication) => {
                leave_unkeyed(StaDisconnectReason::TransmitRefused(reason))
            }
            (State::Scan(_), TxPurpose::Probe) => {
                leave_unkeyed(StaDisconnectReason::TransmitRefused(reason))
            }
            (State::Leave(leave), TxPurpose::Deauthentication(_)) => {
                leave.step = match leave.step {
                    LeaveStep::AwaitDeauthentication => LeaveStep::NeedStop,
                    LeaveStep::AwaitProtectedDeauthentication => LeaveStep::EndLink(None),
                    step => step,
                };
                Change::Keep
            }
            (_, _) => Change::Keep,
        }
    }

    /// The state of the station `member` with its link after `done`.
    fn up_step(
        &mut self,
        member: &Membership<C>,
        mut up: Up<'_, C>,
        now: Instant,
        done: Done,
    ) -> Change<C> {
        let stands = up.stands();
        match (done, &mut up.connected.background) {
            (Done::Command(StaCommand::Disconnect), _) => leave_connected(
                member,
                up.seen(),
                StaDisconnectReason::Requested,
                Some(ReasonCode::DEAUTH_LEAVING),
            ),
            (Done::Command(StaCommand::BackgroundScan), Absences::None) if stands => {
                self.begins_scan(up.connected);
                Change::Keep
            }
            (
                Done::Command(StaCommand::BackgroundScan),
                Absences::Of(Background {
                    whose: whose @ Whose::Overlaps(_),
                    ..
                }),
            ) => {
                *whose = Whose::Overlaps(Behind::Scan);
                Change::Keep
            }
            (done, _) => self.confirming_step(member, &mut up, now, done),
        }
    }

    /// The installed-key phase still waiting for D4's delivered M4 terminal.
    #[inline(never)]
    fn confirming_step(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        done: Done,
    ) -> Change<C> {
        // The first handshake's last message is an answer of the link's, whatever opened the link
        // meanwhile.
        let (done, last) = match done {
            Done::Frame {
                purpose: TxPurpose::HandshakeLast,
                end,
            } => {
                let purpose = TxPurpose::Connected(Sending::PairwiseResponse);
                (Done::Frame { purpose, end }, Some(end))
            }
            done => (done, None),
        };
        let Standing::Confirms(deadline) = connected.standing else {
            return self.connected_step(member, connected, now, done);
        };
        match done {
            Done::Tick if matches!(deadline.poll(now), RsnStaDeadlineEvent::Expired { .. }) => {
                leave_connected(
                    member,
                    connected.seen(),
                    StaDisconnectReason::HandshakeFailed,
                    Some(ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT),
                )
            }
            Done::Command(StaCommand::Disconnect) => leave_connected(
                member,
                connected.seen(),
                StaDisconnectReason::Requested,
                Some(ReasonCode::DEAUTH_LEAVING),
            ),
            // A frame of the access point's under the key says that it has Message 4.
            Done::Opened => {
                connected.standing = Standing::Tells;
                Change::Keep
            }
            done => {
                let change = self.connected_step(member, connected, now, done);
                if matches!(change, Change::Keep) && last == Some(FrameEnd::Delivered) {
                    connected.standing = Standing::Tells;
                }
                change
            }
        }
    }

    /// The connected state after `done`.
    fn connected_step(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        done: Done,
    ) -> Change<C> {
        if let Done::Frame {
            end: FrameEnd::NotSent(Unsent::Stopped),
            ..
        } = done
        {
            return leave_disabled(connected);
        }
        if matches!(done, Done::Tick)
            && let Protected::Rsn(_, rsn) = &connected.protected
            && let Some(deadline) = rsn.renewal_deadline()
            && matches!(deadline.poll(now), RsnStaDeadlineEvent::Expired { .. })
        {
            return leave_connected(
                member,
                connected.seen(),
                StaDisconnectReason::HandshakeFailed,
                Some(ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT),
            );
        }
        match self.update_connected(connected, now, done) {
            Ok(()) => Change::Keep,
            Err(reason) => leave_connected(member, connected.seen(), reason, fault_code(reason)),
        }
    }

    #[inline(never)]
    fn update_connected(
        &mut self,
        connected: &mut Up<'_, C>,
        now: Instant,
        done: Done,
    ) -> Result<(), StaDisconnectReason> {
        if let Done::Is(is, end) = done {
            self.said(connected, now, (is, null_outcome(end)));
            self.background_done(connected);
            return Ok(());
        }
        let sent = match done {
            Done::Frame {
                purpose: TxPurpose::Connected(sending),
                end,
            } => Some((sending, null_outcome(end))),
            _ => None,
        };
        if let Some((sending, outcome)) = sent {
            connected.transmission = Transmission::Free;
            match sending {
                Sending::GroupResponse | Sending::PairwiseResponse => {
                    if let Protected::Rsn(_, rsn) = &mut connected.protected {
                        if matches!(rsn.rekey, Rekey::AwaitSent) {
                            rsn.rekey = Rekey::None;
                        }
                        if matches!(rsn.pairwise, PairwiseResponse::AwaitSent) {
                            rsn.pairwise = PairwiseResponse::None;
                        }
                    }
                }
                Sending::RenewalMessage4 => {
                    if let Protected::Rsn(_, rsn) = &mut connected.protected
                        && let Some(delivered) = rsn.renewal_answered(outcome)
                    {
                        self.renewed(rsn, delivered)?;
                    }
                }
                Sending::Probe
                | Sending::LinkProbe
                | Sending::SaQuery
                | Sending::Delba
                | Sending::Answer
                | Sending::Overlaps => {}
            }
            self.background_done(connected);
            return Ok(());
        }
        let dwell = self.config.dwell;
        if let Absences::Of(background) = &mut connected.background {
            background.step = match (background.step, done) {
                (BackgroundStep::AwaitConfigured, Done::Configured) => BackgroundStep::NeedProbe,
                (BackgroundStep::AwaitHome, Done::Configured) => BackgroundStep::NeedWake,
                (BackgroundStep::AwaitWidened, Done::Configured) => BackgroundStep::HomeProbe {
                    until: now.saturating_add(dwell),
                },
                (
                    BackgroundStep::HomeProbe { until } | BackgroundStep::HomeListen { until },
                    Done::Tick,
                ) if now >= until => BackgroundStep::Narrow,
                (BackgroundStep::AwaitNarrowed, Done::Configured) => {
                    self.next_visit(background);
                    background.step
                }
                (step, _) => step,
            };
        }
        self.background_done(connected);
        Ok(())
    }

    /// The application's background scan begins.
    fn begins_scan(&mut self, connected: &mut Connected<C>) {
        self.scan.clear();
        connected.background = Absences::Of(Background {
            whose: Whose::Scan,
            visit: ScanVisit::first(self.config.channels),
            skipped: 0,
            step: BackgroundStep::NeedAbsence,
        });
    }

    /// The next visit of the background scan, or its end. The search for overlapping networks makes one at a
    /// time.
    fn next_visit(&self, background: &mut Background<C>) {
        if let Whose::Overlaps(_) = background.whose {
            background.step = BackgroundStep::Over;
            return;
        }
        // A visit that was cancelled is made again.
        let next = if background.skipped > 0 {
            Some(background.visit)
        } else {
            background.visit.next()
        };
        background.step = match next {
            Some(visit) => {
                background.visit = visit;
                BackgroundStep::NeedAbsence
            }
            None => BackgroundStep::Over,
        };
    }

    /// End a background scan that ran out of channels or of tries, or a visit of the search for overlapping
    /// networks that is over.
    fn background_done(&mut self, connected: &mut Connected<C>) {
        let interrupted = match &connected.background {
            Absences::Of(Background {
                whose: Whose::Overlaps(behind),
                step: BackgroundStep::Over,
                skipped,
                ..
            }) => {
                connected.overlaps.visited(match skipped {
                    0 => Visited::Whole,
                    _ => Visited::Cancelled,
                });
                match *behind {
                    Behind::Nothing => connected.background = Absences::None,
                    Behind::Scan => self.begins_scan(connected),
                }
                return;
            }
            Absences::Of(Background {
                whose: Whose::Overlaps(_),
                ..
            }) => return,
            Absences::Of(Background {
                step: BackgroundStep::NeedAbsence,
                skipped,
                ..
            }) if *skipped >= self.config.skipped_absences => {
                Some(BackgroundScanEnd::CancelledAbsences)
            }
            Absences::Of(Background {
                step: BackgroundStep::Over,
                ..
            }) => None,
            Absences::Of(_) | Absences::None => return,
        };
        connected.background = Absences::None;
        self.commands.scan_ends(interrupted);
    }

    /// What follows the visit `visit`, whose listening is over: the join of a candidate that ends the scan, or
    /// the next channel.
    fn visited(
        &mut self,
        state: &mut State<C>,
        visit: ScanVisit<C>,
        access_point: Option<C>,
    ) -> Change<C> {
        if self.ends_early(access_point) && self.joins(state, access_point).is_some() {
            return Change::Keep;
        }
        self.visit(state, visit.next(), 0, access_point)
    }

    /// `state` is the join of the best candidate that the scan found ([`Self::best`]), written from where
    /// that lies in the scan's table. `None`: there is none, and nothing changed.
    fn joins(&mut self, state: &mut State<C>, access_point: Option<C>) -> Option<()> {
        let best = self.best(access_point)?;
        state.join(
            best.observation,
            best.rsn,
            best.channel,
            (best.phy, best.power),
        );
        self.past.last_join = LastJoin::NoLink;
        Some(())
    }

    /// Whether a candidate that was heard ends the scan ([`ScanEnds::AtACandidate`]).
    fn ends_early(&self, access_point: Option<C>) -> bool {
        let ScanEnds::AtACandidate { from } = self.config.scan_ends else {
            return false;
        };
        let beside = access_point.map(|channel| channel.channel().primary());
        self.past.last_join == LastJoin::Linked
            && self.decided().filter_map(Result::ok).any(|candidate| {
                candidate.observation.rssi.is_some_and(|rssi| rssi >= from)
                    && beside.is_none_or(|beside| beside == candidate.observation.channel)
            })
    }

    /// The scan's visit of a channel, or its end behind the last.
    fn visit(
        &mut self,
        state: &mut State<C>,
        visit: Option<ScanVisit<C>>,
        skipped: u8,
        access_point: Option<C>,
    ) -> Change<C> {
        match visit {
            Some(visit) => Change::Scan(Scan {
                visit,
                skipped,
                step: ScanStep::NeedLease,
                access_point,
            }),
            None => self.select(state, ScanCoverage::Complete, access_point),
        }
    }

    /// The network's access points that were heard: those of its SSID and of a security selection that the
    /// station's policy admits, on a channel that the station scans. Each with the decision taken once
    /// from its scan record: how it is joined, or why it is no candidate.
    fn decided(&self) -> impl Iterator<Item = Result<Candidate<'_, C>, NoCandidate>> {
        let StaProfile {
            ssid, phy: request, ..
        } = self.profile;
        let policy = self.policy();
        let channels = self.config.channels;
        let wide = self.config.wide_channels;
        let unmet = self.config.policy.unmet_he;
        (*self.scan).observations().filter_map(move |observation| {
            if observation.record.ssid_bytes() != ssid {
                return None;
            }
            let rsn = match select_association_rsn(&observation.record, policy) {
                Ok(rsn) => rsn,
                Err(StaSecurityError::NoHashToElement) => {
                    return Some(Err(NoCandidate::NoHashToElement));
                }
                Err(_) => return None,
            };
            let scanned = channels
                .iter()
                .copied()
                .find(|scanned| scanned.channel.channel().primary() == observation.channel)?;
            let joins = negotiate(
                request,
                (scanned.he_power, unmet),
                &observation.record,
                wide,
                scanned.channel,
            );
            let joins = joins.map_err(NoCandidate::NotNegotiated);
            Some(joins.map(|(channel, phy)| Candidate {
                observation,
                rsn,
                channel,
                phy,
                power: scanned.power,
            }))
        })
    }

    /// The best of the candidates: the strongest, unless one on the channel of the access point beside
    /// the station is within the margin of it.
    fn best(&self, access_point_channel: Option<C>) -> Option<Candidate<'_, C>> {
        let candidates = || self.decided().filter_map(Result::ok);
        let strongest = candidates().max_by_key(|candidate| candidate.observation.rssi)?;
        // Within the margin of the strongest: a known level no more than the
        // margin below it; an unknown level only beside an unknown strongest.
        let margin = self.config.access_point_margin;
        let within_margin = |rssi: Option<Dbm>| match (rssi, strongest.observation.rssi) {
            (Some(rssi), Some(strongest)) => rssi.within(margin, strongest),
            (_, None) => true,
            (None, Some(_)) => false,
        };
        let beside = access_point_channel.and_then(|channel| {
            candidates()
                .filter(|candidate| candidate.observation.channel == channel.channel().primary())
                .filter(|candidate| within_margin(candidate.observation.rssi))
                .max_by_key(|candidate| candidate.observation.rssi)
        });
        Some(beside.unwrap_or(strongest))
    }

    /// The join of the best candidate that the scan found ([`Self::best`]), or why there is none.
    fn select(
        &mut self,
        state: &mut State<C>,
        scan: ScanCoverage,
        access_point_channel: Option<C>,
    ) -> Change<C> {
        if self.joins(state, access_point_channel).is_some() {
            return Change::Keep;
        }
        // Nobody was taken: the most telling of their refusals, if any.
        let refusals = || self.decided().filter_map(Result::err);
        let is = |why| refusals().any(|refusal| refusal == why);
        let asked = refusals().find_map(|refusal| match refusal {
            NoCandidate::NotNegotiated(NotNegotiated::NotAMember(asked)) => Some(asked),
            NoCandidate::NotNegotiated(_) | NoCandidate::NoHashToElement => None,
        });
        let he_alone = NoCandidate::NotNegotiated(NotNegotiated::HeWithoutHtCapabilities);
        let reason = if is(NoCandidate::NoHashToElement) {
            StaDisconnectReason::NoHashToElement { scan }
        } else if is(he_alone) {
            StaDisconnectReason::HeWithoutHtCapabilities { scan }
        } else if let Some(asked) = asked {
            StaDisconnectReason::NotAMember { asked, scan }
        } else if refusals().next().is_some() {
            StaDisconnectReason::NoAdmittedFormat { scan }
        } else {
            StaDisconnectReason::NotFound { scan }
        };
        leave_unkeyed(reason)
    }

    /// The join's authentication, which is made in the join's place: a cached key's by the Open System, else an SAE
    /// exchange.
    fn begin_authentication(&mut self, join: &mut Join<C>) -> Change<C> {
        let bssid = join.access_point.bssid();
        let profile = self.profile;
        let sae = match join.rsn.security() {
            AssociationSecurity::Rsn(RsnAssociation {
                akm: AssociationAkm::Sae(pwe),
                ..
            }) => Some(pwe),
            AssociationSecurity::Rsn(_) | AssociationSecurity::Open => None,
        };
        let key = match (&profile.security, sae) {
            (StaSecurity::Open, _) => AssociationKey::Open,
            (StaSecurity::Wpa2 { pmk }, _) | (StaSecurity::Wpa2AndWpa3 { pmk, .. }, None) => {
                AssociationKey::Protected(pmk.duplicate())
            }
            (
                StaSecurity::Wpa2AndWpa3 { credential, .. } | StaSecurity::Wpa3 { credential },
                Some(pwe),
            ) => {
                let Some(cached) = self.pmksa.resume(bssid, &profile.ssid) else {
                    let SaeStationCredential {
                        credential,
                        identifier,
                    } = credential;
                    let identifier = identifier.as_ref().map(SaePasswordIdentifier::duplicate);
                    let method = match (pwe, identifier) {
                        (SaePwe::HashToElement, identifier) => {
                            StaSaeMethod::HashToElement(identifier)
                        }
                        (SaePwe::HuntingAndPecking, None) => StaSaeMethod::HuntingAndPecking,
                        // The policy of such a profile takes no such access point.
                        (SaePwe::HuntingAndPecking, Some(_)) => {
                            return leave_unkeyed(StaDisconnectReason::AuthenticationFailed);
                        }
                    };
                    join.step = JoinStep::Sae(StaSaeAuthentication::new(
                        self.config.address,
                        bssid,
                        credential,
                        method,
                    ));
                    return Change::Keep;
                };
                let Some(rsn) = join.rsn.with_pmkid(cached.pmkid()) else {
                    return leave_unkeyed(StaDisconnectReason::AuthenticationFailed);
                };
                join.rsn = rsn;
                AssociationKey::Protected(cached.pmk().duplicate())
            }
            // The profile's own policy chose this access point, and it takes none without SAE.
            (StaSecurity::Wpa3 { .. }, None) => {
                return leave_unkeyed(StaDisconnectReason::AuthenticationFailed);
            }
        };
        join.step = JoinStep::Authenticate(
            StaOpenAuthentication::new(self.config.policy.authentications),
            key,
        );
        Change::Keep
    }

    /// The access point does not go on by the cached key that the join named: the key is forgotten, and the join goes on
    /// at the same access point with a whole SAE exchange, whose association names none (IEEE Std 802.11-2024,
    /// 12.6.8.3: the refusal "allows the non-AP STA to fall back to full SAE authentication"). `None` where the join named
    /// none, so a refusal behind that exchange ends the join.
    fn exchanges_anew(&mut self, join: &mut Join<C>) -> Option<Change<C>> {
        join.rsn = join.rsn.without_pmkid()?;
        self.pmksa.remove(join.access_point.bssid());
        Some(self.begin_authentication(join))
    }

    fn sae_event(&mut self, join: &mut Join<C>, event: StaSaeEvent) -> Change<C> {
        match event {
            StaSaeEvent::Going => Change::Keep,
            StaSaeEvent::Authenticated(keys) => {
                let bssid = join.access_point.bssid();
                self.pmksa.insert(Pmksa::new(
                    bssid,
                    self.profile.ssid.clone(),
                    keys.pmk.duplicate(),
                    keys.pmkid,
                ));
                self.associates(join, AssociationKey::Protected(keys.pmk))
            }
            StaSaeEvent::Failed(reason) => leave_unkeyed(StaDisconnectReason::Sae(reason)),
        }
    }

    /// The join goes on with its association, under `key`.
    fn associates(&self, join: &mut Join<C>, key: AssociationKey) -> Change<C> {
        let protection = match &key {
            AssociationKey::Open => oer_protocols_ieee80211_wire::security::LinkProtection::Open,
            AssociationKey::Protected(_) => {
                oer_protocols_ieee80211_wire::security::LinkProtection::Ccmp
            }
        };
        let bssid = join.access_point.bssid();
        let runtime = StaAssociationRuntime::new(
            self.config.address,
            bssid,
            protection,
            &self.config.policy.association,
        );
        join.step = JoinStep::Associate(runtime, key);
        Change::Keep
    }

    /// The join behind what its Open System authentication came to.
    fn authentication_event(
        &mut self,
        join: &mut Join<C>,
        event: StaAuthenticationEvent,
    ) -> Change<C> {
        match event {
            StaAuthenticationEvent::Going => Change::Keep,
            StaAuthenticationEvent::Authenticated => {
                let JoinStep::Authenticate(_, key) = &join.step else {
                    return Change::Keep;
                };
                let key = key.duplicate();
                self.associates(join, key)
            }
            StaAuthenticationEvent::Failed(failure) => {
                let unkeyed = || leave_unkeyed(StaDisconnectReason::AuthenticationFailed);
                match failure {
                    // An access point that takes no Open System authentication takes no cached key, for one goes by it.
                    StaAuthenticationFailure::Rejected {
                        status_code: StatusCode::UNSUPPORTED_AUTH_ALGORITHM,
                    } => self.exchanges_anew(join).unwrap_or_else(unkeyed),
                    StaAuthenticationFailure::Timeout
                    | StaAuthenticationFailure::PeerDisconnect(_)
                    | StaAuthenticationFailure::Rejected { .. } => unkeyed(),
                }
            }
        }
    }

    /// The join behind `done`. Each step changes where it lies.
    fn join_step(&mut self, join: &mut Join<C>, now: Instant, done: Done) -> Change<C> {
        match (&mut join.step, done) {
            (JoinStep::Sae(authentication), Done::Tick) => {
                let event = authentication.on_deadline(now);
                self.sae_event(join, event)
            }
            (JoinStep::AwaitConfigured, Done::Configured) => self.begin_authentication(join),
            (
                JoinStep::Authenticate(authentication, _),
                Done::Frame {
                    purpose: TxPurpose::Authentication,
                    end,
                },
            ) => {
                let event = if end == FrameEnd::Delivered {
                    authentication.request_heard(now, self.config.policy.authentication.get())
                } else {
                    authentication.request_unheard()
                };
                self.authentication_event(join, event)
            }
            (JoinStep::Authenticate(authentication, _), Done::Tick) => {
                let event = authentication.on_deadline(now);
                self.authentication_event(join, event)
            }
            (
                JoinStep::Associate(runtime, _),
                Done::Frame {
                    purpose: TxPurpose::Association,
                    end,
                },
            ) => {
                if end == FrameEnd::Delivered {
                    runtime.request_heard(now, self.config.policy.association.answer.get());
                    return Change::Keep;
                }
                goes_on(runtime.request_unheard())
            }
            (JoinStep::Associate(runtime, _), Done::Tick) => goes_on(runtime.on_deadline(now)),
            _ => Change::Keep,
        }
    }

    #[inline(never)]
    fn receive_frame<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        frame: &[u8],
        meta: T::RxMeta,
        lent: &mut StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<(), StaRxError<E::Stop>> {
        use oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason;
        let header = match crate::receive::classify(frame)? {
            Received::Management(management) => {
                return self
                    .received_management(state, now, management, meta, lent, events)
                    .map_err(StaRxError::Engine);
            }
            Received::Data(header) => header,
        };
        let bssid = match &*state {
            State::Associated(associated) => associated.member.network.bssid(),
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => return Err(RxDropReason::NotConnected.into()),
        };
        let own = self.config.address;
        let eapol = crate::receive::eapol(
            header,
            own,
            bssid,
            meta.common().crypto,
            self.policy().link_protection(),
        )?;
        // A packet that is refused says nothing of the next of its A-MSDU: the first refusal is told.
        let mut told = Ok(());
        for eapol in eapol {
            let taken = match eapol {
                Ok(Some((packet, protection))) => match EapolKeyFrame::parse(packet) {
                    Ok(packet) => self.receive_eapol(state, now, packet, protection, lent),
                    Err(_) => Err(RxDropReason::Payload.into()),
                },
                Ok(None) => Ok(()),
                Err(reason) => Err(reason.into()),
            };
            told = told.and(taken);
        }
        told
    }

    /// Take one EAPOL packet of the access point's.
    fn receive_eapol<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        packet: EapolKeyFrame<'_>,
        protection: EapolProtection,
        lent: &mut StaLent<'_, E, R>,
    ) -> Result<(), StaRxError<E::Stop>> {
        use oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason;
        let change = match &mut *state {
            State::Associated(Associated {
                member,
                link: Link::Rsn(kept, step @ RsnStep::Handshake(_)),
            }) => self.handshake_eapol((member, kept, step), now, packet, protection, lent.engines),
            State::Associated(Associated {
                link: Link::Open(_),
                ..
            }) => return Err(RxDropReason::Protection.into()),
            State::Associated(Associated {
                member,
                link: Link::Rsn(kept, RsnStep::Connected(connected, rsn)),
            }) => {
                let message3 = self.config.policy.message3;
                let named = (packet, &*kept, self.profile.ssid.as_slice());
                match rsn.receive_eapol(named, protection, (now, message3.get()), lent) {
                    Ok(()) => Change::Keep,
                    Err(EapolRefused::Drops(error)) => return Err(error.into()),
                    Err(EapolRefused::Ends(reason, code)) => {
                        let link = Seen {
                            connected,
                            rsn: Some((kept, rsn)),
                        };
                        leave_connected(member, link, reason, code)
                    }
                }
            }
            // The packet before it ended the link.
            State::Idle
            | State::Scan(_)
            | State::Join(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => Change::Keep,
        };
        self.change(state, change);
        Ok(())
    }

    /// Take a received frame.
    #[inline(never)]
    fn received_management<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        management: Management<'_>,
        meta: T::RxMeta,
        lent: &mut StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<(), E::Stop> {
        let frame = management.frame();
        let change = match &mut *state {
            State::Scan(scan)
                if matches!(
                    scan.step,
                    ScanStep::Listen { .. } | ScanStep::NeedProbe { .. }
                ) =>
            {
                // A connect's scan keeps its table for its own network.
                let ssid = self.profile.ssid.as_slice();
                let subtype = management.subtype();
                let addressing = if management.header().receiver() == self.config.address.get() {
                    crate::events::Addressing::ToUs
                } else {
                    crate::events::Addressing::Overheard
                };
                let policy = self.policy();
                let observation = observe_scan(
                    &mut (*self.scan),
                    management,
                    &meta,
                    (Some(ssid), policy),
                    lent.engines,
                )?;
                report_scan(events, observation);
                report(events, || StaEvent::ScanHeard {
                    at: now,
                    heard: crate::receive::scan_heard(subtype, addressing, &meta, observation),
                });
                Change::Keep
            }
            State::Join(join) => {
                // Each step changes where it lies.
                let bssid = join.access_point.bssid();
                match &mut join.step {
                    JoinStep::Sae(authentication) => {
                        let event =
                            authentication.observe_management_frame(frame, now, lent.engines);
                        self.sae_event(join, event)
                    }
                    JoinStep::Authenticate(authentication, _) => {
                        let local = self.config.address;
                        let event = authentication.observe_management_frame(frame, local, bssid);
                        self.authentication_event(join, event)
                    }
                    JoinStep::Associate(runtime, key) => {
                        match runtime.observe_management_frame(
                            frame,
                            now,
                            &self.config.policy.association,
                        ) {
                            StaAssociationEvent::Going => Change::Keep,
                            StaAssociationEvent::Failed { failure } => {
                                let anew = match failure {
                                    StaAssociationFailure::Rejected {
                                        status_code: StatusCode::INVALID_PMKID,
                                    } => self.exchanges_anew(join),
                                    StaAssociationFailure::Timeout
                                    | StaAssociationFailure::PeerDisconnect(_)
                                    | StaAssociationFailure::Rejected { .. }
                                    | StaAssociationFailure::ComebackRefused { .. }
                                    | StaAssociationFailure::SecurityModeMismatch => None,
                                };
                                anew.unwrap_or_else(|| leave_unkeyed(association_failure(failure)))
                            }
                            StaAssociationEvent::Associated { response } => {
                                let key = key.duplicate();
                                let formats = self.profile.phy.formats();
                                let unmet = self.config.policy.unmet_he;
                                associated(
                                    join,
                                    (formats, unmet),
                                    &response,
                                    meta.link_metric(),
                                    key,
                                )
                            }
                        }
                    }
                    JoinStep::NeedLease
                    | JoinStep::RetryAt(_)
                    | JoinStep::AwaitStart
                    | JoinStep::NeedHe
                    | JoinStep::NeedPower
                    | JoinStep::NeedConfigure
                    | JoinStep::AwaitConfigured
                    | JoinStep::Associated(..) => Change::Keep,
                }
            }
            State::Associated(Associated {
                member,
                link: Link::Rsn(kept, RsnStep::Handshake(_)),
            }) => {
                self.hears_before_the_link(member, management, &meta, now);
                // Where the association protects its management frames, one that comes open before the key
                // is there may be anybody's. The station may discard it (IEEE Std 802.11-2024, 12.6.17),
                // and does. The price: where it was the access point's own, the link ends by the
                // handshake's deadline alone.
                let disconnect = match kept.association.group_management() {
                    Some(_) => None,
                    None => peer_disconnect(frame, self.config.address, member.network.bssid()),
                };
                match disconnect {
                    Some(reason_code) => {
                        leave_keyed(StaDisconnectReason::Peer { reason_code }, None)
                    }
                    None => Change::Keep,
                }
            }
            State::Associated(associated) => match associated.now() {
                Now::Up(member, mut up) => self.connected_received(
                    (member, &mut up),
                    now,
                    management,
                    &meta,
                    lent,
                    events,
                )?,
                Now::Handshake(..) => Change::Keep,
            },
            State::Idle
            | State::Scan(_)
            | State::Leave(_)
            | State::Report(_)
            | State::Finished(_) => Change::Keep,
        };
        self.change(state, change);
        Ok(())
    }

    /// What a beacon says of the network's time and its silences while the first handshake runs. All else of
    /// it waits for the link: the next beacon says it again. No key for the beacons came yet.
    fn hears_before_the_link(
        &self,
        member: &mut Membership<C>,
        management: Management<'_>,
        meta: &T::RxMeta,
        now: Instant,
    ) {
        let (frame, meta) = (management.frame(), meta.common());
        let stands = member.channel.channel();
        if !stands.carries(meta.channel) {
            return;
        }
        let Ok(beacon) =
            parse_sta_beacon(frame, member.network, member.association_id, stands.band())
        else {
            return;
        };
        let elsewhere = (beacon.observation.primary)
            .is_some_and(|primary| primary.is_ok_and(|primary| primary != stands.primary()));
        if !elsewhere && !names_another(&beacon, &self.profile.ssid) {
            member.hears_its_time(&beacon, Said::Openly, (frame.len(), meta.rate), now);
        }
    }

    /// The connected state after a received frame.
    #[inline(never)]
    fn connected_received<E: Engines, R: RandomSource>(
        &mut self,
        (member, connected): (&mut Membership<C>, &mut Up<'_, C>),
        now: Instant,
        management: Management<'_>,
        meta: &T::RxMeta,
        lent: &mut StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<Change<C>, E::Stop> {
        let frame = management.frame();
        // Before anything reads it, the scan and the search for overlapping networks among them.
        let believed = match &mut connected.protected {
            Protected::Rsn(
                _,
                ConnectedRsn {
                    management: ManagementFrames::Protected(protection),
                    ..
                },
            ) => protection.beacons.believes(
                lent.engines.aes(),
                management,
                member.network.told_by(),
            )?,
            Protected::Rsn(..) | Protected::Open => Believed::Whole,
        };
        match believed {
            Believed::Whole => {}
            Believed::Not => return Ok(Change::Keep),
            Believed::Refused(why) => {
                events.event(StaEvent::BeaconRefused(why));
                return Ok(Change::Keep);
            }
        }
        let (mut switch, mut color, mut spectrum, mut sent_away) = (None, None, None, None);
        let disconnect = match connected.protected.management_mut() {
            Some(protection) => {
                match protection.receive(
                    lent.engines.aes(),
                    Integrity::of(meta.common().crypto),
                    management,
                    self.config.address,
                    member.network.bssid(),
                ) {
                    Some(ManagementEvent::Disconnect(reason)) => Some(reason),
                    Some(ManagementEvent::Query(query)) => {
                        // Its answer under the pairwise key says that the access point is there and has the
                        // association.
                        if protection.received_query(query) == SaQueryMatch::Answered
                            && let Standing::Stands(watch) = &mut connected.standing
                        {
                            watch.heard(now, &self.config.policy.link);
                        }
                        None
                    }
                    Some(ManagementEvent::Switch(announced)) => {
                        switch = Some(announced);
                        None
                    }
                    Some(ManagementEvent::Color(announced)) => {
                        color = Some(announced);
                        None
                    }
                    Some(ManagementEvent::Spectrum(request)) => {
                        spectrum = Some(request);
                        None
                    }
                    Some(ManagementEvent::SentAway(token)) => {
                        sent_away = Some(token);
                        None
                    }
                    Some(ManagementEvent::BlockAck(action)) => {
                        if let Some(tx) = self.tx_agreements.as_deref_mut() {
                            tx.heard(action);
                        }
                        None
                    }
                    None => {
                        // To the station alone: one to everybody would have every station ask
                        // at once (IEEE Std 802.11-2024, 11.13).
                        if to_one(frame)
                            && matches!(
                                peer_disconnect(frame, self.config.address, member.network.bssid()),
                                Some(
                                    ReasonCode::INVALID_CLASS2_FRAME
                                        | ReasonCode::INVALID_CLASS3_FRAME
                                )
                            )
                            && let Err(reason) = protection.start_query(lent.random)
                        {
                            return Ok(leave_connected(
                                member,
                                connected.seen(),
                                reason,
                                Some(ReasonCode::UNSPECIFIED),
                            ));
                        }
                        None
                    }
                }
            }
            None => {
                if let Some(action) = block_ack::unprotected_action(
                    management,
                    self.config.address,
                    member.network.bssid(),
                ) && let Some(tx) = self.tx_agreements.as_deref_mut()
                {
                    tx.heard(action);
                }
                peer_disconnect(frame, self.config.address, member.network.bssid())
            }
        };
        if let Some(reason_code) = disconnect {
            // The access point ended the link: no Deauthentication back.
            return Ok(leave_connected(
                member,
                connected.seen(),
                StaDisconnectReason::Peer { reason_code },
                None,
            ));
        }
        let step = match &connected.background {
            Absences::Of(background) => Some(background.step),
            Absences::None => None,
        };
        let away = matches!(
            step,
            Some(BackgroundStep::NeedProbe | BackgroundStep::Listen)
        );
        let home = matches!(
            step,
            Some(BackgroundStep::HomeProbe { .. } | BackgroundStep::HomeListen { .. })
        );
        let scans = matches!(
            &connected.background,
            Absences::Of(Background {
                whose: Whose::Scan,
                ..
            })
        );
        let coexistence = self.overlap_heard(member, connected, management, meta);
        if away && !scans {
            return Ok(Change::Keep);
        }
        if away || home {
            let policy = self.policy();
            let observation = observe_scan(
                &mut (*self.scan),
                management,
                meta,
                (None, policy),
                lent.engines,
            )?;
            report_scan(events, observation);
            if away {
                return Ok(Change::Keep);
            }
        }
        let stands = member.channel.channel();
        // One that came before the port moved says nothing of where it is now.
        if !stands.carries(meta.common().channel) {
            return Ok(Change::Keep);
        }
        // An Action frame says it in its own right, by the interval of the beacons before it.
        // An open one is believed as an open beacon is: not where the network's beacons are protected, which
        // say of a move themselves. No clause asks for that; else a forged one would do what a forged beacon
        // can do no more.
        let open = match management_protection(connected.seen()) {
            Some(protection) if protection.beacons.are_protected() => None,
            _ => open_action(
                management,
                member.network.bssid(),
                management_frame_protection(connected.seen()),
            ),
        };
        if let Some(switch) = switch.or_else(|| parse_channel_switch_action(open?).ok().flatten()) {
            self.switches(member, connected, switch, now);
        }
        if let Some(change) = color.or_else(|| ColorChange::of_action(open?)) {
            member.recolored(change, now);
        }
        if let Some(request) = spectrum.or_else(|| SpectrumRequest::parse(open?))
            && member.spectrum.managed
        {
            self.spectrum_asked((member, connected), request, meta, now);
        }
        // One to everybody has no answer (IEEE Std 802.11-2024, 11.21.7.3). A later one takes the place of the one before.
        //
        // DEPARTURE: IEEE Std 802.11-2024, 11.21.7.3: a station that is told when it will be disassociated should look for
        // another access point before that time. It stays until the link ends, and comes back as from any end: it goes to no
        // other network by itself yet. So a forged request costs no more than its answer where management frames are open. The
        // owner's word, 2027-01-01.
        //
        // DEPARTURE: IEEE Std 802.11-2024, 11.21.7.3: what came with the request, the address on the web of a session's end among it, shall be
        // forwarded to who tells the user. Nobody is told: the application has no such word yet. The owner's word, 2027-01-01.
        if let Some(token) =
            sent_away.or_else(|| transition_request(open.filter(|_| to_one(frame))?))
        {
            connected.sent_away = Some(token);
        }
        let beacon = parse_sta_beacon(frame, member.network, member.association_id, stands.band());
        // Behind the news of a move a beacon names the channel that it goes to.
        if let (Ok(beacon), Moves::Stays | Moves::Arrived | Moves::Widens { .. }) =
            (&beacon, &connected.connected.moves)
            && let Protected::Rsn(_, rsn) = &mut connected.protected
            && let ManagementFrames::Protected(protection) = &mut rsn.management
            && let Some(what) = protection
                .beacons
                .contradicts(beacon, stands, &self.profile.ssid)
        {
            // The clause asks for a Disassociation; a Deauthentication ends the association with the
            // authentication (IEEE Std 802.11-2024, 11.3.4.5).
            return Ok(leave_connected(
                member,
                connected.seen(),
                StaDisconnectReason::BeaconContradicts(what),
                Some(ReasonCode::UNSPECIFIED),
            ));
        }
        // A set whose indices have moved has another network in the place of ours: it tells nothing of ours, and the link
        // falls as of an access point that is gone (11.1.3.8.6).
        if beacon.as_ref().is_ok_and(|beacon| {
            member.network.told_by() != member.network.bssid()
                && names_another(beacon, &self.profile.ssid)
        }) {
            return Ok(Change::Keep);
        }
        // One that names another channel was sent there: the network went, and nobody is here to be
        // heard. It is gone after as it had said so.
        if let Ok(StaBeaconFrame { observation, .. }) = &beacon
            && let Some(Ok(primary)) = observation.primary
            && primary != stands.primary()
        {
            if let Some(target) = self.tuned(primary) {
                let mode = ChannelSwitchMode::Continue;
                connected.moves.announced(target, mode, now);
            }
            return Ok(Change::Keep);
        }
        // A Probe Response of its own says as much of it as a beacon. One of a set is the transmitting network's, and does
        // not say that the others are there.
        let answers = management.subtype() == ManagementSubtype::ProbeResponse
            && management.is_of(member.network.bssid());
        if (beacon.is_ok() || answers)
            && let Standing::Stands(watch) = &mut connected.standing
        {
            watch.heard(now, &self.config.policy.link);
            if let Moves::Arrived = connected.moves {
                connected.moves = Moves::Stays;
            }
        }
        if let (Ok(_), Some(says)) = (&beacon, &coexistence) {
            let link = member.peer.associated.format.mode();
            connected
                .overlaps
                .beacon(now, says, (stands, link.ht_width()));
        }
        if let Ok(beacon) = beacon {
            member.peer.associated.beacons = beacon.observation.interval;
            // A beacon of a set may leave the network out: what it said last stands.
            if let Some(power) = beacon.power(stands.primary()) {
                member.power = power;
            }
            let said = match management_protection(connected.seen()) {
                Some(protection) if protection.beacons.are_protected() => Said::Proven,
                _ => Said::Openly,
            };
            member.hears_its_time(&beacon, said, (frame.len(), meta.common().rate), now);
            if let Some(Ok(switch)) = beacon.observation.channel_switch {
                self.switches(member, connected, switch, now);
            }
            // Another set enters here as the association's does; a refused
            // one leaves the set in force.
            if let Some(edca) = beacon.observation.edca
                && edca != member.bss.edca.get().wmm()
                && let Some(supported) = SupportedEdca::received(edca)
            {
                member.bss.edca = supported;
            }
            let associated = &mut member.peer.associated;
            let said = beacon.observation.operation;
            associated.width.hears(said.ht, said.class);
            if let HeOperationSaid::Operates { color, .. } = said.he {
                associated.hears_color(HeBssColor::named(color));
            }
            member.bss = ruled(member.bss, &beacon, member.channel, associated);
            if let Some(change) = beacon.observation.color_change {
                member.recolored(change, now);
            }
            let associated = &member.peer.associated;
            let from = match beacon.observation.tim.map(|tim| tim.group) {
                // Its group's frames come behind this beacon: they are over well before the next one.
                Some(BufferedTraffic::Buffered) => {
                    now.saturating_add(beacon.observation.interval.span().divided::<2>())
                }
                Some(BufferedTraffic::Clear) | None => now,
            };
            let wider = associated
                .wider(stands)
                .and_then(|wider| self.tuned(wider))
                .filter(|wider| wider.channel().width() != ChannelWidth::Mhz20);
            connected.moves.widens(wider, from);
            let time = member.spectrum.clock.as_ref();
            let time = time.map_or(now, |clock| clock.ours(beacon.observation.timestamp));
            let sleeps = &self.config.power_save;
            connected.sleeper.hears(&beacon, time, now, sleeps);
            if connected.power.beacon(beacon.observation.tim) == PowerSaveDecision::SendActive
                && connected.transmission != Transmission::Waking
            {
                connected.wake = Owing::Owed;
            }
        }
        Ok(Change::Keep)
    }

    /// Take what a frame says of 40 MHz around the station: another BSS's for the search, the network's own
    /// for its caller.
    fn overlap_heard(
        &self,
        member: &Membership<C>,
        connected: &mut Connected<C>,
        management: Management<'_>,
        meta: &T::RxMeta,
    ) -> Option<BssCoexistence> {
        match management.subtype() {
            ManagementSubtype::Beacon | ManagementSubtype::ProbeResponse => {}
            ManagementSubtype::Action => {
                let to_us = management.header().receiver() == self.config.address.get()
                    || !to_one(management.frame());
                if to_us && let Some(says) = coexistence_action(management) {
                    let from = match management.is_of(member.network.bssid()) {
                        true => overlap::From::AccessPoint,
                        false => overlap::From::Another,
                    };
                    connected.overlaps.managed(says, from);
                }
                return None;
            }
            _ => return None,
        }
        let says = BssCoexistence::of_beacon(management.frame())?;
        if management.header().address3() == member.network.told_by().get() {
            return Some(says);
        }
        let configured = self
            .config
            .channels
            .iter()
            .filter(|scanned| scanned.channel.channel().band() == Band::Ghz2_4)
            .filter_map(|scanned| Ghz2_4Primary::new(scanned.channel.channel().number()));
        let on = meta.common().channel;
        connected
            .overlaps
            .hears(&says, on, Set::of_each(configured));
        None
    }

    /// Set `receive`, while no other configuration is being set.
    fn configure(
        &mut self,
        (rule, protection): (StationReceive<C::Caps>, InterfaceProtection),
    ) -> Option<Owed<T, C>> {
        self.courier
            .receive(self.epochs.current(), rule, protection)
            .map(Owed::Command)
    }

    /// The engine ended the link, and its keys with it.
    fn unlinked(&mut self) {
        *self.link = LinkCustody::None;
        self.keys.rest();
    }

    /// The action `state` owes, and the state that awaits its end.
    #[inline(never)]
    fn owe<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        lent: &mut StaLent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> ActionStep<T, C> {
        match state {
            State::Report(reason) => {
                // An access point of ours that gave way to the station goes back.
                arbiter.upstream(now, UpstreamFact::NoLink);
                (
                    Change::Idle,
                    ActionProgress::Action(Owed::Notify(StaNotice::Disconnected(*reason))),
                )
            }
            State::Scan(scan) => {
                if matches!(
                    scan.step,
                    ScanStep::NeedProbe { until } | ScanStep::Listen { until } if now >= until
                ) {
                    scan.step = ScanStep::NeedRelease;
                }
                let owed = match scan.step {
                    ScanStep::NeedRelease => match self.lease.give_back(arbiter) {
                        Gives::Awaits => {
                            scan.step = ScanStep::AwaitEnd;
                            None
                        }
                        // Its end was told before.
                        Gives::Home => {
                            let (visit, access_point) = (scan.visit, scan.access_point);
                            let change = self.visited(state, visit, access_point);
                            return (change, ActionProgress::Transition);
                        }
                    },
                    ScanStep::NeedLease => {
                        let channel = scan.visit.channel;
                        match self.lease.visit(arbiter, now, (channel, self.config.dwell)) {
                            Asked::Granted(access_point) => {
                                scan.access_point = access_point;
                                scan.step = ScanStep::AwaitStart;
                            }
                            Asked::Refused(NoRun) => {
                                let reason = StaDisconnectReason::Refused(Refusal::NoRun);
                                return (leave_unkeyed(reason), ActionProgress::Transition);
                            }
                            Asked::Out => {}
                        }
                        None
                    }
                    ScanStep::NeedConfigure => {
                        let rule = (
                            StationReceive::OtherBssManagement,
                            InterfaceProtection::Open,
                        );
                        let owed = self.configure(rule);
                        // The rule before it is still being set.
                        if owed.is_some() {
                            scan.step = ScanStep::AwaitConfigured;
                        }
                        owed
                    }
                    ScanStep::NeedProbe { until } => {
                        let probe = scan.visit.channel.active().map(|channel| {
                            self.encode_probe(
                                Asks::Everybody(channel),
                                None,
                                until,
                                TxPurpose::Probe,
                            )
                        });
                        match probe {
                            Some(Ok(transmit)) => {
                                scan.step = ScanStep::Listen { until };
                                report(events, || StaEvent::ScanProbeBuilt { at: now });
                                Some(Owed::Command(transmit))
                            }
                            // The visit listens all the same; where the domain lets one only listen, that is
                            // all it does.
                            None | Some(Err(NotGiven::NotMade)) => {
                                scan.step = ScanStep::Listen { until };
                                None
                            }
                            Some(Err(not)) => match not.reason() {
                                Some(reason) => {
                                    return (leave_unkeyed(reason), ActionProgress::Transition);
                                }
                                None => None,
                            },
                        }
                    }
                    ScanStep::AwaitStart
                    | ScanStep::AwaitConfigured
                    | ScanStep::Listen { .. }
                    | ScanStep::AwaitEnd => None,
                };
                (Change::Keep, owed.into())
            }
            State::Join(_) => self.owe_join(state, now, arbiter, lent),
            State::Associated(associated) => {
                if let Some(command) = self.owe_quiet(&mut associated.member, now) {
                    return (Change::Keep, ActionProgress::Action(Owed::Command(command)));
                }
                let (member, mut up) = match associated.now() {
                    // What is owed goes behind the silence.
                    Now::Handshake(member, ..) if member.quiets.runs() => {
                        return (Change::Keep, ActionProgress::Wait);
                    }
                    Now::Handshake(member, kept, handshake) => {
                        return self.owe_handshake(member, (kept, handshake), lent.engines);
                    }
                    Now::Up(member, up) => (member, up),
                };
                let connected = &mut up;
                let purpose = if !connected.stands() {
                    TxPurpose::HandshakeLast
                } else {
                    TxPurpose::Connected(Sending::PairwiseResponse)
                };
                self.owe_connected(member, connected, now, arbiter, purpose, (lent, events))
            }
            State::Leave(leave) => self.owe_leave(leave, now, arbiter),
            State::Idle | State::Finished(_) => (Change::Keep, ActionProgress::Wait),
        }
    }

    /// The action the leave owes.
    fn owe_leave(
        &mut self,
        leave: &mut Leave,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
    ) -> ActionStep<T, C> {
        let owed = match leave.step {
            LeaveStep::AwaitAbsenceEnd(deauthentication) => match self.absence.give_back(arbiter) {
                Gives::Home => {
                    leave.step = leave_key_step(deauthentication);
                    return (Change::Keep, ActionProgress::Transition);
                }
                Gives::Awaits => None,
            },
            LeaveStep::EndLink(deauthentication) if matches!(*self.link, LinkCustody::None) => {
                leave.step = match deauthentication {
                    Some(deauthentication) => LeaveStep::NeedDeauthentication(deauthentication),
                    None => LeaveStep::NeedStop,
                };
                return (Change::Keep, ActionProgress::Transition);
            }
            LeaveStep::NeedDeauthentication(Deauthentication {
                bssid,
                rate,
                reason_code,
                protection,
            }) => {
                let protected = protection == FrameProtection::Protected;
                // A protected one goes under the link's key. The access point has none either
                // before Message 4 goes, which brings the station's.
                if protected && !self.keys.keyed() {
                    leave.step = LeaveStep::EndLink(Some(Deauthentication {
                        bssid,
                        rate,
                        reason_code,
                        protection: FrameProtection::Unprotected,
                    }));
                    return (Change::Keep, ActionProgress::Transition);
                }
                let ends = if protected { Ends::Link } else { Ends::Nothing };
                match self.encode_management(
                    StaManagementSubtype::Deauthentication,
                    bssid,
                    &ReasonCodeField::of(reason_code).to_bytes(),
                    (rate, self.lasts(now)),
                    TxPurpose::Deauthentication(ends),
                    protection,
                ) {
                    Ok(transmit) => {
                        let (step, transmit) = if protected {
                            *self.link = LinkCustody::Ending;
                            (
                                LeaveStep::AwaitProtectedDeauthentication,
                                self.courier.with(transmit, With::Unlink),
                            )
                        } else {
                            (LeaveStep::AwaitDeauthentication, transmit)
                        };
                        leave.step = step;
                        Some(Owed::Command(transmit))
                    }
                    Err(NotGiven::Out) => None,
                    Err(NotGiven::NotMade | NotGiven::NoRate) => {
                        leave.step = if protected {
                            LeaveStep::EndLink(None)
                        } else {
                            LeaveStep::NeedStop
                        };
                        return (Change::Keep, ActionProgress::Transition);
                    }
                }
            }
            LeaveStep::NeedStop if matches!(self.he, HeldHe::Of(_)) => {
                let he = self.courier.he(StationHe::Off);
                if he.is_some() {
                    *self.he = HeldHe::None;
                }
                he.map(Owed::Command)
            }
            LeaveStep::NeedStop if *self.power != NetworkPower::Unlimited => {
                let power = self.courier.power(NetworkPower::Unlimited);
                if power.is_some() {
                    *self.power = NetworkPower::Unlimited;
                }
                power.map(Owed::Command)
            }
            LeaveStep::NeedStop => {
                let stop = self.courier.stop();
                if stop.is_some() {
                    leave.step = LeaveStep::AwaitStopped;
                }
                stop.map(Owed::Command)
            }
            LeaveStep::NeedRelease => match self.lease.give_back(arbiter) {
                Gives::Awaits => {
                    leave.step = LeaveStep::AwaitEnd;
                    None
                }
                // Its end was told before.
                Gives::Home => {
                    return (Change::Report(leave.reason), ActionProgress::Transition);
                }
            },
            LeaveStep::Disabled
            | LeaveStep::EndLink(_)
            | LeaveStep::AwaitDeauthentication
            | LeaveStep::AwaitProtectedDeauthentication
            | LeaveStep::AwaitStopped
            | LeaveStep::AwaitEnd => None,
        };
        (Change::Keep, owed.into())
    }

    /// The handshake's state after a received frame.
    #[inline(never)]
    fn handshake_eapol<E: Engines>(
        &mut self,
        (member, kept, step): (&Membership<C>, &RsnKept, &mut RsnStep<C>),
        now: Instant,
        eapol: EapolKeyFrame<'_>,
        protection: EapolProtection,
        engines: &mut E,
    ) -> Change<C> {
        let RsnStep::Handshake(handshake) = step else {
            return Change::Keep;
        };
        let message = eapol.message();
        // Message 3's key data is unwrapped here, in the step that takes it.
        let received = handshake.supplicant.on_eapol(
            eapol,
            (&kept.association, &kept.pmk, &self.profile.ssid),
            engines,
        );
        match received {
            Ok(RsnStaEapol::Answer) => {
                // The first Message 1 begins the wait for Message 3. One that comes again, which
                // anybody can send, does not move its end.
                if handshake.deadline.wait() == RsnStaResponseWait::Message1 {
                    handshake.deadline = RsnStaResponseDeadline::start(
                        RsnStaResponseWait::Message3,
                        self.config.policy.message3.get(),
                        now,
                    );
                }
                Change::Keep
            }
            Ok(RsnStaEapol::Connected(RsnStaConnected { supplicant, keys })) => {
                self.install_first((member, kept, step), supplicant, keys, protection)
            }
            // The handshake ended: the role takes down what it installed.
            Ok(RsnStaEapol::End(end)) => leave_handshake(member, end_code(&end)),
            // A peer frame the handshake refuses changes nothing.
            Err(RsnStaError::Rejected(_)) => Change::Keep,
            // Nothing came of a Message 1, and the access point says it again.
            Err(RsnStaError::Engine(_)) if message == oer_protocols_ieee80211_core_security_rsn::EapolKeyMessage::PairwiseMessage1 => {
                Change::Keep
            }
            Err(RsnStaError::Engine(_)) => leave_handshake(member, ReasonCode::UNSPECIFIED),
        }
    }

    /// The action the handshake owes.
    #[inline(never)]
    fn owe_handshake<E: Engines>(
        &mut self,
        member: &Membership<C>,
        (kept, handshake): (&RsnKept, &mut Handshake),
        engines: &mut E,
    ) -> ActionStep<T, C> {
        let Some(owed) = handshake.supplicant.owed(&kept.association) else {
            return (Change::Keep, ActionProgress::Wait);
        };
        let sent = self.encode_eapol(
            (member.network.bssid(), member.qos),
            AcAdmission::from_edca(member.bss.edca.get().wmm()),
            (EapolProtection::Open, &owed.message()),
            (member.rate, handshake.deadline.deadline()),
            TxPurpose::HandshakeResponse,
            engines,
        );
        let unsent = match sent {
            Ok(transmit) => {
                owed.said();
                return (
                    Change::Keep,
                    ActionProgress::Action(Owed::Command(transmit)),
                );
            }
            // The access point says its Message 1 again.
            Err(EapolUnsent::NotGiven(NotGiven::NotMade)) => {
                owed.said();
                return (Change::Keep, ActionProgress::Wait);
            }
            Err(unsent) => unsent,
        };
        match unsent.disconnect_reason() {
            Some(StaDisconnectReason::NoAdmittedAccessCategory) => (
                leave_handshake_because(
                    member,
                    StaDisconnectReason::NoAdmittedAccessCategory,
                    ReasonCode::UNSPECIFIED,
                ),
                ActionProgress::Transition,
            ),
            Some(_) => (
                leave_handshake(member, ReasonCode::UNSPECIFIED),
                ActionProgress::Transition,
            ),
            None => (Change::Keep, ActionProgress::Wait),
        }
    }

    /// The keys of the first Message 3 go before Message 4, which the connected station owes.
    #[inline(never)]
    fn install_first(
        &mut self,
        (member, kept, step): (&Membership<C>, &RsnKept, &mut RsnStep<C>),
        supplicant: RsnConnectedSupplicant,
        keys: RsnPairwiseKeys,
        protection: EapolProtection,
    ) -> Change<C> {
        let RsnStep::Handshake(Handshake { deadline, .. }) = &*step else {
            return Change::Keep;
        };
        let deadline = *deadline;
        let RsnPairwiseKeys {
            pairwise,
            group,
            transition,
        } = keys;
        let Ok(group_word) = self.group_word(group.group()) else {
            return leave_handshake(member, ReasonCode::UNSPECIFIED);
        };
        let management = match kept.association.group_management() {
            Some(_) => {
                let mut protection = ManagementProtection::new();
                protection.install(group.igtk(), group.bigtk());
                ManagementFrames::Protected(protection)
            }
            None => ManagementFrames::Open,
        };
        let response = EapolResponse {
            answer: group.response(),
            protection,
        };
        let brings = Brings {
            link_key: Some(new_key(member.network.bssid(), pairwise.into_key())),
            group_word,
        };
        step.connects(
            deadline,
            response,
            (supplicant, transition),
            management,
            brings,
        );
        Change::Keep
    }

    /// The EAPOL frame of `message` to `bssid`: written and signed in the block that it goes from,
    /// contending in the access category `admission` leaves its user priority 7, at a rate and
    /// until a moment. On a QoS BSS it is QoS Data of that priority, where it takes its
    /// TID's numbers as its data does (IEEE Std 802.11-2024, 10.2.3.2). Under the pairwise key it has
    /// the Protected bit and the CCMP header's room, which the engine fills.
    fn encode_eapol<E: Engines>(
        &mut self,
        (bssid, qos): (Bssid, PeerQos),
        admission: AcAdmission,
        (protection, message): (EapolProtection, &RsnSigned<'_>),
        (rate, until): (LegacyRate, Instant),
        purpose: TxPurpose,
        engines: &mut E,
    ) -> Result<Command<T, C::Caps>, EapolUnsent> {
        use FrameProtection;
        use oer_protocols_ieee80211_wire::station::{StaOpenDataFrame, StaProtectedDataFrame};
        let priority = eapol_priority(admission)?;
        let source = self.config.address;
        let sealed = match protection {
            EapolProtection::Open => FrameProtection::Unprotected,
            EapolProtection::Pairwise => FrameProtection::Protected,
        };
        let order = FrameOrder {
            class: FrameClass::Eapol(priority, qos),
            sealed,
            plan: unicast(rate),
            until,
            goes: FrameGoes::Home,
        };
        let epoch = self.epochs.current();
        let tag = StaTxTag { epoch, purpose };
        let mut signed = Ok(());
        let sent = self.courier.frame(tag, order, |frame| {
            // The frame around the message, which is written behind it.
            let around = match protection {
                EapolProtection::Open => StaOpenDataFrame {
                    source,
                    bssid,
                    destination: bssid.get(),
                    sequence_number: UNNUMBERED,
                    priority,
                    peer_qos: qos,
                    ether_type: EtherType::EAPOL,
                    payload: &[],
                }
                .encode(frame),
                EapolProtection::Pairwise => StaProtectedDataFrame {
                    source,
                    bssid,
                    destination: bssid.get(),
                    sequence_number: UNNUMBERED,
                    user_priority: priority,
                    peer_qos: qos,
                    ccmp_header: [0; 8],
                    ether_type: EtherType::EAPOL,
                    payload: &[],
                }
                .encode(frame),
            }
            .ok()?
            .len();
            match message.write(frame.get_mut(around..)?, engines) {
                Ok(message) => {
                    let length = around.checked_add(message.len())?;
                    frame.get_mut(..length)
                }
                Err(RsnUnwritten::Encode(_)) => None,
                Err(RsnUnwritten::Engine(_)) => {
                    signed = Err(EapolUnsent::Unsigned);
                    None
                }
            }
        });
        match sent {
            Ok(Some(command)) => Ok(command),
            Ok(None) => Err(NotGiven::Out.into()),
            Err(NotMade) => signed.and(Err(NotGiven::NotMade.into())),
        }
    }

    /// The action the connected state owes.
    #[inline(never)]
    fn owe_connected<E: Engines, R: RandomSource>(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        pairwise_purpose: TxPurpose,
        (lent, events): (&mut StaLent<'_, E, R>, &mut impl EventSink<StaEvent>),
    ) -> ActionStep<T, C> {
        let (engines, random) = (&mut *lent.engines, &mut *lent.random);
        if let Standing::Tells = connected.standing {
            connected.standing = Standing::Reports;
            let notice = StaNotice::Connected {
                bssid: member.network.bssid(),
                channel: member.channel.channel(),
                phy: member.peer.associated.format.mode(),
                security: connected.seen().security(),
            };
            return (Change::Keep, ActionProgress::Action(Owed::Notify(notice)));
        }
        if let Standing::Reports = connected.standing {
            connected.standing = Standing::Stands(LinkWatch::begin(now, &self.config.policy.link));
            self.past.linked(member.channel.channel());
            arbiter.upstream(now, UpstreamFact::Connected(member.channel));
        }
        // Each source in its own place, in order: an empty one moves no
        // action through the next.
        let owed = |connected: &mut Up<'_, C>, owed| match owed {
            Ok(owed) => (Change::Keep, ActionProgress::Action(owed)),
            Err(reason) => (
                leave_connected(
                    member,
                    connected.seen(),
                    reason,
                    Some(ReasonCode::UNSPECIFIED),
                ),
                ActionProgress::Transition,
            ),
        };
        // The first handshake's last message goes until its answer is over.
        let until = match connected.standing {
            Standing::Confirms(deadline) => deadline.deadline(),
            Standing::Tells | Standing::Reports | Standing::Stands(_) => self.lasts(now),
        };
        if let (Standing::Stands(_), Moves::Widens { target, from }) =
            (&connected.connected.standing, &connected.connected.moves)
            && *from <= now
        {
            let target = *target;
            connected.moves = Moves::Stays;
            arbiter.upstream(now, UpstreamFact::Widened(target));
        }
        if let (Standing::Stands(_), Moves::Announced { target, mode, at }) =
            (&connected.connected.standing, &connected.connected.moves)
        {
            let (target, mode, at) = (*target, *mode, *at);
            connected.moves = Moves::Told(target);
            if mode == ChannelSwitchMode::StopTransmitting {
                connected.rests.asked(at);
            }
            arbiter.upstream(now, UpstreamFact::SwitchAnnounced { target, mode, at });
        }
        if let Some(command) = self.owe_rest(connected, now) {
            return (Change::Keep, ActionProgress::Action(Owed::Command(command)));
        }
        let silent = connected.is_silent(member);
        if let Some(management) = connected.protected.management_mut() {
            if silent {
                management.rests(now);
            } else {
                management.goes_on(now);
            }
            if let Err(SaQueryUnanswered) = management.advance(now, &self.config.policy.sa_query) {
                // It asked because nothing was heard: the access point is gone.
                if let Standing::Stands(LinkWatch::Queries) = connected.standing {
                    arbiter.upstream(now, UpstreamFact::Lost);
                    return (lost(member, connected.seen()), ActionProgress::Transition);
                }
                return (
                    leave_connected(
                        member,
                        connected.seen(),
                        StaDisconnectReason::SaQueryTimeout,
                        Some(ReasonCode::UNSPECIFIED),
                    ),
                    ActionProgress::Transition,
                );
            }
        }
        match self.owe_link_probe(member, connected, now, random) {
            LinkWatched::Lost => {
                arbiter.upstream(now, UpstreamFact::Lost);
                return (lost(member, connected.seen()), ActionProgress::Transition);
            }
            LinkWatched::Owes(action) => return owed(connected, action),
            LinkWatched::Nothing => {}
        }
        match self.owe_sleep(member, connected, now, arbiter, events) {
            Dozes::Awake => {}
            Dozes::Wait => return (Change::Keep, ActionProgress::Wait),
            Dozes::Owes(command) => {
                return (Change::Keep, ActionProgress::Action(Owed::Command(command)));
            }
        }
        // What is owed goes behind the silence. A radio that is on another channel is bound by none of
        // its network's: that visit goes on.
        let visits = member.quiets.runs() && matches!(connected.background, Absences::Of(_));
        if connected.is_silent(member) && !visits {
            return (Change::Keep, ActionProgress::Wait);
        }
        if visits {
            return match self.owe_background(member, connected, now, arbiter) {
                Ok(progress) => (Change::Keep, progress),
                Err(reason) => owed(connected, Err(reason)),
            };
        }
        if let Some(action) = self.owe_sa_query(member, connected, now) {
            return owed(connected, action);
        }
        if let Some(action) = self.owe_tx_block_ack(member, connected, now) {
            return owed(connected, action);
        }
        if let Some(action) = self.owe_answer(member, connected, now) {
            return owed(connected, action);
        }
        if let Some(action) =
            self.owe_pairwise_response(member, connected, until, pairwise_purpose, engines)
        {
            return owed(connected, action);
        }
        if let Some(action) = self.owe_rekey(member, connected, until, pairwise_purpose, engines) {
            return owed(connected, action);
        }
        if let Some(action) = self.owe_renewal(member, connected, until, engines) {
            return owed(connected, action);
        }
        match self.owe_background(member, connected, now, arbiter) {
            Ok(progress) => (Change::Keep, progress),
            Err(reason) => (
                leave_connected(
                    member,
                    connected.seen(),
                    reason,
                    Some(ReasonCode::UNSPECIFIED),
                ),
                ActionProgress::Transition,
            ),
        }
    }

    /// The step of the station's sleep.
    #[inline(never)]
    fn owe_sleep(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Dozes<T, C::Caps> {
        // The steps of one turn: each leads on towards one that waits.
        for _ in 0..4 {
            let doze = connected.sleeper.doze;
            // What is under way ends first.
            if let Doze::AwaitsAway | Doze::AwaitsHome = doze {
                return Dozes::Wait;
            }
            if doze == Doze::NeedsHome {
                // No wait ahead of it for a frame whose beginning was slept through: `NAV_SYNC_DELAY` is zero (IEEE Std
                // 802.11-2024, 11.2.3.2).
                let Some(home) = self.says(member, connected.connected, StationIs::Home, now)
                else {
                    return Dozes::Wait;
                };
                connected.sleeper.doze = Doze::AwaitsHome;
                return Dozes::Owes(home);
            }
            let sleeps = match self.may_sleep(member, connected.seen(), now, arbiter) {
                Ok(sleeps) => sleeps,
                // Its own word that it sleeps went, and no visit's.
                Err(_) if !connected.sleeper.is_awake() && connected.power.asleep() => {
                    connected.sleeper.doze = Doze::NeedsHome;
                    continue;
                }
                Err(_) => {
                    connected.sleeper.doze = Doze::Awake;
                    return Dozes::Awake;
                }
            };
            let times = sleeps.times;
            connected.sleeper.doze = match doze {
                Doze::AwakeUntil(from) if now < from => return Dozes::Awake,
                Doze::Awake | Doze::AwakeUntil(_) => {
                    let Some(command) = self
                        .courier
                        .idles(self.epochs.current(), Idles::Link(times.active))
                    else {
                        // The engine waits for something else yet, whose end is a turn.
                        connected.sleeper.doze = Doze::Awake;
                        return Dozes::Awake;
                    };
                    connected.sleeper.doze = Doze::Settles;
                    return Dozes::Owes(command);
                }
                Doze::Settles => return Dozes::Awake,
                Doze::NeedsAway => {
                    let Some(away) = self.says(member, connected.connected, StationIs::Away, now)
                    else {
                        return Dozes::Wait;
                    };
                    connected.sleeper.doze = Doze::AwaitsAway;
                    return Dozes::Owes(away);
                }
                Doze::Lingers { until } | Doze::AwaitsGroup { until } if until <= now => {
                    Doze::NeedsSleep
                }
                Doze::NeedsGroup { until, .. } if until <= now => Doze::NeedsSleep,
                Doze::NeedsGroup { since, until } => {
                    let Some(command) = self
                        .courier
                        .idles(self.epochs.current(), Idles::Group { since, until })
                    else {
                        // The engine waits for something else yet: the time alone ends it.
                        connected.sleeper.doze = Doze::AwaitsGroup { until };
                        return Dozes::Wait;
                    };
                    connected.sleeper.doze = Doze::AwaitsGroup { until };
                    return Dozes::Owes(command);
                }
                Doze::Listens { beacon, open } if beacon.saturating_add(times.window) <= now => {
                    let missed = connected.sleeper.misses(beacon, open);
                    report(events, || StaEvent::BeaconMissed(missed));
                    continue;
                }
                Doze::NeedsSleep => {
                    let clock = member.spectrum.clock.as_ref();
                    let listens = self.config.listen_interval;
                    let sleeper = &connected.connected.sleeper;
                    let most = member.peer.associated.max_idle;
                    match sleeper.next(now, clock, (&sleeps, listens), most) {
                        Next::Unknown => Doze::NeedsHome,
                        Next::Says => Doze::NeedsAway,
                        Next::Sleeps(until) => {
                            match self.absence.sleep(arbiter, now, until.back, self.lease) {
                                Asked::Granted(()) => {
                                    connected.sleeper.sleeps(until, now);
                                    return Dozes::Wait;
                                }
                                // The beacon is as good as here.
                                Asked::Refused(InTheWay::TooShort) => Doze::Listens {
                                    beacon: until.beacon,
                                    open: now,
                                },
                                Asked::Refused(
                                    InTheWay::NotThere | InTheWay::AccessPoint | InTheWay::Move,
                                )
                                | Asked::Out => Doze::NeedsHome,
                            }
                        }
                    }
                }
                Doze::Lingers { .. }
                | Doze::AwaitsGroup { .. }
                | Doze::Listens { .. }
                | Doze::Sleeps { .. }
                | Doze::AwaitsAway
                | Doze::NeedsHome
                | Doze::AwaitsHome => return Dozes::Wait,
            };
        }
        Dozes::Wait
    }

    /// Whether the station may sleep at `now`, and how; or all that keeps it awake. Asking changes nothing.
    ///
    /// # Errors
    ///
    /// What keeps it awake.
    fn may_sleep(
        &self,
        member: &Membership<C>,
        connected: Seen<'_, C>,
        now: Instant,
        arbiter: &Arbiter<'id, C, T::ArbiterPath>,
    ) -> Result<Sleeps, Awake> {
        keeps_awake(
            &self.config.power_save,
            (member, connected, now),
            self.tx_agreements.as_deref(),
            self.reports,
            self.lease.in_the_way(arbiter),
        )
    }

    /// The network says at `now` that it goes, so many of its beacons from now. Where the station may
    /// not go it stays, and the silence there ends the link: no open word ends one by itself.
    fn switches(
        &self,
        member: &Membership<C>,
        connected: &mut Connected<C>,
        switch: ChannelSwitch,
        now: Instant,
    ) {
        if let Ok(target) = switch.target(member.channel.channel().band())
            && let Some(target) = self.tuned(target)
        {
            let interval = member.peer.associated.beacons;
            let at = now.saturating_add(interval.span().saturating_mul(switch.count.into()));
            connected.moves.announced(target, switch.mode, at);
        }
    }

    /// The engine's word of the next silence of a network that stays, or that there is none any more.
    fn owe_quiet(
        &mut self,
        member: &mut Membership<C>,
        now: Instant,
    ) -> Option<Command<T, C::Caps>> {
        // It is of the link, which the engine is told of first.
        if !matches!(self.link, LinkCustody::Lent { .. }) {
            return None;
        }
        let next = match (member.quiets).owes(member.spectrum.clock.as_ref(), now) {
            Owes::Nothing => return None,
            Owes::Next(silence) => Some(silence),
            Owes::NoneAhead => None,
        };
        let interval = next.and_then(|Silence { from, until }| {
            QuietInterval::new(from, until, member.channel.channel())
        });
        let command = self.courier.quiet(interval)?;
        member.quiets.knows(next);
        member.quiets.passes(now);
        Some(command)
    }

    /// The engine's word of a silence that the network asked for, at its beginning and at its end.
    fn owe_rest(
        &mut self,
        connected: &mut Connected<C>,
        now: Instant,
    ) -> Option<Command<T, C::Caps>> {
        match connected.rests {
            Rests::No => None,
            Rests::Owed(at) if at <= now => {
                connected.rests = Rests::No;
                None
            }
            Rests::Owed(at) => {
                let command = self.courier.rest()?;
                connected.rests = Rests::Until(at);
                Some(command)
            }
            Rests::Until(at) if at <= now => {
                let command = self.courier.release(LetGo::FromRest)?;
                connected.rests = Rests::No;
                Some(command)
            }
            Rests::Until(_) => None,
        }
    }

    /// What the watch over the link asks for: a probe, once one can go, or the end of the link.
    fn owe_link_probe<R: RandomSource>(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        random: &mut R,
    ) -> LinkWatched<T, C> {
        let policy = self.config.policy.link;
        let Standing::Stands(watch) = &connected.standing else {
            return LinkWatched::Nothing;
        };
        if member.quiets.runs() {
            return LinkWatched::Nothing;
        }
        let silent = connected.is_silent(member);
        let to = match watch.due(now, &policy) {
            // A silence of the station's own holds the query too: what the watch outlasts is counted here.
            None if silent && *watch == LinkWatch::Queries => ProbeTo::AccessPoint,
            None => return LinkWatched::Nothing,
            Some(LinkDue::Lost) => return LinkWatched::Lost,
            Some(LinkDue::Probe(to)) => to,
        };
        if !silent
            && (connected.transmission != Transmission::Free || !self.link_up(connected.power))
        {
            return LinkWatched::Nothing;
        }
        // An access point that protects its beacons is asked by what it alone can answer: it has to while the
        // station is associated (IEEE Std 802.11-2024, 11.13), and anybody can answer a Probe Request.
        if let Protected::Rsn(
            _,
            ConnectedRsn {
                management: ManagementFrames::Protected(protection),
                ..
            },
        ) = &mut connected.protected
            && protection.beacons.are_protected()
        {
            protection.beacons.fell_silent();
            if !silent {
                if let Err(reason) = protection.start_query(random) {
                    return LinkWatched::Owes(Err(reason));
                }
                if let Standing::Stands(watch) = &mut connected.standing {
                    watch.queried();
                }
                return LinkWatched::Nothing;
            }
        }
        let asks = match to {
            _ if silent => None,
            ProbeTo::AccessPoint => Some(Asks::Bss(
                member.network.bssid(),
                member.rate,
                member.channel.channel(),
            )),
            ProbeTo::Everybody => member.channel.active().map(Asks::Everybody),
        };
        let until = now.saturating_add(policy.probe.get());
        let link = member.peer.associated.format;
        let purpose = TxPurpose::Connected(Sending::LinkProbe);
        let probed = match asks.map(|asks| self.encode_probe(asks, Some(link), until, purpose)) {
            Some(Ok(transmit)) => {
                connected.transmission = Transmission::Busy;
                LinkWatched::Owes(Ok(Owed::Command(transmit)))
            }
            // It is as one that nobody answered, also where the station may not ask: everybody on a
            // channel to listen on, anybody in a silence, which the watch outlasts.
            None | Some(Err(NotGiven::NotMade)) => LinkWatched::Nothing,
            Some(Err(not)) => {
                return not.reason().map_or(LinkWatched::Nothing, |reason| {
                    LinkWatched::Owes(Err(reason))
                });
            }
        };
        if let Standing::Stands(watch) = &mut connected.standing {
            watch.probed(now, &policy);
        }
        probed
    }

    fn owe_sa_query(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        if connected.transmission != Transmission::Free
            || !self.link_up(connected.power)
            || !self.courier.has_block()
        {
            return None;
        }
        let management = connected.protected.management_mut()?;
        // The procedure begins with its first Request, which goes now.
        let query = management.turn(now, &self.config.policy.sa_query)?;
        match self.encode_management(
            StaManagementSubtype::Action,
            member.network.bssid(),
            &query.encode(),
            (member.rate, self.lasts(now)),
            TxPurpose::Connected(Sending::SaQuery),
            FrameProtection::Protected,
        ) {
            Ok(transmit) => {
                management.submitted(query);
                connected.transmission = Transmission::Busy;
                Some(Ok(Owed::Command(transmit)))
            }
            Err(NotGiven::NotMade) => {
                management.submitted(query);
                None
            }
            Err(not) => not.reason().map(Err),
        }
    }

    /// The access point asks the station `request` at `now`, in a frame that came with `meta`. The last question of each kind is
    /// the one that is answered.
    fn spectrum_asked(
        &mut self,
        (member, connected): (&Membership<C>, &mut Connected<C>),
        request: SpectrumRequest<'_>,
        meta: &T::RxMeta,
        now: Instant,
    ) {
        match request {
            SpectrumRequest::Power(token) => {
                let meta = meta.common();
                let margin = match (meta.rssi_dbm, meta.rate) {
                    (
                        RxEvidence::HardwareObserved(signal)
                        | RxEvidence::ProtocolValidated(signal),
                        RxEvidence::HardwareObserved(rate) | RxEvidence::ProtocolValidated(rate),
                    ) => LinkMargin::of(signal, least_signal(rate)),
                    _ => LinkMargin::UNKNOWN,
                };
                connected.asked = Some((token, margin));
            }
            SpectrumRequest::Measure(token, requests) => {
                let band = member.channel.channel().band();
                let channels = self.config.channels;
                let can = |number| {
                    channels.iter().any(|scanned| {
                        let channel = scanned.channel.channel();
                        channel.band() == band && channel.number() == number
                    })
                };
                let time = member.spectrum.time(now);
                self.reports.asked((token, requests), time, can);
            }
        }
    }

    /// The answer to a question of the access point's: whether the station goes to another network, at what power it sends,
    /// or what it measured.
    fn owe_answer(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        if (connected.asked.is_none() && connected.sent_away.is_none() && !self.reports.is_owed())
            || frame_room((member, connected), self.absence, self.courier) == SendRoom::Blocked
        {
            return None;
        }
        let protection = management_frame_protection(connected.seen());
        let going = (member.rate, self.lasts(now));
        let given = |this: &mut Self, body: &[u8]| {
            this.encode_management(
                StaManagementSubtype::Action,
                member.network.bssid(),
                body,
                going,
                TxPurpose::Connected(Sending::Answer),
                protection,
            )
        };
        let sent = if let Some(token) = connected.sent_away {
            let sent = given(self, &transition_refusal(token));
            if matches!(sent, Ok(_) | Err(NotGiven::NotMade)) {
                connected.sent_away = None;
            }
            sent
        } else if let Some((token, margin)) = connected.asked {
            let sent = given(
                self,
                &tpc_report(token, member.spectrum.radiates(member.power), margin),
            );
            if matches!(sent, Ok(_) | Err(NotGiven::NotMade)) {
                connected.asked = None;
            }
            sent
        } else {
            let mut body = [0; MEASUREMENT_REPORTS_CAPACITY];
            let (body, these) = self.reports.encode(&mut body)?;
            let sent = given(self, body);
            if matches!(sent, Ok(_) | Err(NotGiven::NotMade)) {
                self.reports.goes(these);
            }
            sent
        };
        match sent {
            Ok(transmit) => {
                connected.transmission = Transmission::Busy;
                Some(Ok(Owed::Command(transmit)))
            }
            Err(NotGiven::NotMade) => None,
            Err(not) => not.reason().map(Err),
        }
    }

    /// The ask for an agreement or the DELBA that the station's transmit agreements owe.
    fn owe_tx_block_ack(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        let room = agreements_room((member, connected), self.absence, self.courier);
        let tx = self.tx_agreements.as_deref_mut()?;
        if room == SendRoom::Blocked {
            return None;
        }
        let Some(delba) = tx.delba() else {
            let ask = tx.asks(now)?;
            let how = SaysHow {
                plan: unicast(member.rate),
                until: self.lasts(now),
            };
            let command = self.courier.ask(self.epochs.current(), ask, how)?;
            return Some(Ok(Owed::Command(command)));
        };
        let protection = management_frame_protection(connected.seen());
        let made = self.encode_management(
            StaManagementSubtype::Action,
            member.network.bssid(),
            &delba.body(),
            (member.rate, self.lasts(now)),
            TxPurpose::Connected(Sending::Delba),
            protection,
        );
        if let Ok(_) | Err(NotGiven::NotMade) = &made
            && let Some(tx) = self.tx_agreements.as_deref_mut()
        {
            tx.delba_went(delba.tid);
        }
        match made {
            Ok(transmit) => {
                connected.transmission = Transmission::Busy;
                Some(Ok(Owed::Command(transmit)))
            }
            Err(NotGiven::NotMade) => None,
            Err(not) => not.reason().map(Err),
        }
    }

    fn owe_pairwise_response<E: Engines>(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        until: Instant,
        purpose: TxPurpose,
        engines: &mut E,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        if connected.transmission != Transmission::Free || !self.link_up(connected.power) {
            return None;
        }
        let standing = connected.standing;
        let Up {
            connected,
            protected: Protected::Rsn(kept, rsn),
        } = connected
        else {
            return None;
        };
        let (protection, message) = match rsn.pairwise {
            PairwiseResponse::Message2 => (
                EapolProtection::Pairwise,
                rsn.supplicant.message2(&kept.association)?,
            ),
            PairwiseResponse::Message4(response) => {
                (response.protection, rsn.supplicant.answer(response.answer))
            }
            PairwiseResponse::None | PairwiseResponse::AwaitSent => return None,
        };
        let admission = AcAdmission::from_edca(member.bss.edca.get().wmm());
        match self.encode_eapol(
            (member.network.bssid(), member.qos),
            admission,
            (protection, &message),
            (member.rate, until),
            purpose,
            engines,
        ) {
            Ok(answer) => {
                rsn.pairwise = PairwiseResponse::AwaitSent;
                connected.transmission = Transmission::Busy;
                Some(Ok(self.behind_keys(answer, &mut rsn.brings, standing)))
            }
            // The access point says its message again, and the keys go before that answer.
            Err(EapolUnsent::NotGiven(NotGiven::NotMade)) => {
                rsn.pairwise = PairwiseResponse::None;
                None
            }
            Err(unsent) => unsent.disconnect_reason().map(Err),
        }
    }

    /// `answer` behind the keys that the engine has yet to get. The delivery of the first Message 4,
    /// which a new connection waits for, lets the link's data go.
    fn behind_keys(
        &mut self,
        answer: Command<T, C::Caps>,
        brings: &mut Brings,
        standing: Standing,
    ) -> Owed<T, C> {
        let brings = core::mem::take(brings);
        self.keys.told(&brings);
        Owed::Command(self.courier.with(
            answer,
            match standing {
                Standing::Confirms(_) => With::BeforeAndReleases(brings),
                Standing::Tells | Standing::Reports | Standing::Stands(_) => With::Before(brings),
            },
        ))
    }

    /// The keys of a renewal are the engine's: what is told of the group's from now on is told against
    /// them. A Message 3 that came again with another group key has it installed yet, behind its own
    /// answer.
    ///
    /// # Errors
    ///
    /// The link ends for this: a key of theirs is none to install.
    fn renewed(
        &mut self,
        rsn: &mut ConnectedRsn,
        Delivered { newer }: Delivered,
    ) -> Result<(), StaDisconnectReason> {
        if let Rekey::Renewal(renewal) = &rsn.rekey
            && let Some(word) = self.group_word(renewal.keys.group.group())?
        {
            self.keys.groups.told(&word);
        }
        rsn.rekey = Rekey::None;
        if let Some(newer) = newer {
            if self.group_word(newer.group())?.is_some() {
                // It waits as any other that came again: its turn is now.
                rsn.waiting.message3(Arrived {
                    keys: newer,
                    protection: EapolProtection::Pairwise,
                });
                return Ok(());
            }
            if let ManagementFrames::Protected(management) = &mut rsn.management {
                management.install(newer.igtk(), newer.bigtk());
            }
        }
        Ok(())
    }

    /// What the engine is to be told of the group key of `request`; `None` when it has it.
    ///
    /// # Errors
    ///
    /// The key is no group's, or it is new and its Key RSC is no packet number.
    fn group_word(&self, request: &RsnKeyInstall) -> Result<Option<GroupWord>, NoGroupKey> {
        let (key_id, key) = group_key(request).ok_or(NoGroupKey)?;
        self.keys.groups.word(key_id, &key, request.received())
    }

    #[inline(never)]
    fn owe_rekey<E: Engines>(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        until: Instant,
        pairwise_purpose: TxPurpose,
        engines: &mut E,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        let Up {
            connected,
            protected: Protected::Rsn(_, rsn),
        } = connected
        else {
            return None;
        };
        if let Some((kind, arrived)) = rsn.due() {
            match self.group_word(arrived.keys.group()) {
                Ok(group) => rsn.installs(kind, group),
                Err(NoGroupKey) => return Some(Err(StaDisconnectReason::HandshakeFailed)),
            }
        }
        let Rekey::Send(response) = rsn.rekey else {
            return None;
        };
        if connected.transmission != Transmission::Free || !self.link_up(connected.power) {
            return None;
        }
        let message = rsn.supplicant.answer(response.answer);
        let purpose = match response.answer {
            RsnStaAnswer::Message4(_) => pairwise_purpose,
            RsnStaAnswer::GroupMessage2(_) => TxPurpose::Connected(Sending::GroupResponse),
        };
        let admission = AcAdmission::from_edca(member.bss.edca.get().wmm());
        match self.encode_eapol(
            (member.network.bssid(), member.qos),
            admission,
            (response.protection, &message),
            (member.rate, until),
            purpose,
            engines,
        ) {
            Ok(answer) => {
                connected.transmission = Transmission::Busy;
                rsn.rekey = Rekey::AwaitSent;
                let standing = connected.standing;
                Some(Ok(self.behind_keys(answer, &mut rsn.brings, standing)))
            }
            Err(EapolUnsent::NotGiven(NotGiven::NotMade)) => {
                rsn.rekey = Rekey::None;
                None
            }
            Err(unsent) => unsent.disconnect_reason().map(Err),
        }
    }

    /// Message 4 of the pairwise key's renewal, under the key in use. It brings the new keys, which
    /// the engine puts in place once it is delivered.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 12.7.6.4, e) to g).
    #[inline(never)]
    fn owe_renewal<E: Engines>(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        until: Instant,
        engines: &mut E,
    ) -> Option<Result<Owed<T, C>, StaDisconnectReason>> {
        let Up {
            connected,
            protected: Protected::Rsn(_, rsn),
        } = connected
        else {
            return None;
        };
        let Rekey::Renewal(Renewal { keys, answer, .. }) = &mut rsn.rekey else {
            return None;
        };
        if !matches!(answer, RenewalAnswer::Owed)
            || connected.transmission != Transmission::Free
            || !self.link_up(connected.power)
        {
            return None;
        }
        let Ok(group) = self.group_word(keys.group.group()) else {
            return Some(Err(StaDisconnectReason::HandshakeFailed));
        };
        let message = rsn.supplicant.answer(keys.group.response());
        let message = self.encode_eapol(
            (member.network.bssid(), member.qos),
            AcAdmission::from_edca(member.bss.edca.get().wmm()),
            (EapolProtection::Pairwise, &message),
            (member.rate, until),
            TxPurpose::Connected(Sending::RenewalMessage4),
            engines,
        );
        match message {
            Ok(message) => {
                *answer = RenewalAnswer::Out;
                connected.transmission = Transmission::Busy;
                let key = Ccmp128Key::new(keys.pairwise.key().as_bytes());
                let brings = Brings {
                    link_key: Some(new_key(member.network.bssid(), key)),
                    group_word: group,
                };
                let message = self.courier.with(message, With::Delivered(brings));
                Some(Ok(Owed::Command(message)))
            }
            Err(EapolUnsent::NotGiven(NotGiven::NotMade)) => {
                *answer = RenewalAnswer::Unheard;
                None
            }
            Err(unsent) => unsent.disconnect_reason().map(Err),
        }
    }

    /// The report of the overlapping networks, or the beginning of the search's next visit.
    fn owe_overlaps(
        &mut self,
        member: &Membership<C>,
        connected: &mut Connected<C>,
        now: Instant,
        arbiter: &Arbiter<'id, C, T::ArbiterPath>,
    ) -> Result<ActionProgress<Owed<T, C>>, StaDisconnectReason> {
        if !connected.stands() || matches!(connected.background, Absences::Of(_)) {
            return Ok(ActionProgress::Wait);
        }
        connected.overlaps.turn(now);
        if let Some(heard) = connected.overlaps.report()
            && frame_room((member, connected), self.absence, self.courier) == SendRoom::Free
        {
            let mut place = [0; REPORT_CAPACITY];
            let given = heard.encode(&mut place).map(|body| {
                // A Public Action frame is not robust: it goes open on a protected link too.
                self.encode_management(
                    StaManagementSubtype::Action,
                    member.network.bssid(),
                    body,
                    (member.rate, self.lasts(now)),
                    TxPurpose::Connected(Sending::Overlaps),
                    FrameProtection::Unprotected,
                )
            });
            match given {
                Some(Ok(command)) => {
                    connected.overlaps.reported();
                    connected.transmission = Transmission::Busy;
                    return Ok(ActionProgress::Action(Owed::Command(command)));
                }
                None | Some(Err(NotGiven::NotMade)) => connected.overlaps.reported(),
                Some(Err(not)) => return not.reason().map_or(Ok(ActionProgress::Wait), Err),
            }
        }
        let home = member.channel.channel();
        let others = self
            .config
            .channels
            .iter()
            .map(|scanned| scanned.channel)
            .filter(move |channel| {
                let channel = channel.channel();
                channel.band() == Band::Ghz2_4 && channel.primary() != home.primary()
            });
        let Some(longest) = NonZeroDuration::new(arbiter.longest_listening()) else {
            return Ok(ActionProgress::Wait);
        };
        let Some(channel) = connected.overlaps.visit(now, others, longest) else {
            return Ok(ActionProgress::Wait);
        };
        connected.background = Absences::Of(Background {
            whose: Whose::Overlaps(Behind::Nothing),
            visit: ScanVisit::alone(channel),
            skipped: 0,
            step: BackgroundStep::NeedAbsence,
        });
        Ok(ActionProgress::Transition)
    }

    /// The background scan's action, or a Null the access point is owed.
    fn owe_background(
        &mut self,
        member: &Membership<C>,
        connected: &mut Up<'_, C>,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
    ) -> Result<ActionProgress<Owed<T, C>>, StaDisconnectReason> {
        match self.owe_overlaps(member, connected, now, arbiter)? {
            ActionProgress::Wait => {}
            progress => return Ok(progress),
        }
        let link = member.peer.associated.format;
        let network = member.network;
        let home = member.channel;
        let protection = match &connected.protected {
            Protected::Open => InterfaceProtection::Open,
            Protected::Rsn(kept, _) => InterfaceProtection::Ccmp128(kept.spp),
        };
        let connected = &mut *connected.connected;
        let back = self.absence.back();
        let mut owed = None;
        let mut says = None;
        if let Absences::Of(background) = &mut connected.background {
            let step = background.step;
            background.step = match step {
                // What goes on the network's channel waits for the end of its silence.
                BackgroundStep::NeedAbsence
                | BackgroundStep::NeedSleep
                | BackgroundStep::NeedWake
                | BackgroundStep::HomeProbe { .. }
                    if member.quiets.runs() =>
                {
                    step
                }
                // The network's own channel: no absence.
                BackgroundStep::NeedAbsence if background.visit.channel == home => {
                    owed =
                        self.configure(bss_rules(network, Rules::<C::Caps>::WIDENED, protection));
                    behind(&owed, step, BackgroundStep::AwaitWidened)
                }
                BackgroundStep::NeedAbsence => {
                    let dwell = match background.whose {
                        Whose::Scan => self.config.dwell,
                        Whose::Overlaps(_) => arbiter.longest_listening(),
                    };
                    let listens = (background.visit.channel, dwell);
                    background.step = match self.absence.ask(arbiter, now, listens, self.lease) {
                        Asked::Granted(()) => BackgroundStep::NeedSleep,
                        Asked::Refused(NotThere) => BackgroundStep::AwaitLinkEnd,
                        Asked::Out => return Ok(ActionProgress::Wait),
                    };
                    return Ok(ActionProgress::Transition);
                }
                BackgroundStep::NeedSleep if (connected.transmission == Transmission::Free) => {
                    says = Some(StationIs::Away);
                    BackgroundStep::AwaitSleep
                }
                BackgroundStep::NeedReady => {
                    self.absence.ready(arbiter);
                    BackgroundStep::AwaitStart
                }
                BackgroundStep::NeedConfigure => {
                    owed = self.configure((StationReceive::OtherBssManagement, protection));
                    behind(&owed, step, BackgroundStep::AwaitConfigured)
                }
                BackgroundStep::NeedProbe if (connected.transmission == Transmission::Free) => {
                    let until = back.unwrap_or_else(|| now.saturating_add(self.config.dwell));
                    match self.probe(
                        &mut connected.transmission,
                        (background.visit.channel, background.whose, link),
                        until,
                    )? {
                        Probed::Goes(probe) => {
                            owed = Some(probe);
                            BackgroundStep::Listen
                        }
                        Probed::NotMade => BackgroundStep::Listen,
                        Probed::Waits => BackgroundStep::NeedProbe,
                    }
                }
                BackgroundStep::NeedHome => {
                    owed = self.configure(bss_rules(network, Rules::<C::Caps>::MEMBER, protection));
                    behind(&owed, step, BackgroundStep::AwaitHome)
                }
                // Nor here, behind the move back (11.8.8.1): the same constant.
                BackgroundStep::NeedWake if (connected.transmission == Transmission::Free) => {
                    says = Some(StationIs::Home);
                    BackgroundStep::AwaitWake
                }
                BackgroundStep::HomeProbe { until }
                    if (connected.transmission == Transmission::Free) =>
                {
                    match self.probe(
                        &mut connected.transmission,
                        (background.visit.channel, background.whose, link),
                        until,
                    )? {
                        Probed::Goes(probe) => {
                            owed = Some(probe);
                            BackgroundStep::HomeListen { until }
                        }
                        Probed::NotMade => BackgroundStep::HomeListen { until },
                        Probed::Waits => BackgroundStep::HomeProbe { until },
                    }
                }
                BackgroundStep::Narrow => {
                    owed = self.configure(bss_rules(network, Rules::<C::Caps>::MEMBER, protection));
                    behind(&owed, step, BackgroundStep::AwaitNarrowed)
                }
                step => step,
            };
        } else if connected.wake == Owing::Owed
            && !connected.power.asleep()
            && (connected.transmission == Transmission::Free)
        {
            // The access point buffers for an awake station: PM=0 again.
            connected.wake = Owing::Clear;
            says = Some(StationIs::Home);
        } else {
            // Nothing is owed to the access point now.
        }
        if let Some(is) = says {
            match self.says(member, connected, is, now) {
                Some(command) => owed = Some(Owed::Command(command)),
                // Its last word is still out: the step waits for its end.
                None => match (&mut connected.background, is) {
                    (Absences::Of(background), StationIs::Away) => {
                        background.step = BackgroundStep::NeedSleep;
                    }
                    (Absences::Of(background), StationIs::Home) => {
                        background.step = BackgroundStep::NeedWake;
                    }
                    (Absences::None, _) => connected.wake = Owing::Owed,
                },
            }
        }
        Ok(owed.into())
    }

    /// A Probe Request of the background scan of a station whose link is `link`, marked in flight.
    fn probe(
        &mut self,
        transmission: &mut Transmission,
        (channel, whose, link): (C, Whose, PeerFormat<StaHePeer>),
        until: Instant,
    ) -> Result<Probed<T, C>, StaDisconnectReason> {
        // Where the domain lets one only listen, the visit does.
        let Some(channel) = channel.active() else {
            return Ok(Probed::NotMade);
        };
        match self.encode_probe(
            match whose {
                Whose::Scan => Asks::Everybody(channel),
                Whose::Overlaps(_) => Asks::EveryNetwork(channel),
            },
            Some(link),
            until,
            TxPurpose::Connected(Sending::Probe),
        ) {
            Ok(transmit) => {
                *transmission = Transmission::Busy;
                Ok(Probed::Goes(Owed::Command(transmit)))
            }
            Err(NotGiven::NotMade) => Ok(Probed::NotMade),
            Err(not) => not.reason().map_or(Ok(Probed::Waits), Err),
        }
    }

    /// Tell the access point where the station `is`: the engine writes the Null, rests the link's
    /// data from the word that it leaves on, and lets it go from the word that it is back. No frame
    /// of the station's goes until its end.
    fn says(
        &mut self,
        member: &Membership<C>,
        connected: &mut Connected<C>,
        is: StationIs,
        now: Instant,
    ) -> Option<Command<T, C::Caps>> {
        let how = SaysHow {
            plan: ManagementTxPlan::new(member.rate, crate::power_save::NULL_TRANSMISSIONS),
            until: self.lasts(now),
        };
        let command = self.courier.is(is, how)?;
        connected.transmission = match is {
            StationIs::Home => Transmission::Waking,
            StationIs::Away => Transmission::Busy,
        };
        Some(command)
    }

    /// The word where the station `is` came to `outcome`.
    fn said(
        &mut self,
        connected: &mut Connected<C>,
        now: Instant,
        (is, outcome): (StationIs, NullOutcome),
    ) {
        connected.transmission = Transmission::Free;
        let (power, awaits) = match is {
            StationIs::Home => (StaPowerManagement::Active, BackgroundStep::AwaitWake),
            StationIs::Away => (StaPowerManagement::PowerSave, BackgroundStep::AwaitSleep),
        };
        connected.power.null_sent(power, outcome);
        match connected.sleeper.doze {
            Doze::AwaitsAway => {
                let sleeps = &self.config.power_save;
                connected.sleeper.said_away(outcome, now, sleeps);
                return;
            }
            Doze::AwaitsHome => {
                connected.sleeper.said_home(now, &self.config.power_save);
                return;
            }
            _ => {}
        }
        let Absences::Of(background) = &mut connected.background else {
            return;
        };
        if background.step != awaits {
            return;
        }
        match (is, outcome) {
            (StationIs::Home, _) => self.next_visit(background),
            (StationIs::Away, NullOutcome::Delivered) => {
                background.step = BackgroundStep::NeedReady;
            }
            // Not delivered: no readiness; the arbiter cancels the absence at its start.
            (StationIs::Away, NullOutcome::Unconfirmed) => {
                background.step = BackgroundStep::AwaitStart;
            }
        }
    }

    /// The frame that the join's SAE exchange owes. Its operation is asked for behind it
    /// ([`Station::operation`]).
    #[inline(never)]
    fn owe_sae<E: Engines>(
        &mut self,
        join: &mut Join<C>,
        now: Instant,
        engines: &mut E,
    ) -> ActionStep<T, C> {
        // Each is made where it is given: a step held here would be copied out.
        let wait = || (Change::Keep, ActionProgress::Wait);
        let leave = |reason| (leave_unkeyed(reason), ActionProgress::Transition);
        let bssid = join.access_point.bssid();
        let JoinStep::Sae(authentication) = &mut join.step else {
            return wait();
        };
        if let StaSaeEvent::Failed(reason) = authentication.on_deadline(now) {
            return leave(StaDisconnectReason::Sae(reason));
        }
        if let StaSaeEvent::Failed(reason) = authentication.begin(engines) {
            return leave(StaDisconnectReason::Sae(reason));
        }
        // The access point's Confirm may be here since before ours went.
        match authentication.read_early(engines) {
            StaSaeEvent::Going => {}
            event => return (self.sae_event(join, event), ActionProgress::Transition),
        }
        if authentication.owes_frame() {
            if !self.courier.has_block() {
                return wait();
            }
            let transmission =
                match authentication.transmission(now, &self.config.policy.sae, engines) {
                    Some(Ok(transmission)) => transmission,
                    Some(Err(reason)) => return leave(StaDisconnectReason::Sae(reason)),
                    None => return wait(),
                };
            let source = self.config.address;
            let Some(rate) = before_link(join.channel.channel()) else {
                return leave(StaDisconnectReason::TransmitRefused(TxRefusal::NoRate));
            };
            let order = management_order((rate, self.lasts(now)), FrameProtection::Unprotected);
            let given = self.encode(TxPurpose::SaeAuthentication, order, |frame| {
                oer_protocols_ieee80211_wire::station::SaeAuthenticationFrame {
                    source,
                    bssid,
                    sequence_number: UNNUMBERED,
                    transaction: transmission.transaction,
                    status_code: transmission.status_code,
                    body: transmission.body(),
                }
                .encode(frame)
                .ok()
            });
            return match given {
                Ok(command) => (Change::Keep, ActionProgress::Action(Owed::Command(command))),
                Err(not) => not.reason().map_or_else(wait, leave),
            };
        }
        wait()
    }

    /// The operation that was out ended: its exchange goes on, or the exchange
    /// is no more and the completion says nothing.
    fn computed<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        completion: Completion<StationAsker>,
        lent: StaLent<'_, E, R>,
    ) {
        if let State::Join(join) = state
            && let JoinStep::Sae(authentication) = &mut join.step
            && authentication.computing() == Some(SaeComputing::Out)
        {
            let event = authentication.completed(completion, (lent.engines, lent.random));
            let change = self.sae_event(join, event);
            self.change(state, change);
        }
    }

    #[inline(never)]
    fn owe_join<E: Engines, R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        lent: &mut StaLent<'_, E, R>,
    ) -> ActionStep<T, C> {
        let State::Join(join) = state else {
            return (Change::Keep, ActionProgress::Wait);
        };
        if let JoinStep::Sae(_) = &join.step {
            return self.owe_sae(join, now, lent.engines);
        }
        if match &join.step {
            JoinStep::NeedLease => true,
            JoinStep::RetryAt(at) => now >= *at,
            _ => false,
        } {
            let step = match self.lease.join(arbiter, now, join.channel) {
                Asked::Granted(()) => JoinStep::AwaitStart,
                Asked::Refused(Refusal::TooSoon { retry_at }) => JoinStep::RetryAt(retry_at),
                Asked::Refused(refusal @ Refusal::NoRun) => {
                    let reason = StaDisconnectReason::Refused(refusal);
                    return (leave_unkeyed(reason), ActionProgress::Transition);
                }
                Asked::Out => return (Change::Keep, ActionProgress::Wait),
            };
            join.step = step;
            return (Change::Keep, ActionProgress::Wait);
        }
        // Each step changes where it lies, once what it owes is given.
        let owed = match &mut join.step {
            // Before authentication, as the vendor station's connect does
            // (`libnet80211.a[wl_cnx.o]::cnx_connect_to_bss`): an HE20 join's
            // HE BSS with the color the scan heard, `Off` for any other. The beacons of a set of BSSIDs come beside the
            // words of HE alone, so a join of any format has them there.
            JoinStep::NeedHe => {
                let set = join.access_point.network.set();
                let color = oer_protocols_ieee80211_wire::he::parse_he_operation(
                    join.access_point.he_operation_ie_bytes(),
                )
                .ok()
                .as_ref()
                .map(HeBssColor::of);
                let he = match (join.phy, color, set) {
                    (NegotiatedPhy::He { .. }, None, _) => {
                        return (
                            leave_unkeyed(StaDisconnectReason::HeNotGranted),
                            ActionProgress::Transition,
                        );
                    }
                    (NegotiatedPhy::He { .. }, Some(color), set) => StationHe::Bss { color, set },
                    (_, color, Some(set)) => StationHe::Bss {
                        color: color.unwrap_or(HeBssColor::UNUSED),
                        set: Some(set),
                    },
                    (_, _, None) => StationHe::Off,
                };
                let command = self.courier.he(he);
                if command.is_some() {
                    *self.he = match he {
                        StationHe::Bss { color, .. } => HeldHe::Of(color),
                        _ => HeldHe::None,
                    };
                    join.step = JoinStep::NeedPower;
                }
                command.map(Owed::Command)
            }
            JoinStep::NeedPower => {
                let limit = join.access_point.power;
                if *self.power == limit {
                    join.step = JoinStep::NeedConfigure;
                    return (Change::Keep, ActionProgress::Transition);
                }
                let command = self.courier.power(limit);
                if command.is_some() {
                    *self.power = limit;
                    join.step = JoinStep::NeedConfigure;
                }
                command.map(Owed::Command)
            }
            JoinStep::NeedConfigure => {
                let protection = match join.rsn.security() {
                    AssociationSecurity::Open => InterfaceProtection::Open,
                    AssociationSecurity::Rsn(rsn) => InterfaceProtection::Ccmp128(rsn.spp),
                };
                let receive = bss_rules(
                    join.access_point.network,
                    Rules::<C::Caps>::MEMBER,
                    protection,
                );
                let command = self.configure(receive);
                if command.is_some() {
                    join.step = JoinStep::AwaitConfigured;
                }
                command
            }
            JoinStep::Authenticate(authentication, _)
                if authentication.owes_request() && self.courier.has_block() =>
            {
                let bssid = join.access_point.bssid();
                let source = self.config.address;
                let Some(rate) = before_link(join.channel.channel()) else {
                    return (
                        leave_unkeyed(StaDisconnectReason::TransmitRefused(TxRefusal::NoRate)),
                        ActionProgress::Transition,
                    );
                };
                let until = now.saturating_add(self.config.policy.authentication.get());
                let order = management_order((rate, until), FrameProtection::Unprotected);
                let given = self.encode(TxPurpose::Authentication, order, |frame| {
                    OpenAuthenticationRequest {
                        source,
                        bssid,
                        sequence_number: UNNUMBERED,
                    }
                    .encode(frame)
                    .ok()
                });
                match given {
                    Ok(command) => {
                        authentication.request_goes();
                        Some(Owed::Command(command))
                    }
                    Err(NotGiven::NotMade) => {
                        authentication.request_goes();
                        let event = authentication.request_unheard();
                        let change = self.authentication_event(join, event);
                        return (change, ActionProgress::Transition);
                    }
                    Err(not) => match not.reason() {
                        Some(reason) => {
                            return (leave_unkeyed(reason), ActionProgress::Transition);
                        }
                        None => None,
                    },
                }
            }
            JoinStep::Associate(runtime, _)
                if runtime.owes_request(now) && self.courier.has_block() =>
            {
                let capabilities = self.config.association;
                let phy = join
                    .phy
                    .elements(capabilities, join.channel.channel().band());
                let power = join.power;
                let scanned = self.config.channels.iter();
                let channels =
                    SupportedChannels::new(scanned.map(|scanned| scanned.channel.channel()));
                let operates = self.operates(join.channel.channel());
                let address = self.config.address;
                let listen_interval = self.config.listen_interval.interval();
                let access_point = &join.access_point;
                let name = self.profile.ssid.as_ref();
                let rsn = &join.rsn;
                let selection = match join.overriding {
                    Overriding::Nothing => None,
                    Overriding::By { taken, .. } => Some(taken),
                };
                let Some(rate) = before_link(join.channel.channel()) else {
                    let reason = StaDisconnectReason::TransmitRefused(TxRefusal::NoRate);
                    return (leave_unkeyed(reason), ActionProgress::Transition);
                };
                let until = now.saturating_add(self.config.policy.association.answer.get());
                let order = management_order((rate, until), FrameProtection::Unprotected);
                let given = self.encode(TxPurpose::Association, order, |frame| {
                    AssociationRequest {
                        source: address,
                        ssid: name,
                        access_point,
                        sequence_number: UNNUMBERED,
                        listen_interval,
                        phy,
                        power,
                        channels,
                        operates,
                        security: rsn,
                        selection,
                    }
                    .encode(frame, capabilities)
                    .ok()
                });
                match given {
                    Ok(command) => {
                        runtime.request_goes(now);
                        Some(Owed::Command(command))
                    }
                    Err(NotGiven::NotMade) => {
                        runtime.request_goes(now);
                        return (
                            goes_on(runtime.request_unheard()),
                            ActionProgress::Transition,
                        );
                    }
                    Err(not) => match not.reason() {
                        Some(reason) => {
                            return (leave_unkeyed(reason), ActionProgress::Transition);
                        }
                        None => None,
                    },
                }
            }
            JoinStep::Associated(association, owes) => match *owes {
                AssociationOwes::Notice => {
                    *owes = match association.peer.associated.format.he() {
                        Some(_) => AssociationOwes::He,
                        None => AssociationOwes::Link,
                    };
                    Some(Owed::Associated(association.peer))
                }
                AssociationOwes::He => {
                    let format = &association.peer.associated.format;
                    let (he, held) = match format.he() {
                        Some(he) => (
                            StationHe::He {
                                association: he.association,
                                set: join.access_point.network.set(),
                            },
                            HeldHe::Of(he.association.color()),
                        ),
                        None => (StationHe::Off, HeldHe::None),
                    };
                    let command = self.courier.he(he);
                    if command.is_some() {
                        *self.he = held;
                        *owes = AssociationOwes::Link;
                    }
                    command.map(Owed::Command)
                }
                AssociationOwes::Link => {
                    let change = self.joined(state, now, lent.random);
                    return (change, ActionProgress::Transition);
                }
            },
            JoinStep::NeedLease
            | JoinStep::RetryAt(_)
            | JoinStep::AwaitStart
            | JoinStep::AwaitConfigured
            | JoinStep::Authenticate(..)
            | JoinStep::Associate(..)
            | JoinStep::Sae(_) => None,
        };
        (Change::Keep, owed.into())
    }

    /// The associated station: its handshake, or, on an open network,
    /// connected.
    #[inline(never)]
    fn joined<R: RandomSource>(
        &mut self,
        state: &mut State<C>,
        now: Instant,
        random: &mut R,
    ) -> Change<C> {
        let State::Join(join) = &*state else {
            return Change::Keep;
        };
        let JoinStep::Associated(association, _) = &join.step else {
            return Change::Keep;
        };
        let &Association {
            association_id,
            peer,
            edca,
            ref key,
        } = association;
        let network = join.access_point.network;
        let bssid = network.bssid();
        let channel = join.channel;
        // Its management frames and the engine's go at a rate that every station of the BSS has.
        let basic = &peer.associated.protection.basic_rates;
        let Some(rate) = management_rate(channel.channel().band(), Some(basic)) else {
            return leave_unkeyed(StaDisconnectReason::TransmitRefused(TxRefusal::NoRate));
        };
        let qos = if join.access_point.wmm_ie_bytes().is_empty() {
            PeerQos::NonQos
        } else {
            PeerQos::Qos
        };
        let own = (network, channel, rate, qos);
        let spectrum = Spectrum {
            managed: join.access_point.capability_info.spectrum_management(),
            power: join.power,
            clock: None,
        };
        let limits = (join.access_point.power, spectrum);
        self.reports.clear();
        if let Some(tx) = self.tx_agreements.as_deref_mut() {
            tx.associate(block_ack_admission(qos, &peer));
        }
        let pmk = match key {
            AssociationKey::Protected(pmk) => pmk.duplicate(),
            AssociationKey::Open => {
                state.associated(own, association_id, &peer, edca, limits);
                return Change::Keep;
            }
        };
        // Nothing protects the station's farewell before the first key.
        let leaves = |reason| {
            leave_keyed(
                reason,
                Some(Deauthentication {
                    bssid,
                    rate,
                    reason_code: ReasonCode::UNSPECIFIED,
                    protection: FrameProtection::Unprotected,
                }),
            )
        };
        let deadline = RsnStaResponseDeadline::start(
            RsnStaResponseWait::Message1,
            self.config.policy.message1.get(),
            now,
        );
        let Ok(nonce) = SupplicantNonce::draw(random) else {
            return leaves(StaDisconnectReason::NoRandom);
        };
        let AssociationSecurity::Rsn(rsn) = join.rsn.security() else {
            return leave_unkeyed(StaDisconnectReason::AssociationFailed);
        };
        let association = RsnStaAssociation {
            local: self.config.address.get(),
            authenticator: bssid.get(),
            akm: rsn.akm.akm(),
            group_management: rsn.management,
            own_elements: join.rsn.as_bytes(),
            announced: match join.overriding {
                Overriding::Nothing => AnnouncedParameters::Plain {
                    rsn_ie: join.access_point.rsn_ie_bytes(),
                    rsnxe: join.access_point.rsnxe_bytes(),
                },
                Overriding::By { taken, digest } => {
                    AnnouncedParameters::Overridden { digest, taken }
                }
            },
        };
        match RsnSupplicantAssociation::of(association) {
            Ok(association) => {
                let kept = RsnKept {
                    association,
                    pmk,
                    spp: rsn.spp,
                };
                let handshake = Handshake {
                    supplicant: RsnStaHandshake::new(nonce),
                    deadline,
                };
                state.associated(own, association_id, &peer, edca, limits);
                if let State::Associated(associated) = state {
                    associated.link.begins(kept, handshake);
                }
                Change::Keep
            }
            Err(_) => leaves(StaDisconnectReason::HandshakeFailed),
        }
    }

    /// Until when a frame lasts that has no deadline of its own.
    fn lasts(&self, now: Instant) -> Instant {
        now.saturating_add(self.config.policy.frame.get())
    }

    /// Encode a frame of `purpose`, which goes as `order` says, in the station's block, and give
    /// it.
    fn encode(
        &mut self,
        purpose: TxPurpose,
        order: FrameOrder,
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Command<T, C::Caps>, NotGiven> {
        let epoch = self.epochs.current();
        let tag = StaTxTag { epoch, purpose };
        match self.courier.frame(tag, order, write) {
            Ok(Some(command)) => Ok(command),
            Ok(None) => Err(NotGiven::Out),
            Err(NotMade) => Err(NotGiven::NotMade),
        }
    }

    /// Whether the connected link is up: the station is home and awake.
    fn link_up(&self, power: PowerSaveView) -> bool {
        self.absence.is_home() && !power.asleep()
    }

    /// The operating classes of the station, which is on `channel`: those of the channels that it scans and
    /// of the 40 MHz ones that its request lets it join, which are its country's as its composition
    /// made them.
    fn operates(&self, channel: Channel) -> SupportedOperatingClasses {
        let wide = self.profile.phy.wide(self.config.wide_channels);
        let wide = wide.iter().map(|wide| wide.channel());
        let scanned = self.config.channels.iter();
        let scanned = scanned.map(|scanned| scanned.channel.channel());
        SupportedOperatingClasses::new(channel, wide.chain(scanned))
    }

    /// A Probe Request that asks `asks`, whose answers are listened for until `until`, of a station in the
    /// format and width of `link` with its access point, or of one that has no network yet.
    fn encode_probe(
        &mut self,
        asks: Asks<C::Caps>,
        link: Option<PeerFormat<StaHePeer>>,
        until: Instant,
        purpose: TxPurpose,
    ) -> Result<Command<T, C::Caps>, NotGiven> {
        let mut rates =
            heapless::Vec::<AdvertisedRate, { <SupportedRate as Member>::ALL.len() }>::new();
        for rate in self.config.supported_rates.members() {
            let rate = if self.config.basic_rates.contains(rate) {
                AdvertisedRate::Basic(rate)
            } else {
                AdvertisedRate::Other(rate)
            };
            // The list has a place for each rate there is.
            rates.push(rate).map_err(|_| NotGiven::NotMade)?;
        }
        let address = self.config.address.get();
        let ssid: &[u8] = match &asks {
            Asks::Everybody(_) | Asks::Bss(..) => &self.profile.ssid,
            // The wildcard SSID (IEEE Std 802.11-2024, 9.4.2.2).
            Asks::EveryNetwork(_) => &[],
        };
        let on = match &asks {
            Asks::Everybody(channel) | Asks::EveryNetwork(channel) => channel.channel(),
            Asks::Bss(_, _, channel) => *channel,
        };
        let operates = self.operates(on);
        // Of a station that has a network, as its association said: that does not change while it lasts
        // (IEEE Std 802.11-2024, 11.15.4.2).
        let (mode, peer) = match link {
            Some(link) => (link.mode(), link.ht().copied()),
            None => {
                let phy = self.profile.phy;
                (phy.unassociated(self.config.wide_channels), None)
            }
        };
        let ht_capability = mode.ht_capability(self.config.association.ht, on.band(), peer);
        let he_capability = (mode.format() == PhyFormat::He).then_some(&self.config.association.he);
        let (to, order) = match asks {
            Asks::Everybody(channel) | Asks::EveryNetwork(channel) => {
                let rate = before_link(channel.channel()).ok_or(NotGiven::NoRate)?;
                let order = FrameOrder {
                    class: FrameClass::Probe,
                    sealed: FrameProtection::Unprotected,
                    plan: broadcast(rate),
                    until,
                    goes: FrameGoes::On(channel.channel()),
                };
                (Eui48::BROADCAST, order)
            }
            Asks::Bss(bssid, rate, _) => {
                let order = management_order((rate, until), FrameProtection::Unprotected);
                (bssid.get(), order)
            }
        };
        self.encode(purpose, order, |output| {
            ProbeRequest {
                destination: to,
                source: address,
                bssid: to,
                sequence_number: UNNUMBERED,
                ssid,
                supported_rates: &rates,
                operates,
                ht_capability: ht_capability.as_ref(),
                he_capability,
            }
            .encode(output)
            .ok()
        })
    }

    fn encode_management(
        &mut self,
        subtype: StaManagementSubtype,
        bssid: Bssid,
        body: &[u8],
        going: (LegacyRate, Instant),
        purpose: TxPurpose,
        protection: FrameProtection,
    ) -> Result<Command<T, C::Caps>, NotGiven> {
        let source = self.config.address;
        self.encode(purpose, management_order(going, protection), |frame| {
            match protection {
                FrameProtection::Protected => {
                    oer_protocols_ieee80211_wire::station::StaProtectedManagementFrame {
                        subtype,
                        source,
                        bssid,
                        sequence_number: UNNUMBERED,
                        ccmp_header: [0; 8],
                        body,
                    }
                    .encode(frame)
                }
                FrameProtection::Unprotected => StaManagementFrame {
                    subtype,
                    source,
                    bssid,
                    sequence_number: UNNUMBERED,
                    body,
                }
                .encode(frame),
            }
            .ok()
        })
    }
}

/// The body of an Action frame of the access point at `bssid` that came in the open. Where the link
/// has management frames under this `protection`, only one of a category that is never protected is
/// taken so: it is as good as an open beacon (IEEE Std 802.11-2024, 9.4.1.11).
fn open_action<'a>(
    management: Management<'a>,
    bssid: Bssid,
    protection: FrameProtection,
) -> Option<&'a [u8]> {
    let header = management.header();
    let &[category, ..] = header.body() else {
        return None;
    };
    let category = ActionCategory::new(category);
    if management.subtype() != ManagementSubtype::Action
        || header.control().protected()
        || !management.is_of(bssid)
        || category == ActionCategory::PROTECTED_DUAL_OF_PUBLIC_ACTION
        || (protection == FrameProtection::Protected && category.is_robust())
    {
        return None;
    }
    Some(header.body())
}

/// The rate of a frame to a network that the station has no link to yet: its band's lowest.
fn before_link(channel: Channel) -> Option<LegacyRate> {
    management_rate(channel.band(), None)
}

/// What a frame of the station's has for its Sequence Number: the engine numbers it.
const UNNUMBERED: SequenceNumber = SequenceNumber::ZERO;

/// How a management frame to one station goes.
const fn management_order(
    (rate, until): (LegacyRate, Instant),
    sealed: FrameProtection,
) -> FrameOrder {
    FrameOrder {
        class: FrameClass::Management,
        sealed,
        plan: unicast(rate),
        until,
        goes: FrameGoes::Home,
    }
}

/// Why a frame that was not sent ends what it was for; `None` when it is as one that nobody
/// acknowledged.
const fn refusal(why: Unsent) -> Option<TxRefusal> {
    match why {
        Unsent::NoLink => Some(TxRefusal::LinkChanged),
        Unsent::NoKey => Some(TxRefusal::NoKey),
        Unsent::Over | Unsent::Stopped => None,
    }
}

/// `next`, once the rule that is `owed` is on its way; `step` while the one before it is still being
/// set.
const fn behind<A>(owed: &Option<A>, step: BackgroundStep, next: BackgroundStep) -> BackgroundStep {
    if owed.is_some() { next } else { step }
}

/// Whether a frame of `connected`'s own goes at once: its link carries, and nothing of its own is out.
fn frame_room<T: StaTypes, C: InstanceChannel>(
    (member, connected): (&Membership<C>, &Connected<C>),
    absence: &AbsenceRight<'_, T::ArbiterPath>,
    courier: &Courier<T, C::Caps>,
) -> SendRoom {
    if connected.transmission == Transmission::Free
        && !connected.is_silent(member)
        && data_link_up(connected, absence)
        && courier.has_block()
    {
        SendRoom::Free
    } else {
        SendRoom::Blocked
    }
}

/// What the sleep of the station owes now.
enum Dozes<T: StaTypes, K: 'static> {
    /// The station is awake: whatever else it owes goes.
    Awake,
    /// Its access point has it asleep: nothing of it goes.
    Wait,
    Owes(Command<T, K>),
}

/// How the station of `member` may sleep at `now` by its `mode`, or all that keeps it awake.
fn keeps_awake<C: InstanceChannel>(
    mode: &PowerSave,
    (member, connected, now): (&Membership<C>, Seen<'_, C>, Instant),
    tx: Option<&Negotiator>,
    reports: &MeasurementReports,
    in_the_way: Option<InTheWay>,
) -> Result<Sleeps, Awake> {
    let sleeps = match mode {
        PowerSave::Awake => None,
        PowerSave::Sleeps(sleeps) => Some(*sleeps),
    };
    let watched = match connected.connected.standing {
        Standing::Stands(LinkWatch::Heard { until }) => now < until,
        Standing::Stands(LinkWatch::Asks { .. } | LinkWatch::Queries)
        | Standing::Confirms(_)
        | Standing::Tells
        | Standing::Reports => false,
    };
    let keys = connected.rsn.is_some_and(|(_, rsn)| rsn.is_busy());
    let queried = connected.rsn.is_some_and(|(_, rsn)| {
        let management = rsn.management.protects();
        management.is_some_and(ManagementProtection::is_busy)
    });
    let visits = matches!(connected.background, Absences::Of(_))
        || connected.overlaps.report().is_some()
        || connected.overlaps.deadline().is_some_and(|due| due <= now);
    let held = Awake::of([
        (sleeps.is_none()).then_some(KeepsAwake::Mode),
        (!watched).then_some(KeepsAwake::Link),
        (!connected.sleeper.knows_the_dtim()).then_some(KeepsAwake::NoTim),
        keys.then_some(KeepsAwake::Keys),
        queried.then_some(KeepsAwake::SaQuery),
        (tx.is_some_and(Negotiator::is_busy)).then_some(KeepsAwake::Agreement),
        (connected.asked.is_some() || connected.sent_away.is_some() || reports.is_owed())
            .then_some(KeepsAwake::Answer),
        (connected.transmission != Transmission::Free || connected.wake == Owing::Owed)
            .then_some(KeepsAwake::Frame),
        visits.then_some(KeepsAwake::Visit),
        (!matches!(connected.moves, Moves::Stays) || !matches!(connected.rests, Rests::No))
            .then_some(KeepsAwake::Moves),
        (member.quiets.deadline().is_some()).then_some(KeepsAwake::Quiet),
        match in_the_way {
            Some(InTheWay::NotThere) => Some(KeepsAwake::NotThere),
            Some(InTheWay::AccessPoint) => Some(KeepsAwake::AccessPoint),
            Some(InTheWay::Move) => Some(KeepsAwake::PortMoves),
            // Of one sleep, and nobody asked for one here.
            Some(InTheWay::TooShort) | None => None,
        },
    ]);
    match (sleeps, held) {
        (Some(sleeps), None) => Ok(sleeps),
        (_, Some(held)) => Err(held),
        // The mode is among them.
        (None, None) => Err(Awake::MODE),
    }
}

/// The engine says that what the sleep of the station in `state` waited for is so.
fn idle<C: InstanceChannel>(state: &mut State<C>) {
    if let State::Associated(associated) = state
        && let Now::Up(_, Up { connected, .. }) = associated.now()
    {
        connected.sleeper.doze = match connected.sleeper.doze {
            Doze::Settles => Doze::NeedsAway,
            Doze::AwaitsGroup { .. } => Doze::NeedsSleep,
            doze => doze,
        };
    }
}

/// The radio's sleep came to `end`, of the station in `state`.
fn woke<C: InstanceChannel>(state: &mut State<C>, end: SleepEnd) {
    if let State::Associated(associated) = state
        && let Now::Up(_, Up { connected, .. }) = associated.now()
        && let Doze::Sleeps {
            until: Until { beacon, back },
            since,
        } = connected.sleeper.doze
    {
        // While it slept nobody could be heard: that is no silence of the access point's.
        if let (SleepEnd::Slept { open }, Standing::Stands(watch)) = (end, &mut connected.standing)
        {
            watch.delayed(open.saturating_duration_since(since));
        }
        connected.sleeper.doze = match end {
            // Before its time somebody waited for the air: what waits is the link's data, which goes once we are home.
            SleepEnd::Slept { open } if back <= open => Doze::Listens { beacon, open },
            SleepEnd::Slept { .. } | SleepEnd::NotBegun => Doze::NeedsHome,
        };
    }
}

/// Whether the transmit agreements of `connected` may owe something now: what they give goes at once,
/// and the engine may be asked.
fn agreements_room<T: StaTypes, C: InstanceChannel>(
    (member, connected): (&Membership<C>, &Connected<C>),
    absence: &AbsenceRight<'_, T::ArbiterPath>,
    courier: &Courier<T, C::Caps>,
) -> SendRoom {
    if courier.may_ask() {
        frame_room((member, connected), absence, courier)
    } else {
        SendRoom::Blocked
    }
}

/// The receive rules of `filter` for `network`, its protected frames treated as
/// `protection` says.
fn bss_rules<K>(
    network: NamedBss,
    filter: SupportedFilter<K, StationRole>,
    protection: InterfaceProtection,
) -> (StationReceive<K>, InterfaceProtection) {
    (StationReceive::Bss { network, filter }, protection)
}

/// Whether `beacon` tells of its network by another name than `ssid`. A hidden one, empty or of zeroes, says nothing.
fn names_another(beacon: &StaBeaconFrame<'_>, ssid: &[u8]) -> bool {
    beacon
        .ssid()
        .is_some_and(|name| name.iter().any(|octet| *octet != 0) && name != ssid)
}

/// A join whose association goes on, or failed.
fn goes_on<C: InstanceChannel>(association: Result<(), StaAssociationFailure>) -> Change<C> {
    match association {
        Ok(()) => Change::Keep,
        Err(failure) => leave_unkeyed(association_failure(failure)),
    }
}

/// Why a station whose association failed is not connected.
fn association_failure(failure: StaAssociationFailure) -> StaDisconnectReason {
    match failure {
        StaAssociationFailure::Timeout
        | StaAssociationFailure::PeerDisconnect(_)
        | StaAssociationFailure::Rejected { .. }
        | StaAssociationFailure::ComebackRefused { .. }
        | StaAssociationFailure::SecurityModeMismatch => StaDisconnectReason::AssociationFailed,
    }
}

/// Leave a network the station holds no key of: receive off, the lease
/// back.
fn leave_unkeyed<C: InstanceChannel>(reason: StaDisconnectReason) -> Change<C> {
    Change::Leave {
        reason,
        step: LeaveStep::NeedStop,
    }
}
fn leave_key_step(deauthentication: Option<Deauthentication>) -> LeaveStep {
    match deauthentication {
        Some(deauthentication) if deauthentication.protection == FrameProtection::Protected => {
            LeaveStep::NeedDeauthentication(deauthentication)
        }
        other => LeaveStep::EndLink(other),
    }
}
fn leave_keyed<C: InstanceChannel>(
    reason: StaDisconnectReason,
    deauthentication: Option<Deauthentication>,
) -> Change<C> {
    Change::Leave {
        reason,
        step: leave_key_step(deauthentication),
    }
}
/// Leave a handshake that failed, deauthenticating with `reason_code`.
fn leave_handshake<C: InstanceChannel>(
    member: &Membership<C>,
    reason_code: ReasonCode,
) -> Change<C> {
    leave_handshake_because(member, StaDisconnectReason::HandshakeFailed, reason_code)
}
/// The join of a station whose request admits `formats`, whose access point took it with `response`, which came with `meta`.
fn associated<C: InstanceChannel>(
    join: &mut Join<C>,
    (formats, unmet): (
        Set<oer_protocols_ieee80211_contracts_lower_mac::PhyFormat>,
        UnmetHe,
    ),
    response: &oer_protocols_ieee80211_wire::station::AssociationResponse,
    metric: LinkMetric,
    key: AssociationKey,
) -> Change<C> {
    let associated = match StaAssociatedPeer::derive(
        &join.access_point,
        join.erp,
        response,
        (formats, join.phy, unmet),
        join.channel,
    ) {
        Ok(associated) => associated,
        Err(error) => {
            return leave_unkeyed(match error {
                StaAssociatedPeerError::HtNotGranted => StaDisconnectReason::HtNotGranted,
                error if error.he() => StaDisconnectReason::HeNotGranted,
                _ => StaDisconnectReason::AssociationFailed,
            });
        }
    };
    // The access point's EDCA set enters here, its windows limited to the interface's, and is
    // refused here: the interface contends by no other.
    let Some(edca) = SupportedEdca::received(StaAssociatedPeer::granted_edca(
        &join.access_point,
        response,
    )) else {
        return leave_unkeyed(StaDisconnectReason::UnsupportedEdca);
    };
    join.step = JoinStep::Associated(
        Association {
            association_id: response.association_id,
            // The rate selection starts from the response's metadata.
            peer: Peer { associated, metric },
            edca,
            key,
        },
        AssociationOwes::Notice,
    );
    Change::Keep
}

/// Leave a handshake for `reason`, deauthenticating with `reason_code`.
fn leave_handshake_because<C: InstanceChannel>(
    member: &Membership<C>,
    reason: StaDisconnectReason,
    reason_code: ReasonCode,
) -> Change<C> {
    leave_keyed(
        reason,
        Some(Deauthentication {
            bssid: member.network.bssid(),
            rate: member.rate,
            reason_code,
            // It has no key yet to go under.
            protection: FrameProtection::Unprotected,
        }),
    )
}
fn leave_connected<C: InstanceChannel>(
    member: &Membership<C>,
    link: Seen<'_, C>,
    reason: StaDisconnectReason,
    reason_code: Option<ReasonCode>,
) -> Change<C> {
    let bssid = member.network.bssid();
    let protection = management_frame_protection(link);
    Change::Leave {
        reason,
        step: LeaveStep::AwaitAbsenceEnd(reason_code.map(|reason_code| Deauthentication {
            bssid,
            rate: member.rate,
            reason_code,
            protection,
        })),
    }
}

/// The access point of the link was heard no more, and answered nothing.
fn lost<C: InstanceChannel>(member: &Membership<C>, link: Seen<'_, C>) -> Change<C> {
    let reason = match refused_beacons(link) {
        BeaconRefusals::NONE => StaDisconnectReason::Lost,
        refused => StaDisconnectReason::BeaconsRefused(refused),
    };
    leave_connected(member, link, reason, Some(ReasonCode::INACTIVITY))
}

fn leave_disabled<C: InstanceChannel>(_connected: &Connected<C>) -> Change<C> {
    Change::Leave {
        reason: StaDisconnectReason::TransmitRefused(TxRefusal::LinkChanged),
        step: LeaveStep::Disabled,
    }
}

/// What a 20/40 BSS Coexistence Management frame says.
fn coexistence_action(management: Management<'_>) -> Option<Coexistence> {
    Coexistence::parse_action(management.frame().get(MANAGEMENT_HEADER_LEN..)?)
}

/// Whom a Probe Request asks.
enum Asks<K> {
    /// Whoever is on the channel. It is the first word there, so the channel is one to begin on.
    Everybody(ActiveChannel<K>),
    /// The same, of whatever network it is: the request names none.
    EveryNetwork(ActiveChannel<K>),
    /// The access point of the station's link, at the rate of the station's frames to it and on the
    /// link's channel.
    Bss(Bssid, LegacyRate, Channel),
}

/// What the watch over a link came to.
enum LinkWatched<T: StaTypes, C: InstanceChannel> {
    Nothing,
    Owes(Result<Owed<T, C>, StaDisconnectReason>),
    Lost,
}

/// A probe of the background scan.
enum Probed<T: StaTypes, C: InstanceChannel> {
    Goes(Owed<T, C>),
    /// The visit listens without one.
    NotMade,
    /// Another frame is on its way.
    Waits,
}

/// Why a frame was not handed out.
#[derive(Debug)]
enum NotGiven {
    /// Another frame is on its way: the station's one block comes with its end.
    Out,
    /// Its block has no room for it, or its fields make none. It ends as one that nobody heard: what
    /// waits for its answer waits for as long, and what it was of goes on or fails by that.
    NotMade,
    /// The channel carries no rate for it.
    NoRate,
}

impl NotGiven {
    /// Why a station that cannot go on without the frame leaves; `None` when it goes on.
    const fn reason(self) -> Option<StaDisconnectReason> {
        match self {
            Self::Out | Self::NotMade => None,
            Self::NoRate => Some(StaDisconnectReason::TransmitRefused(TxRefusal::NoRate)),
        }
    }
}

/// Why an EAPOL frame was not handed out.
#[derive(Debug)]
enum EapolUnsent {
    /// Admission control closes every access category: EAPOL has none to
    /// contend in. Nothing was reserved or numbered.
    NoAdmittedAccessCategory,
    /// The engine of the message's MIC stopped: the handshake ends.
    Unsigned,
    NotGiven(NotGiven),
}

impl From<NotGiven> for EapolUnsent {
    fn from(unsent: NotGiven) -> Self {
        Self::NotGiven(unsent)
    }
}

impl EapolUnsent {
    /// The reason a connected station leaves for a refusal other than its
    /// purpose's frame still out, which only defers the frame.
    fn disconnect_reason(self) -> Option<StaDisconnectReason> {
        match self {
            Self::NoAdmittedAccessCategory => Some(StaDisconnectReason::NoAdmittedAccessCategory),
            Self::Unsigned => Some(StaDisconnectReason::HandshakeFailed),
            Self::NotGiven(not) => not.reason(),
        }
    }
}

/// The user priority of the station's EAPOL: 7, or the canonical priority of
/// the access category admission control leaves it. A BSS that closes every
/// category leaves EAPOL none.
fn eapol_priority(admission: AcAdmission) -> Result<WmmUserPriority, EapolUnsent> {
    admission
        .admitted_user_priority(WmmUserPriority::UP7)
        .ok_or(EapolUnsent::NoAdmittedAccessCategory)
}

/// Report what the scan table did with a frame; an ignored frame is no
/// event.
#[inline(always)]
fn report_scan(events: &mut impl EventSink<StaEvent>, observation: crate::scan::ScanObservation) {
    use crate::scan::ScanObservation;
    let outcome = match observation {
        ScanObservation::Ignored => return,
        ScanObservation::Inserted => ScanOutcome::Inserted,
        ScanObservation::Updated => ScanOutcome::Updated,
        ScanObservation::Duplicate => ScanOutcome::Duplicate,
        ScanObservation::Dropped => ScanOutcome::Dropped,
    };
    report(events, || StaEvent::ScanBssObserved(outcome));
}

#[cfg(test)]
mod tests;
