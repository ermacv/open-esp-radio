#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]
//! A model of hardware behind the port's contract
//! (`design/port-contract-2026-11-16.md` of the notes repository), the
//! subject of the conformance suite (`oer-protocols-ieee80211-testing-conformance`).
//!
//! [`ModelPort`] stands where a chip's port stands: it implements every
//! part of the port: the radio's life ([`RadioPort`]), its wake
//! ([`PortWake`]), the gate ([`GatePort`]), transmit ([`TxPort`]), the
//! link's and the controller's commands ([`LinkCommands`],
//! [`ControlCommands`]) and the receive round's primitives
//! ([`ReceivePort`]) over a modelled MAC:
//!
//! - a ring of descriptors a test lands units on ([`ModelPort::land`]) and
//!   staging places a round stages them into;
//! - [`MODEL_TX_BUFFERS`] transmit buffers of [`MODEL_TX_BYTES`] bytes, a
//!   list of them an access category, and a hardware queue an access
//!   category, with an air a test sets for each: it acknowledges, does
//!   not, times out or denies ([`Air`]);
//! - a MAC a test can tell not to go idle ([`ModelPort::hold_busy`]): a move over it fails, and
//!   a stop ends as every stop does, in the reset of the MAC's block;
//! - each anomaly a backend may indicate, raisable at any point of a run
//!   ([`ModelPort::raise`]);
//! - a record of what it was asked to program in a run
//!   ([`ModelPort::record`]), for "a second run is as the first";
//! - counts of its calls and of the ring's services ([`ModelPort::counts`]).
//!
//! It holds state about its modelled hardware only (rule 7 of the
//! contract): the radio's phase, the ring's and the buffers' positions,
//! what is on the air, its latched facts and its counts. The engine's
//! records `R` it carries and gives back; it never reads them.

extern crate alloc;

pub mod channels;
pub mod engines;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ops::Deref;
use core::task::{Context, Poll, Waker};
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
use oer_protocols_ieee80211_contracts_lower_mac::RemainingLifetime;
use oer_protocols_ieee80211_contracts_lower_mac::Width;
use oer_protocols_ieee80211_contracts_lower_mac::{AckSnr, BlockAckSnr, CountsFrom, SnrSample};
use oer_protocols_ieee80211_contracts_lower_mac::{LinkMetric, RxMetadata, SignalMetadata};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ReceiveFilter, ReceiveRule, Receives, StationReceive,
};
use oer_protocols_ieee80211_contracts_lower_mac::{RxCryptoStatus, RxEvidence, TxResponse};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory};

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::bits::{U8, U16};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::PLACES as PORT_PLACES;
use oer_protocols_ieee80211_contracts_lower_mac::data::Sealed;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AggregateEnd, AggregateOutcome, AggregateWent, Agreement, AgreementAt,
    AgreementSlot, AmpduCapabilities, AmpduLengthTable, AmpduPhy, Asleep, BeforePayload, Behind,
    BlockAckReport, ByCategory, ByContender, CHAIN_FRAMES, ChainKey, ChainLength, Channel,
    ClosePoll, Closing, Contention, ControlCommands, Delivery, Facts, FrameRoom, FrameSet, Frames,
    Front, FrontLength, GatePort, GroupAt, GroupSlot, HardwareIs, HeSu, Ieee80211Capabilities,
    IndeterminateCause, InstalledGroup, InstalledPairwise, InterfaceCounts, InterfaceLayout,
    InterfaceProtection, InterfaceRole, Joins, Laying, LayingBlock, Layout, LayoutRights,
    LinkCommands, LongestAmpdu, LowerMacCapabilities, NoBuffer, NotLaid, PairwiseAt, PairwiseSlot,
    PlaceSet, PortBase, PortKey, PortRates, PortWake, Ppdu, Prepared, Protection, Publish,
    Published, QueueNow, RadioLayout, RadioPort, RateSupport, ReceiveOff, ReceivePort, Receiving,
    Released, Rest, Retired, RetuneCause, RetuneFailure, RetunePoll, Retuning, RingUnits,
    RoomsHome, Running, RxHead, RxMeta, Seal, Sent, SentOf, Settlement, Signal, Single, SingleEnd,
    SingleOutcome, SinglePhy, SingleResponse, SingleWent, SoundingReport, Staged, StagedPlaces,
    Start, StartFailed, StartFailure, StartPoll, Starting, Station, StationHe, StopFrom, StopPoll,
    StopRight, Stopped, Stopping, SupportedBlockAck, SupportedChannel, Taken, TsfIs, TsfRunning,
    TsfStopped, TxContender, TxOutcome, TxPort, TxQueue, TxQueueSet, TxTypes, UnitsHome,
    ValueCommand, VifRole, WakePoll, Waking,
};
use oer_protocols_ieee80211_contracts_lower_mac::{Elsewhere, Exchange, UnitOffset};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckWindow, parse_compressed_block_ack_request,
};
use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId, GroupKeyId};
use oer_protocols_ieee80211_wire::frame::sequence_control;
use oer_protocols_ieee80211_wire::frame::{DecodedHeader, MacHeader, QosAckPolicy};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::multiple_bssid::NamedBss;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, PhyRate};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// The longest MPDU the model carries.
pub const MODEL_MAX_MPDU: usize = 2304;

/// The A-MPDU length the model sends at every HT and HE rate but one.
pub const MODEL_AMPDU_LENGTH: LongestAmpdu = LongestAmpdu::constant::<6_500>();

/// The one rate the model aggregates less at: HT MCS 7 at 20 MHz with the
/// long guard interval, where one frame of the longest MPDU fits and two
/// do not.
pub const MODEL_SHORT_AMPDU_MCS: HtMcs = match HtMcs::new(7) {
    Some(mcs) => mcs,
    None => panic!("MCS 7 is an HT rate"),
};
// The table's entry below is the eighth MCS: the two say the same rate.
const _: () = if MODEL_SHORT_AMPDU_MCS.index() != 7 {
    panic!("the short entry of the table is MCS 7")
};

/// The A-MPDU length at [`MODEL_SHORT_AMPDU_MCS`].
pub const MODEL_SHORT_AMPDU_LENGTH: LongestAmpdu = LongestAmpdu::constant::<3_000>();

/// The model's A-MPDU lengths.
pub static MODEL_AMPDU_LENGTHS: AmpduLengthTable = {
    let mut ht = [[[Some(MODEL_AMPDU_LENGTH); 32]; 2]; 2];
    let [[[_, _, _, _, _, _, _, seven, ..], _], _] = &mut ht;
    *seven = Some(MODEL_SHORT_AMPDU_LENGTH);
    AmpduLengthTable {
        ht,
        he: [[[Some(MODEL_AMPDU_LENGTH); 12]; 3]; 4],
    }
};

/// What the model aggregates.
const MODEL_AMPDU: AmpduCapabilities = AmpduCapabilities {
    max_subframes: MODEL_MAX_SUBFRAMES,
    formats: PhyFormat::Ht.set().union(PhyFormat::He.set()),
    max_length: &MODEL_AMPDU_LENGTHS,
};

/// What the model serves.
pub const MODEL_CAPABILITIES: LowerMacCapabilities = LowerMacCapabilities {
    bands: Band::Ghz2_4.set(),
    formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
        non_ht: Width::Mhz20.set(),
        ht: Width::Mhz20.set().union(Width::Mhz40.set()),
        he: Width::Mhz20.set(),
    },
    rates: RateSupport {
        dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
        ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
        ht_max_mcs: HtMcs::new(7),
        ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
        he_max_mcs: HeMcs::new(9),

        he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
        he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
        spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    },
    ampdu: MODEL_AMPDU,
    max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<
        MODEL_MAX_MPDU,
    >(),
    station_receive_filters: ReceiveRule::BSS_MEMBER.union(ReceiveRule::OtherBssManagement.set()),
    access_point_receive_filters: ReceiveRule::BSS_MEMBER
        .union(ReceiveRule::ProbeRequests.set())
        .union(ReceiveRule::Keyless.set()),
    rx_block_ack_max_tid: Tid::constant::<7>(),
    rx_block_ack_max_window: Some(
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
    ),
    rx_amsdu_in_ampdu: true,
    edca_max_aifsn: U8::constant::<15>(),
    edca_max_cw_exponent: U8::constant::<10>(),
    edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
};

/// The model's capabilities marker.
pub struct ModelCaps;

impl Ieee80211Capabilities for ModelCaps {
    const CAPS: LowerMacCapabilities = MODEL_CAPABILITIES;
}

/// The subframes of one aggregate the model sends.
pub const MODEL_MAX_SUBFRAMES: ChainLength = ChainLength::constant::<32>();
/// The model's staging places.
///
/// A port has at most the contract's places, a bit each of a round's sets: one of
/// more does not build.
///
/// ```compile_fail,E0080
/// use oer_portable_time_values::Instant;
/// use oer_protocols_ieee80211_contracts_lower_mac::{PLACES, Round};
/// use oer_protocols_ieee80211_testing_model::{ModelPort, StationModel};
/// fn round(port: &mut ModelPort<'static, StationModel, { PLACES + 1 }>, now: Instant) {
///     let _ = Round::open(port, now).close();
/// }
/// // Instantiated, so its check runs.
/// let _: fn(&mut ModelPort<'static, StationModel, { PLACES + 1 }>, Instant) = round;
/// ```
pub const MODEL_PLACES: usize = 8;
/// The model's transmit buffers.
pub const MODEL_TX_BUFFERS: usize = 32;
/// The bytes of a model transmit buffer: the longest MPDU it carries.
pub const MODEL_TX_BYTES: usize = MODEL_MAX_MPDU;
/// The descriptors of the model's ring.
pub const MODEL_RING: usize = RING_UNITS as usize;
/// The joined units that the model has a place for at once.
pub const MODEL_JOINED: usize = 2;
/// The same, as the contract counts them.
const RING_UNITS: u8 = 32;
/// The station's group key slots.
pub const MODEL_GROUPS: usize = 2;
/// The receive agreements' slots.
pub const MODEL_AGREEMENTS: usize = 4;

/// The layout of a station alone.
pub type StationModel = RadioLayout<(InterfaceLayout<Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS>,)>;

/// The layout of an access point alone, with `PAIRWISE` pairwise key
/// places, one a client.
pub type AccessPointModel<const PAIRWISE: usize> =
    RadioLayout<(InterfaceLayout<AccessPoint, PAIRWISE, MODEL_GROUPS, MODEL_AGREEMENTS>,)>;

/// The layout of a station and an access point, the access point with
/// `PAIRWISE` pairwise key places, one a client.
pub type StationAccessPointModel<const PAIRWISE: usize> = RadioLayout<(
    InterfaceLayout<Station, 1, MODEL_GROUPS, MODEL_AGREEMENTS>,
    InterfaceLayout<AccessPoint, PAIRWISE, MODEL_GROUPS, MODEL_AGREEMENTS>,
)>;

/// The model's rights of the layout `L`.
pub type ModelRights<'id, L> = LayoutRights<'id, L>;

/// What of a publication a chain keeps.
type WentAs = Ppdu<SingleWent, AggregateWent>;

mod served {
    /// The layouts the model serves, of this crate alone.
    pub trait Sealed {}
}

/// A layout the model serves: a port serves the layouts its `PortBase` is
/// implemented for, and the model is implemented for these. Its tables are as long as the
/// layout says ([`Layout::COUNTS`]).
pub trait Served: served::Sealed + Layout {}

impl served::Sealed for StationModel {}
impl<const PAIRWISE: usize> served::Sealed for AccessPointModel<PAIRWISE> {}
impl<const PAIRWISE: usize> served::Sealed for StationAccessPointModel<PAIRWISE> {}

impl Served for StationModel {}
impl<const PAIRWISE: usize> Served for AccessPointModel<PAIRWISE> {}
impl<const PAIRWISE: usize> Served for StationAccessPointModel<PAIRWISE> {}

/// The pairwise key places of an interface of `counts`, none without one.
fn pairwise(counts: Option<InterfaceCounts>) -> usize {
    counts.map_or(0, |counts| counts.pairwise)
}

/// One publication of an arena, as the model put it on the air.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Publication {
    /// One MPDU went, not an A-MPDU.
    pub single: Went,
    /// The rate it went at.
    pub rate: PhyRate,
    /// The BSS color an HE PPDU carries; `None` for another format.
    pub color: Option<BssColor>,
    /// The protection it went behind.
    pub protection: Protection,
    /// The key a sealed chain named as it started; none of an open one.
    pub sealed: Option<SealedUnder>,
    /// The MPDUs' fronts as they went, the Retry bit set on a frame that
    /// went before.
    pub frames: Vec<Vec<u8>>,
    /// The AIFSN its chain started with.
    pub aifsn: U8<4>,
    /// The backoff in slots its chain started with.
    pub backoff: U16<15>,
    /// From where that counts.
    pub counts: CountsFrom,
    /// The time its chain's frames had left to live.
    pub lifetime: RemainingLifetime,
}

/// The key that a sealed chain named as it started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SealedUnder {
    /// The interface of its frames.
    pub role: VifRole,
    /// The place that the publication named.
    pub key: ChainKey,
    /// The installation that the place held then: the key which sealed the chain. None: the
    /// place was empty.
    pub stamp: Option<Stamp>,
}

/// What the air does with the next frame of a queue.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Air {
    /// The receiver acknowledges it.
    #[default]
    Ack,
    /// The receiver does not.
    NoAck,
    /// The hardware refuses its key: sent or not is not known.
    RefusesKey,
    /// The air denies it.
    Deny,
    /// Its protection exchange draws no CTS: its MPDU does not reach the
    /// air.
    NoCts,
    /// Another queue took its slot: it does not reach the air.
    Collides,
    /// It stays on the air until the air is set again.
    Hold,
    /// It waits for the medium until the air is set again, or a closing gate takes it back.
    Waits,
    /// Its lifetime ends as it waits: the port takes it back.
    TakenBack,
}

impl Air {
    /// Whether a chain has no end by it.
    const fn holds(self) -> bool {
        matches!(self, Self::Hold | Self::Waits)
    }
}

/// An anomaly a backend may indicate: the place that saw it gives nothing
/// until the stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Anomaly {
    /// The MAC's fatal interrupt.
    MacFatal,
    /// A completion status outside the known ones.
    CompletionStatus,
    /// The receive walker's last descriptor absent while the ring is live.
    WalkerLast,
    /// A published frame whose completion does not come after its queue was
    /// disabled.
    NoCompletion,
    /// A queue that did not let its ended chain go at the settlement.
    DetachStuck,
}

/// Whether a part of the hardware runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Switched {
    /// Unmasked, enabled, started or open.
    On,
    /// Masked, disabled, stopped or shut.
    Off,
}

/// What the model was asked to program, in order: each write of an interface's with the values
/// it was given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Programmed {
    /// The channel a start or a retune tuned.
    Channel(Channel),
    /// RF closed for a sleep, or open again.
    Rf(Switched),
    /// The interrupts unmasked or masked.
    Interrupts(Switched),
    /// The transmit queues enabled or disabled.
    Queues(Switched),
    /// The receive walker started or stopped.
    Walker(Switched),
    /// The MAC's runtime started or stopped.
    MacRuntime(Switched),
    /// The gate opened or closed.
    Gate(Switched),
    /// An interface's pairwise key place installed, or cleared (none).
    Pairwise(VifRole, PairwiseAt, Option<HeldPairwise>),
    /// An interface's group key slot installed, or cleared (none).
    Group(VifRole, GroupAt, Option<HeldGroup>),
    /// An interface's receive agreement begun, or ended (none).
    Agreement(VifRole, AgreementAt, Option<HeldAgreement>),
    /// An interface's receive rule set or changed, or ended (none).
    Receive(VifRole, Option<HeldRule>),
    /// The access point's TSF started or stopped.
    Tsf(TsfIs),
    /// The station's HE state set.
    He,
    /// How the station's reports of a sounding go, set.
    SoundingReport,
    /// The most that the station's network lets it send at, set.
    Power,
    /// The MAC's block reset, in which every stop ends.
    BlockReset,
}

impl Programmed {
    /// The interface a step programmed, when it is one interface's.
    const fn interface(self) -> Option<VifRole> {
        match self {
            Self::Pairwise(role, ..)
            | Self::Group(role, ..)
            | Self::Agreement(role, ..)
            | Self::Receive(role, ..) => Some(role),
            Self::Tsf(_) => Some(VifRole::AccessPoint),
            Self::Channel(_)
            | Self::Rf(_)
            | Self::Interrupts(_)
            | Self::Queues(_)
            | Self::Walker(_)
            | Self::MacRuntime(_)
            | Self::Gate(_)
            | Self::He
            | Self::SoundingReport
            | Self::Power
            | Self::BlockReset => None,
        }
    }
}

/// The model's counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    /// The port's calls.
    pub calls: u32,
    /// The ring's services.
    pub services: u32,
    /// The rounds opened.
    pub rounds: u32,
    /// The rounds closed.
    pub closes: u32,
    /// The headers decoded.
    pub decodes: u32,
    /// The units neither a data, a management nor a control frame: given
    /// back to the ring at their staging.
    pub dropped: u32,
    /// The writes (an installation or a removal) of a key's place while a chain sealed by it was
    /// on the air: what the port's barrier held before the engine's order did. A test asserts
    /// none.
    pub keys_under_air: u32,
    /// The sealed chains that named a place without a key. A test asserts none.
    pub sealed_by_nothing: u32,
    /// The frames laid with a seal that the Protected bit of their header does not say
    /// (IEEE Std 802.11-2024, 9.2.4.1.9). A test asserts none.
    pub unlike_seals: u32,
    /// The sealed frames that went under a packet number which another frame had under the same
    /// installation of a key (IEEE Std 802.11-2024, 12.5.2.3). A frame that goes again is the
    /// same one. A test asserts none.
    pub numbers_twice: u32,
    /// The changes of an interface's protection while it had a key, or a sealed frame laid. A test
    /// asserts none.
    pub protections_changed_under_a_key: u32,
    /// The shut gate used (a retune begun, or an opening) while the modelled
    /// gate was open: a closing that shut the place before what was on the
    /// air ended. A test asserts none.
    pub gates_used_open: u32,
    /// The stops of a TSF that did not run: whoever asked held a right that was not true. A test
    /// asserts none.
    pub tsf_stopped_twice: u32,
    /// The gate's closings begun.
    pub closings: u32,
}

impl Counts {
    /// Whether every sealed chain went under a key that lay in the place it named and stayed
    /// there until the chain's end, every frame was laid with the seal its header says, no
    /// packet number of a key went with two frames, and no interface's protection changed under
    /// a key. A search holds it at every step.
    pub const fn sealed_well(&self) -> bool {
        self.keys_under_air == 0
            && self.sealed_by_nothing == 0
            && self.unlike_seals == 0
            && self.numbers_twice == 0
            && self.protections_changed_under_a_key == 0
    }
}

/// A part of the modelled hardware that is on or off, or one of the
/// model's own levers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    /// The interrupts are unmasked.
    Interrupts,
    /// The queues are enabled.
    Queues,
    /// The receive walker runs.
    Walker,
    /// The MAC's runtime runs.
    MacRuntime,
    /// The gate is open.
    Gate,
    /// The port needs a stop.
    NeedsStop,
    /// The lever: the MAC does not go idle before its reset.
    Busy,
    /// The lever: the channel of the next move is not tuned.
    Detuned,
    /// The lever: a start, a move and a stop answer "not yet".
    LifeHeld,
}

/// The parts that are on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Parts(u16);

impl Parts {
    const LEVERS: u16 =
        Self::bit(Part::Busy) | Self::bit(Part::Detuned) | Self::bit(Part::LifeHeld);

    const fn bit(part: Part) -> u16 {
        1 << part as u16
    }

    /// Whether `part` is on.
    pub const fn has(self, part: Part) -> bool {
        self.0 & Self::bit(part) != 0
    }

    const fn on(&mut self, part: Part) {
        self.0 |= Self::bit(part);
    }

    const fn off(&mut self, part: Part) {
        self.0 &= !Self::bit(part);
    }

    /// The hardware's parts, without the model's levers.
    const fn held(self) -> Self {
        Self(self.0 & !Self::LEVERS)
    }
}

/// What the modelled hardware holds that a stop must take down: compared
/// before a start and after its stop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HardwareState {
    /// The parts of the hardware that are on.
    pub parts: Parts,
    /// What the hardware holds of the station.
    pub station: InterfaceState,
    /// What the hardware holds of the access point.
    pub access_point: InterfaceState,
    /// A frame is on the air.
    pub on_air: bool,
    /// Units the network holds.
    pub lent: usize,
    /// The values written since the start.
    pub values: Values,
}

/// The values the hardware holds ([`ValueCommand`]): each the last written
/// since the start, or none, as before it. The stop's reset takes them
/// back.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Values {
    /// The station's HE state.
    pub he: Option<StationHe>,
    /// How its reports of a sounding go.
    pub report: Option<SoundingReport>,
    /// What the station's network lets it send at.
    pub power: oer_protocols_ieee80211_wire::network_power::NetworkPower,
}

/// A pairwise key as the hardware holds it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct HeldPairwise {
    /// Whose key it is.
    pub peer: IndividualAddress,
    /// Its octets, a test's.
    pub key: [u8; 16],
}

/// A group key as the hardware holds it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct HeldGroup {
    /// The Key ID it is under.
    pub key_id: GroupKeyId,
    /// Its octets, a test's.
    pub key: [u8; 16],
}

impl core::fmt::Debug for HeldPairwise {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("HeldPairwise").field(&self.peer).finish()
    }
}

impl core::fmt::Debug for HeldGroup {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("HeldGroup").field(&self.key_id).finish()
    }
}

/// A receive agreement as the hardware holds it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct HeldAgreement {
    /// Whose frames it acknowledges.
    pub peer: IndividualAddress,
    /// Of which TID.
    pub tid: Tid,
    /// The number its window begins at.
    pub start: SequenceNumber,
    /// The window's length.
    pub window: BlockAckWindow,
}

impl core::fmt::Debug for HeldAgreement {
    // The number that it began with is history to a search.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("HeldAgreement")
            .field(&self.peer)
            .field(&self.tid)
            .field(&self.window)
            .finish()
    }
}

/// A receive rule as the hardware and its port hold it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldRule {
    /// The interface's own address.
    pub address: IndividualAddress,
    /// The BSS it is in, when it is in one.
    pub bss: Option<NamedBss>,
    /// What it receives.
    pub filter: ReceiveFilter,
    /// What is done with its protected frames.
    pub protection: InterfaceProtection,
}

impl HeldRule {
    /// `rule` of the interface at `address`, with `protection`.
    fn of<I: InterfaceRole>(
        address: IndividualAddress,
        rule: &I::Receive<ModelCaps>,
        protection: InterfaceProtection,
    ) -> Self {
        let (bss, filter) = match I::receives(rule) {
            Receives::Station(StationReceive::OtherBssManagement) => {
                (None, ReceiveRule::OtherBssManagement.set())
            }
            Receives::Station(StationReceive::Bss { network, filter }) => {
                (Some(network), filter.get())
            }
            Receives::AccessPoint(rule) => (NamedBss::alone(address), rule.filter.get()),
        };
        Self {
            address,
            bss,
            filter,
            protection,
        }
    }

    /// Whether it admits a frame of `head`.
    fn admits(&self, head: &RxHead) -> bool {
        let by = ReceiveRule::admitting(head, self.address.get(), self.bss.as_ref());
        !self.filter.intersection(by).is_empty()
    }
}

/// What the hardware holds of one interface: what its take-down clears.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InterfaceState {
    /// The pairwise key places, by their index.
    pub pairwise: Vec<Option<HeldPairwise>>,
    /// The receive rule set.
    pub receive: Option<HeldRule>,
    /// The group keys installed.
    pub groups: [Option<HeldGroup>; MODEL_GROUPS],
    /// The agreements running.
    pub agreements: [Option<HeldAgreement>; MODEL_AGREEMENTS],
    /// What the MAC does with its protected frames: of the rule's setting, and past the rule's end
    /// until the last key goes.
    pub protection: InterfaceProtection,
    /// The zero of the access point's TSF, while it runs.
    pub tsf: Option<Instant>,
}

impl InterfaceState {
    /// The state of an interface of `pairwise` places that holds nothing.
    fn empty(pairwise: usize) -> Self {
        Self {
            pairwise: alloc::vec![None; pairwise],
            receive: None,
            groups: [None; MODEL_GROUPS],
            agreements: [None; MODEL_AGREEMENTS],
            protection: InterfaceProtection::Open,
            tsf: None,
        }
    }

    /// Whether a key of it is installed.
    fn keyed(&self) -> bool {
        self.pairwise.iter().any(Option::is_some) || self.groups.iter().any(Option::is_some)
    }

    /// Its protection ends with the last of its rule and its keys.
    fn ends_protection(&mut self) {
        if self.receive.is_none() && !self.keyed() {
            self.protection = InterfaceProtection::Open;
        }
    }
}

/// The radio's phase, as the MAC is in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Stopped,
    Starting,
    Running,
    Retuning,
    RetuneFailed,
    Closing,
    Asleep,
    Waking,
    Stopping,
}

/// What the model writes in a transmit buffer before it lends it: the
/// octets a frame did not write are never sent.
const LEFT_OCTET: u8 = 0xa5;

/// A frame laid in one of the model's buffers.
#[derive(Clone, Debug)]
struct Laid<R> {
    /// The engine's record, carried.
    record: R,
    /// The MPDU as the engine wrote it, and as a settlement rewrote it.
    mpdu: Vec<u8>,
    /// The interface it was laid for.
    role: VifRole,
    seal: Seal,
}

/// Where a received MPDU lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lies {
    /// In one buffer of the ring's.
    InABuffer,
    /// Over several, so that the port joins them in one of its [`MODEL_JOINED`] places.
    Joined,
}

/// A received MPDU as the ring holds it.
struct Landed {
    bytes: Vec<u8>,
    meta: RxMeta,
    lies: Lies,
    /// The installation of the key it was verified under; `None` for one that no key
    /// of the model verified, whose metadata says what the test gave.
    under: Option<Stamp>,
}

/// One of the model's buffers, lent.
#[must_use = "a buffer that is let go is lost to its port until the installation's \
              retirement, which waits for it and never ends"]
#[derive(Debug)]
pub struct ModelRoom {
    /// Which lending it is of.
    serial: u32,
    octets: Vec<u8>,
    front: FrontLength,
}

impl FrameRoom for ModelRoom {
    fn front(&self) -> BeforePayload {
        self.front.length()
    }

    fn octets(&mut self) -> &mut [u8] {
        &mut self.octets
    }
}

/// The unit's octets become the room's, and the room's old ones the unit's; none is copied.
impl Exchange<ModelLent> for ModelRoom {
    fn exchange(&mut self, held: &mut ModelLent, payload: UnitOffset) -> Result<(), Elsewhere> {
        if payload.get() != self.front.get() {
            return Err(Elsewhere);
        }
        core::mem::swap(&mut self.octets, &mut held.octets);
        // The ring's units are as long as their frames, a buffer is a whole one.
        self.octets.resize(MODEL_TX_BYTES, LEFT_OCTET);
        Ok(())
    }
}

/// One of the model's buffers, lent for no queue.
#[must_use = "a buffer that is let go is lost to its port"]
#[derive(Debug)]
pub struct ModelBlock(ModelRoom);

impl ModelBlock {
    /// A block that its holder had before any port of these: a port counts it once it is told of it
    /// ([`ModelPort::behind`]).
    pub fn of_nobody() -> Self {
        Self(ModelRoom {
            serial: u32::MAX,
            octets: alloc::vec![LEFT_OCTET; MODEL_TX_BYTES],
            front: FrontLength::ETHERNET,
        })
    }
}

impl FrameRoom for ModelBlock {
    /// It is encoded whole, from its first octet.
    fn front(&self) -> BeforePayload {
        Length::ZERO
    }

    fn octets(&mut self) -> &mut [u8] {
        self.0.octets()
    }
}

/// What a buffer is lent for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LentFor<Q> {
    /// This queue's next frame.
    Queue(Q),
    /// Nobody any more.
    Nobody,
    /// A frame that somebody encodes whole.
    Block,
}

impl<W: Copy> LentFor<W> {
    /// The same, by the engine's name of the queue.
    fn named<Q>(self) -> LentFor<Q>
    where
        W: Into<Q>,
    {
        match self {
            Self::Queue(queue) => LentFor::Queue(queue.into()),
            Self::Nobody => LentFor::Nobody,
            Self::Block => LentFor::Block,
        }
    }
}

/// The buffers lent, each with its lending's serial.
struct Lent<Q> {
    out: Vec<(u32, LentFor<Q>)>,
    next: u32,
    /// The blocks of the installations before that their holders have yet.
    earlier: usize,
}

impl<Q> Lent<Q> {
    /// `room` came back: the queue it was for; `None` for nobody's, an earlier port's
    /// among them.
    fn back(&mut self, room: &ModelRoom) -> Option<Q> {
        let Some(at) = self.out.iter().position(|(of, _)| *of == room.serial) else {
            self.earlier = self.earlier.saturating_sub(1);
            return None;
        };
        match self.out.remove(at).1 {
            LentFor::Queue(queue) => Some(queue),
            LentFor::Nobody | LentFor::Block => None,
        }
    }

    /// A buffer lent for `of`, whose frame has `front`.
    fn lend(&mut self, of: LentFor<Q>, front: FrontLength) -> ModelRoom {
        let serial = self.next;
        self.next = serial.wrapping_add(1);
        self.out.push((serial, of));
        ModelRoom {
            serial,
            // The buffer as the last frame left it: the model's own octet.
            octets: alloc::vec![LEFT_OCTET; MODEL_TX_BYTES],
            front,
        }
    }
}

/// The lists of the logical queues that ever had a frame.
struct Lists<Q, R>(Vec<(Q, VecDeque<Laid<R>>)>);

impl<Q: TxQueue, R> Lists<Q, R> {
    /// The frames of `queue`, in their order.
    fn of(&self, queue: Q) -> impl Iterator<Item = &Laid<R>> {
        self.0
            .iter()
            .filter(move |(of, _)| *of == queue)
            .flat_map(|(_, list)| list)
    }

    /// The frames of every queue of `category`, a queue after another.
    fn of_category(&self, category: WmmAccessCategory) -> impl Iterator<Item = &Laid<R>> {
        self.0
            .iter()
            .filter(move |(of, _)| of.contender() == TxContender::Category(category))
            .flat_map(|(_, list)| list)
    }

    /// The list of `queue`; none while it never had a frame.
    fn list(&mut self, queue: Q) -> Option<&mut VecDeque<Laid<R>>> {
        let found = self.0.iter_mut().find(|(of, _)| *of == queue);
        found.map(|(_, list)| list)
    }

    /// `frame` at the end of `queue`'s list.
    fn push(&mut self, queue: Q, frame: Laid<R>) {
        match self.list(queue) {
            Some(list) => list.push_back(frame),
            None => self.0.push((queue, VecDeque::from([frame]))),
        }
    }
}

/// Where a chain is: on the air with its publication, or ended with what
/// the hardware observed of it.
#[derive(Clone, Copy)]
enum ChainIs {
    OnAir(WentAs),
    Ended(Sent<ModelResponse, ModelResponse, ()>),
}

/// A chain on one of the model's hardware queues: the first `count`
/// frames of its logical queue's list.
#[derive(Clone, Copy)]
struct Chain<Q> {
    /// The queue whose list it went from.
    from: Q,
    /// The hardware queue it went on.
    on: TxContender,
    count: ChainLength,
    /// The key that sealed it.
    sealed: Option<SealedUnder>,
    is: ChainIs,
    /// It settled already: the fault gives it twice.
    again: bool,
}

/// A chain as a publication linked it: the frames of `from` behind the first `behind` of it.
#[derive(Clone)]
struct Linked<Q> {
    from: Q,
    behind: usize,
    count: ChainLength,
    went: WentAs,
    color: Option<BssColor>,
    protection: Protection,
    /// The interface and the key of a sealed one.
    key: Option<(VifRole, ChainKey)>,
    /// Its frames as they were linked.
    frames: Vec<Vec<u8>>,
}

/// A fault of the modelled hardware a test switches on, to show a case of
/// the suite fails on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// Every chain goes on the best effort queue whatever the category it
    /// was published from: a second chain on a busy queue.
    ChainsOnBestEffort,
    /// A stop leaves the chains on the air: a chain's end comes after the
    /// stop.
    StopLeavesChains,
    /// A settlement puts a kept frame at its list's tail: the category's
    /// order breaks.
    KeptGoesLast,
    /// A disowned buffer is still its queue's.
    DisownForgotten,
    /// The port says of every unit that the key it was verified under is present.
    EveryKeyPresent,
    /// A settlement's rewrite of a kept frame is lost: the frame goes again
    /// as it was laid.
    RewriteLost,
    /// A rewrite of what waits misses the last frame, which stays as it was laid, its record too.
    RewriteMissesTheLast,
    /// A settlement's write into a kept frame's record is lost: the frame
    /// rests with the record it was laid with.
    RecordUnwritten,
    /// A pairwise key's removal clears every other pairwise key place, of
    /// each interface: one interface's take-down takes another's keys.
    RemovalClearsOtherKeys,
    /// A receive rule's end leaves the rule and its
    /// address set: a taken-down interface still receives.
    EndLeavesReceive,
    /// The access point's TSF runs on past its stop.
    TsfRunsOn,
    /// An agreement's end clears every agreement of the other interface:
    /// the table they share loses another interface's entries.
    EndClearsOtherAgreements,
    /// A settlement finds the queue did not let its ended chain go: the
    /// port raises its anomaly and keeps the queue busy, it gives nothing.
    DetachStuck,
    /// A stop leaves the values (EDCA, the BSS color, HE) as the run wrote
    /// them: the next run starts from the last one's.
    StopLeavesValues,
    /// A fact is said once: a poll takes it.
    FactsOnce,
    /// The port wakes nobody.
    WakesNobody,
    /// A loan that comes home wakes nobody, whoever waits for it.
    LoansWakeNobody,
    /// What the port waits for by the clock never comes, and its instant stays named.
    DeadlineStays,
    /// The place that saw an anomaly goes on saying what it holds and does not give.
    SeerSpeaks,
    /// A second anomaly makes the place that saw the first speak again.
    SecondForgetsTheFirst,
    /// A round over a ring that gives nothing asks for another.
    RoundAsksForNothing,
    /// The indication stands to the stop's end, and not to its asking.
    IndicationToTheEnd,
    /// A stop answers "not yet" for good.
    StopNeverEnds,
    /// A start that failed leaves the indication that rose in it.
    FailedStartKeepsIndication,
    /// A pairwise key is written without its octets.
    KeyUnwritten,
    /// An agreement is written of TID 0 whatever it was given.
    TidUnwritten,
    /// A rule is set without the protection given with it.
    SettingDropsProtection,
    /// A change of the receive rule writes the protection alone.
    ChangeUnwritten,
    /// A round is handed what no rule admits.
    HandsTheUnasked,
    /// The ring holds more units than the port says.
    RingHoldsMore,
    /// A stop leaves the ring's units for the next run.
    StopKeepsTheRing,
    /// A start that failed leaves what it programmed.
    FailedStartKeepsParts,
    /// A stop that begins from anywhere but a running radio takes nothing down.
    StopTakesARunAlone,
    /// A closing gate answers "not yet" for good.
    ClosingNeverEnds,
    /// A closing gate shuts while a chain is on the air.
    GateShutsOverAir,
    /// A closing gate waits for a chain that waits for the medium.
    ClosingLeavesTheWaiting,
    /// A closing ends and leaves the port's own gate open.
    GateStaysOpen,
    /// A stop leaves what the hardware holds of each interface.
    StopLeavesInterfaces,
    /// A unit that is lent leaves its place to the ring's next one.
    LendFreesPlace,
    /// A unit whose owner was dropped keeps its place past the stop.
    DroppedKeepsPlace,
    /// A round frees the place of a unit whose owner was dropped.
    DroppedFreesPlace,
    /// A joined unit is staged with each of its few places taken.
    JoinedPastItsPlaces,
    /// What is behind a joined unit that has no place goes before it.
    JoinedIsPassed,
    /// The last joined unit's place is lent as any other.
    LastIsLent,
    /// A round does not say that the ring stands for a joined unit.
    StandsUnsaid,
    /// A buffer that is lent is not waited for at the memory's return.
    LentForgotten,
    /// One that is a block is waited for too.
    BlockWaitedFor,
    /// The port says of a protected unit that it did not open that its key verified it.
    SealedIsVerified,
    /// A service of the ring stops one place early.
    ServiceOneShort,
    /// A frame that is no frame keeps the place it would have been staged into.
    DropKeepsPlace,
    /// A round hands the octets of the place beside the unit's.
    NeighboursOctets,
    /// The ring gives its newest unit first.
    RingBackwards,
    /// A service writes over the octets of a unit that is taken.
    TakenPlaceWritten,
    /// A frame that leaves at its settlement keeps its buffer.
    SettledKeepsBuffer,
    /// A buffer that comes back unused stays lent.
    UnusedKeepsBuffer,
    /// A withdrawal takes the newest of those that wait.
    NewestWithdrawn,
    /// A publication asks on behind the first frame that does not join.
    AsksPastTheFirstNo,
    /// A chain settles twice.
    SettlesTwice,
    /// An ended chain goes from its queue and is told to nobody.
    SettlementLost,
    /// Each chain out tells what went of the publication that was the last.
    LastPlanForAll,
    /// A rewrite lends the frames of the chain that is out.
    RewriteLendsTheChain,
    /// A queue's read counts the chain out of any other.
    AnyChainCounts,
    /// An aggregate that nothing answered comes back with a BlockAck.
    ReportsTheUnanswered,
    /// A block counts among the rooms that are out.
    BlockIsARoom,
    /// A frame of another seal than the head's is asked whether it joins.
    JoinsAnySeal,
    /// Every sealed chain goes under the first pairwise key's place, whatever key it is told.
    ChainUnderTheFirstKey,
    /// A rewrite lends a copy of each frame's record.
    RewriteLendsARecordsCopy,
    /// The BlockAck that a single asked for comes back as an ACK.
    BlockAckAsAck,
    /// A frame that solicits nothing ends as one that nobody answered.
    UnsolicitedTimesOut,
}

/// What an arena's publication put on the air.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Went {
    /// One MPDU.
    #[default]
    Single,
    /// An A-MPDU.
    Aggregate,
}

/// What a stop does with the hardware.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Left {
    /// It takes it down.
    TakenDown,
    /// It leaves it: the fault's.
    AsItWas,
}

/// What the model hands of the frames that land.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Passes {
    /// Every one, whatever the rules are.
    Everything,
    /// Those that an interface's rule admits.
    WhatIsAsked,
}

/// A staging place: the unit staged into it last, or a vacant one, and who has
/// the place now.
#[derive(Debug)]
struct Place {
    staged: Staged<ModelMeta>,
    /// The memory of the place's one buffer, whoever owns it now.
    bytes: Vec<u8>,
    lies: Lies,
    is: PlaceIs,
}

/// Who has a staging place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PlaceIs {
    /// The port, for the ring's next unit.
    Free,
    /// The round.
    Staged,
    /// The engine, that took its unit and may lend it to the network.
    Taken,
    /// The engine, that took the last joined unit.
    TakenLast,
    /// The network, or the controller.
    Lent,
}

impl PlaceIs {
    /// Whether the engine took the unit and has it still.
    fn is_taken(self) -> bool {
        matches!(self, Self::Taken | Self::TakenLast)
    }
}

impl Place {
    fn holds(&self) -> bool {
        self.is != PlaceIs::Free
    }
}

/// Whoever polled the model last and is not woken yet.
#[derive(Clone, Default)]
struct Waits(Rc<Cell<Option<Waker>>>);

impl Waits {
    /// Whoever polls with `cx` waits.
    fn of(&self, cx: &Context<'_>) {
        self.0.set(Some(cx.waker().clone()));
    }

    /// Something came: whoever waits is woken.
    fn wake(&self) {
        if let Some(waker) = self.0.take() {
            waker.wake();
        }
    }
}

/// The owner of a taken unit's buffer: its drop brings the buffer home, and not its place.
#[derive(Debug)]
#[must_use = "a buffer that is let go is home"]
pub struct ModelHeld {
    buffer: Index<PORT_PLACES>,
    /// The buffers that are out.
    out: Rc<Cell<PlaceSet>>,
}

impl Drop for ModelHeld {
    fn drop(&mut self) {
        self.out.set(self.out.get().without(self.buffer));
    }
}

/// The metadata of a received MPDU: the model measures every frame's signal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelMeta(pub RxMeta);

impl RxMetadata for ModelMeta {
    fn common(&self) -> &RxMeta {
        &self.0
    }
}

impl SignalMetadata for ModelMeta {
    /// Every frame is heard as well as the next.
    fn link_metric(&self) -> LinkMetric {
        LinkMetric::new(Dbm::new(-40), Dbm::new(-95))
    }
}

/// A unit lent to the network: its drop returns it to the model's ring.
pub struct ModelLent {
    place: Index<PORT_PLACES>,
    /// Its octets, which nobody writes while it is lent.
    octets: Vec<u8>,
    _held: ModelHeld,
    returns: Rc<Cell<PlaceSet>>,
    waits: Waits,
}

impl core::fmt::Debug for ModelLent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ModelLent")
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

impl ModelLent {
    /// The unit's place.
    pub const fn place(&self) -> Index<PORT_PLACES> {
        self.place
    }
}

impl AsRef<[u8]> for ModelLent {
    fn as_ref(&self) -> &[u8] {
        &self.octets
    }
}

impl Drop for ModelLent {
    fn drop(&mut self) {
        self.returns.set(self.returns.get().with(self.place));
        self.waits.wake();
    }
}

/// The hardware queue of the beacon's chains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeaconQueue {
    /// One of its own.
    Apart,
    /// Voice's: a chain of either is a chain out of both.
    WithVoice,
}

/// What the model works out as it is asked for, where a port lends what it keeps.
struct Counted<T>(T);

impl<T> Deref for Counted<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// The model port of one installation of the layout `L`, staging received
/// units into `PLACES` places ([`MODEL_PLACES`] unless a search names
/// fewer), carrying the records `R` of an engine whose logical queues are
/// `Q`, in `BUFFERS` transmit buffers.
pub struct ModelPort<
    'id,
    L: Layout,
    const PLACES: usize = MODEL_PLACES,
    R = (),
    Q: TxQueue = WmmAccessCategory,
    const BUFFERS: usize = MODEL_TX_BUFFERS,
> {
    key: PortKey<'id>,
    phase: Phase,
    channel: SupportedChannel<ModelCaps>,
    start_failure: Option<StartFailure>,
    parts: Parts,
    /// What the hardware holds of the station.
    station: InterfaceState,
    /// What the hardware holds of the access point.
    access_point: InterfaceState,
    /// The values written since the start.
    values: Values,
    /// The anomalies seen in this run: the place that saw one gives nothing to the stop.
    seen: Vec<Anomaly>,
    /// The lever: what the port waits for by the clock, and what it sees then.
    due: Option<(Instant, Anomaly)>,
    /// What the last poll of the facts said, for the fault that says each once.
    said: Facts,
    /// The frames laid, a list a logical queue: a chain is its list's first
    /// frames.
    lists: Lists<Q, R>,
    /// The buffers lent.
    lent: Lent<Q::Lent>,
    /// The chains on the hardware queues, in the order they went.
    chains: Vec<Chain<Q>>,
    /// The chain that is ready behind the one on each hardware queue, where one is.
    ready: Vec<(TxContender, Linked<Q>)>,
    fault: Option<Fault>,
    /// The air of each queue.
    airs: ByContender<Air>,
    /// Where the beacon's chains go.
    beacons: BeaconQueue,
    /// The clock of the instants that the port is given.
    clock: Instant,
    ring: VecDeque<Landed>,
    /// The protected frame that runs, its key taken.
    running: Option<Landed>,
    places: [Place; PLACES],
    /// The most units one service of the ring stages.
    frontier: usize,
    /// Every joined unit is said to be the last ([`Self::keep_joined`]).
    keeps_joined: bool,
    /// What a round is handed of what the hardware passed.
    passes: Passes,
    /// What the stop under way does with the hardware.
    left: Left,
    /// The keys installed now, each by its installation.
    installed: Vec<Installation>,
    /// The packet numbers that went, each with its key's installation and the frame it went with.
    numbers: BTreeMap<(Stamp, [u8; 6]), Vec<u8>>,
    /// The last installation's stamp.
    stamp: Stamp,
    /// The traffic behind the ring: the MPDU that lands as one is taken,
    /// and how many more do.
    traffic: (Vec<u8>, usize),
    /// The buffers that are out: a taken unit's owner's, or the network's.
    out: Rc<Cell<PlaceSet>>,
    returns: Rc<Cell<PlaceSet>>,
    /// Whoever polled last.
    waits: Waits,
    /// Who waits for a loan that comes home.
    loans: Waits,
    /// What the next aggregate's BlockAck says.
    says: PeerSays,
    /// Every publication, in order.
    published: Vec<Publication>,
    record: Vec<Programmed>,
    counts: Counts,
    layout: core::marker::PhantomData<fn() -> L>,
}

/// The installation of a key, one of a run of them: what a received frame
/// was decrypted under. No hardware says it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Stamp(u32);

/// A key the model holds installed.
#[derive(Clone, Copy, Debug)]
struct Installation {
    role: VifRole,
    place: ChainKey,
    of: KeyOf,
    stamp: Stamp,
}

impl Installation {
    /// Whether it is the key at `place` of the interface of `role`.
    fn is(&self, role: VifRole, place: ChainKey) -> bool {
        (self.role, self.place) == (role, place)
    }
}

/// The packet number of the protected frame `mpdu` in the order of its header, and which frame it
/// is: its receiver, its Sequence Control and what lies behind the CCMP header, which a retry
/// repeats. `None` of one that is no frame, or too short for that header.
fn under_a_number(mpdu: &[u8]) -> Option<([u8; 6], Vec<u8>)> {
    let body = DecodedHeader::decode(mpdu)?.body();
    let ([first, second, _, _, third, fourth, fifth, sixth], plain) =
        body.split_first_chunk::<8>()?;
    let mut frame = mpdu.get(4..10)?.to_vec();
    frame.extend_from_slice(mpdu.get(22..24)?);
    frame.extend_from_slice(plain);
    Some(([*first, *second, *third, *fourth, *fifth, *sixth], frame))
}

/// What a key's frames are.
#[derive(Clone, Copy, Debug)]
enum KeyOf {
    /// The individually addressed ones of this peer.
    Pairwise(IndividualAddress),
    /// The group's of this key ID.
    Group(GroupKeyId),
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize>
    ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    /// This port behind `installations` others of the same memory: `blocks` of its buffers are with their holders,
    /// who had them before it.
    #[must_use]
    pub fn behind(mut self, installations: u16, blocks: usize) -> Self {
        // No buffer that this one lends is taken for an earlier one's.
        self.lent.next = u32::from(installations) << 16;
        self.lent.earlier = blocks;
        self
    }

    /// The model of one installation, from what its mint gave the port, on
    /// `channel` before its first start.
    pub fn new(key: PortKey<'id>, channel: SupportedChannel<ModelCaps>) -> Self {
        Self {
            key,
            phase: Phase::Stopped,
            channel,
            start_failure: None,
            parts: Parts(0),
            station: InterfaceState::empty(pairwise(L::COUNTS.station)),
            access_point: InterfaceState::empty(pairwise(L::COUNTS.access_point)),
            values: Values::default(),
            seen: Vec::new(),
            due: None,
            said: Facts::default(),
            lists: Lists(Vec::new()),
            lent: Lent {
                out: Vec::new(),
                next: 0,
                earlier: 0,
            },
            chains: Vec::new(),
            ready: Vec::new(),
            fault: None,
            airs: ByContender {
                categories: ByCategory::from_fn(|_| Air::Ack),
                beacon: Air::Ack,
            },
            beacons: BeaconQueue::Apart,
            clock: Instant::from_micros(0),
            ring: VecDeque::new(),
            running: None,
            places: core::array::from_fn(|_| Place {
                staged: Staged::vacant(ModelMeta(RxMeta::unavailable(channel.channel()))),
                bytes: Vec::new(),
                lies: Lies::InABuffer,
                is: PlaceIs::Free,
            }),
            frontier: PLACES,
            keeps_joined: false,
            passes: Passes::Everything,
            left: Left::TakenDown,
            installed: Vec::new(),
            numbers: BTreeMap::new(),
            stamp: Stamp(0),
            traffic: (Vec::new(), 0),
            returns: Rc::new(Cell::new(PlaceSet::EMPTY)),
            out: Rc::new(Cell::new(PlaceSet::EMPTY)),
            waits: Waits::default(),
            loans: Waits::default(),
            says: PeerSays::Received,
            published: Vec::new(),
            record: Vec::new(),
            counts: Counts::default(),
            layout: core::marker::PhantomData,
        }
    }

    fn call(&mut self) {
        self.counts.calls = self.counts.calls.saturating_add(1);
    }

    /// A call that writes a link or an interface: the data flows by the proof of a run, so none comes
    /// before a start is confirmed. One behind the stop's request finds what the stop took with it.
    ///
    /// # Panics
    ///
    /// The radio is stopped, or still starts: what is written there is lost in a port of a chip.
    #[track_caller]
    fn writes(&mut self) {
        self.call();
        assert!(
            !matches!(self.phase, Phase::Stopped | Phase::Starting),
            "a link or an interface is written of a radio that does not run: {:?}",
            self.phase,
        );
    }

    /// Whoever polls with `cx` waits for a loan, and the next that comes home wakes it.
    fn waits_for_a_loan(&self, cx: &Context<'_>) {
        if !self.has(Fault::LoansWakeNobody) {
            self.loans.of(cx);
        }
    }

    /// Whoever polls with `cx` is woken by what comes next.
    fn waits(&self, cx: &Context<'_>) {
        if !self.has(Fault::WakesNobody) {
            self.waits.of(cx);
        }
    }

    /// A shut gate is used, by a retune or an opening: counted while the
    /// modelled gate is open.
    const fn gate_used(&mut self) {
        if self.parts.has(Part::Gate) {
            self.counts.gates_used_open = self.counts.gates_used_open.saturating_add(1);
        }
    }

    fn program(&mut self, programmed: Programmed) {
        self.record.push(programmed);
    }

    /// Hand a round only what an interface's rule admits, as a port does. A test of the engine
    /// lands its frames past the rules.
    pub const fn narrow(&mut self) {
        self.passes = Passes::WhatIsAsked;
    }

    /// Stage at most `frontier` units a service of the ring, as a ring
    /// whose service is bounded.
    pub fn set_frontier(&mut self, frontier: usize) {
        self.frontier = frontier;
    }

    /// From now on every joined unit is the last of its kind, whatever others are out: none is for the
    /// network.
    pub fn keep_joined(&mut self) {
        self.keeps_joined = true;
    }

    /// From now on an MPDU of `bytes`, without the hardware's evidence,
    /// lands for each the port takes from its ring, `count` in all: a ring
    /// that does not empty.
    pub fn set_traffic(&mut self, bytes: &[u8], count: usize) {
        self.traffic = (bytes.to_vec(), count);
    }

    /// The MPDUs of the ring's traffic that did not land yet.
    pub const fn traffic_left(&self) -> usize {
        self.traffic.1
    }

    /// The places that hold a unit, in order.
    pub fn held_places(&self) -> Vec<Index<PORT_PLACES>> {
        Index::every()
            .zip(&self.places)
            .filter_map(|(index, place)| place.holds().then_some(index))
            .collect()
    }

    /// The received MPDUs the ring still holds.
    pub fn ring_len(&self) -> usize {
        self.ring.len()
    }

    /// The buffers of received units that are out: a taken unit's owner's, or the network's.
    pub fn buffers_out(&self) -> usize {
        self.out.get().len()
    }

    /// The staging places that hold a unit: staged, taken or lent.
    pub fn places_held(&self) -> usize {
        self.places.iter().filter(|place| place.holds()).count()
    }

    /// The bytes of the unit at `place`, as the port holds them.
    pub fn place_bytes(&self, place: Index<PORT_PLACES>) -> Option<&[u8]> {
        self.places
            .get(place.get())
            .filter(|place| place.holds())
            .map(|place| place.bytes.as_slice())
    }

    /// Land a received MPDU on the ring. One whose `meta` says that it was verified
    /// was so under the key of its address and key ID installed now, if there is one.
    pub fn land(&mut self, bytes: &[u8], meta: RxMeta) {
        self.land_as(bytes, meta, Lies::InABuffer);
    }

    /// Land `bytes` as they came over the air on `on`: a protected MPDU is verified when a key of its address
    /// and key ID is installed now, and proves nothing without one.
    ///
    /// A radio whose RF is closed hears nothing.
    pub fn hear(&mut self, bytes: &[u8], on: Channel) {
        if let Phase::Closing | Phase::Asleep | Phase::Waking = self.phase {
            return;
        }
        let mut meta = RxMeta::unavailable(on);
        if self.decrypts(bytes).is_some() {
            meta.crypto =
                RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified);
        }
        self.land(bytes, meta);
    }

    /// [`Self::land`], of an MPDU over several buffers, which the port joins and cannot lend.
    pub fn land_joined(&mut self, bytes: &[u8], meta: RxMeta) {
        self.land_as(bytes, meta, Lies::Joined);
    }

    fn land_as(&mut self, bytes: &[u8], meta: RxMeta, lies: Lies) {
        let verified = RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified);
        let under = (meta.crypto == verified)
            .then(|| self.decrypts(bytes))
            .flatten();
        self.lands(Landed {
            bytes: bytes.to_vec(),
            meta,
            lies,
            under,
        });
    }

    fn lands(&mut self, landed: Landed) {
        let holds = match self.has(Fault::RingHoldsMore) {
            true => MODEL_RING.saturating_mul(2),
            false => MODEL_RING,
        };
        if self.ring.len() < holds {
            self.ring.push_back(landed);
            self.waits.wake();
        }
    }

    /// What the port says of the key `landed` was verified under, now.
    fn crypto(&self, landed: &Landed) -> RxEvidence<RxCryptoStatus> {
        let gone = landed
            .under
            .is_some_and(|stamp| !self.installed.iter().any(|key| key.stamp == stamp));
        if gone && !self.has(Fault::EveryKeyPresent) {
            RxEvidence::HardwareObserved(RxCryptoStatus::VerifiedUnderAnEarlierKey)
        } else if self.has(Fault::SealedIsVerified) && landed.meta.crypto == RxEvidence::Unavailable
        {
            RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified)
        } else {
            landed.meta.crypto
        }
    }

    /// The protected data MPDU of `bytes` begins on the air: the hardware takes its key
    /// now, whatever is written while it runs, and it lands at
    /// [`Self::end_protected`]. It is decrypted when a key of its address and key ID is
    /// installed now, and stamped with that key's installation; else it lands without
    /// evidence. The engine is told nothing of the stamp but whether that installation
    /// is still there, as no hardware tells more.
    ///
    /// SOURCE: `HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223`, of the ESP32-S31.
    pub fn begin_protected(&mut self, bytes: &[u8], meta: RxMeta) -> Option<Stamp> {
        let under = self.decrypts(bytes);
        let crypto = match under {
            Some(_) => RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified),
            None => RxEvidence::Unavailable,
        };
        self.running = Some(Landed {
            bytes: bytes.to_vec(),
            meta: RxMeta { crypto, ..meta },
            lies: Lies::InABuffer,
            under,
        });
        under
    }

    /// The frame that runs ends, if one does: it lands.
    pub fn end_protected(&mut self) {
        if let Some(landed) = self.running.take() {
            self.lands(landed);
        }
    }

    /// The last installation of a key.
    pub const fn last_installed(&self) -> Stamp {
        self.stamp
    }

    /// The installation of the pairwise key installed now.
    pub fn pairwise_installed(&self) -> Option<Stamp> {
        self.installed
            .iter()
            .find(|key| matches!(key.of, KeyOf::Pairwise(_)))
            .map(|key| key.stamp)
    }

    fn decrypts(&self, bytes: &[u8]) -> Option<Stamp> {
        let header = DecodedHeader::decode(bytes)?;
        if !header.control().protected() {
            return None;
        }
        let ccmp = CcmpHeader::parse(*header.body().first_chunk()?).ok()?;
        let individual = IndividualAddress::new(header.receiver()).is_some();
        self.installed
            .iter()
            .find(|key| match key.of {
                KeyOf::Pairwise(peer) => {
                    individual
                        && ccmp.key_id() == CcmpKeyId::PAIRWISE
                        && header.transmitter() == peer.get()
                }
                KeyOf::Group(key_id) => !individual && ccmp.key_id() == key_id.key_id(),
            })
            .map(|key| key.stamp)
    }

    fn stamp_key(&mut self, role: VifRole, place: ChainKey, of: KeyOf) {
        self.stamp = Stamp(self.stamp.0.saturating_add(1));
        self.installed.push(Installation {
            role,
            place,
            of,
            stamp: self.stamp,
        });
    }

    fn unstamp_key(&mut self, role: VifRole, place: ChainKey) {
        self.installed.retain(|key| !key.is(role, place));
    }

    /// Set the air of a queue for its next frames; a chain goes on its
    /// queue's air.
    pub fn set_air(
        &mut self,
        category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory,
        air: Air,
    ) {
        self.set_air_of(TxContender::Category(category), air);
    }

    /// The same of `contender`'s queue.
    pub fn set_air_of(&mut self, contender: TxContender, air: Air) {
        let on = self.hardware(contender);
        *self.airs.at_mut(on) = air;
        if !air.holds() && self.chains.iter().any(|chain| chain.on == on) {
            self.waits.wake();
        }
    }

    /// Make the next start fail with `failure`.
    pub const fn fail_start(&mut self, failure: StartFailure) {
        self.start_failure = Some(failure);
    }

    /// What of a move, a close or a waking fails now, if anything does: the MAC, which goes quiet before anything else is
    /// touched, or `behind` it, what the move is for.
    fn unmoved(&mut self, behind: RetuneCause) -> Option<RetuneCause> {
        let busy = self.parts.has(Part::Busy).then_some(RetuneCause::Mac);
        let detuned = self.parts.has(Part::Detuned).then_some(behind);
        let cause = busy.or(detuned)?;
        self.parts.off(Part::Detuned);
        // The radio does not run; its stop takes it down.
        self.phase = Phase::RetuneFailed;
        Some(cause)
    }

    /// Make the next retune fail, or the next close or waking: its channel is not tuned, or RF does not turn.
    pub const fn fail_retune(&mut self) {
        self.parts.on(Part::Detuned);
    }

    /// The MAC does not go idle: a move over it fails, and a stop, which waits for no idle MAC,
    /// ends in its reset as any other.
    pub const fn hold_busy(&mut self) {
        self.parts.on(Part::Busy);
    }

    /// The hardware sees `anomaly`: the port needs a stop.
    ///
    /// While a stop is under way it is the answer already, and a stopped radio sees nothing.
    pub fn raise(&mut self, anomaly: Anomaly) {
        if self.phase == Phase::Stopped {
            return;
        }
        if self.has(Fault::SecondForgetsTheFirst) {
            self.seen.clear();
        }
        if !self.seen.contains(&anomaly) {
            self.seen.push(anomaly);
        }
        if self.phase != Phase::Stopping {
            self.parts.on(Part::NeedsStop);
            self.waits.wake();
        }
    }

    /// The port waits by the clock: at `at` it sees `anomaly`.
    pub const fn raise_at(&mut self, at: Instant, anomaly: Anomaly) {
        self.due = Some((at, anomaly));
    }

    /// A start, a move and a stop answer "not yet" until [`Self::release_life`].
    pub const fn hold_life(&mut self) {
        self.parts.on(Part::LifeHeld);
    }

    /// What [`Self::hold_life`] held may go on: whoever polled it is woken.
    pub fn release_life(&mut self) {
        self.parts.off(Part::LifeHeld);
        self.waits.wake();
    }

    /// Let the next aggregate's BlockAck acknowledge only the frames of
    /// `frames`, by their positions.
    pub const fn acknowledge(&mut self, frames: FrameSet) {
        self.says = PeerSays::Of(frames);
    }

    /// Let the next aggregate's BlockAck be `report`, whatever was sent.
    pub const fn report(&mut self, report: BlockAckReport) {
        self.says = PeerSays::Report(report);
    }

    /// Every publication, in order.
    pub fn published(&self) -> &[Publication] {
        &self.published
    }

    /// The same, for a test that takes out what it has read.
    pub fn published_mut(&mut self) -> &mut Vec<Publication> {
        &mut self.published
    }

    /// What the model was asked to program since the last start.
    pub fn record(&self) -> &[Programmed] {
        &self.record
    }

    /// The model's counts.
    pub const fn counts(&self) -> Counts {
        self.counts
    }

    /// What the model was asked to program for the interface `I` since
    /// the last start, in order.
    pub fn interface_record<I: InterfaceRole>(&self) -> Vec<Programmed> {
        self.record
            .iter()
            .filter(|programmed| programmed.interface() == Some(I::ROLE))
            .copied()
            .collect()
    }

    /// What the modelled hardware holds of the interface `I`.
    pub fn interface_state<I: InterfaceRole>(&self) -> InterfaceState {
        match I::ROLE {
            VifRole::Station => self.station.clone(),
            VifRole::AccessPoint => self.access_point.clone(),
        }
    }

    /// What the modelled hardware holds.
    pub fn state(&self) -> HardwareState {
        HardwareState {
            parts: self.parts.held(),
            station: self.station.clone(),
            access_point: self.access_point.clone(),
            on_air: self.on_air(),
            lent: self
                .places
                .iter()
                .filter(|place| place.is == PlaceIs::Lent)
                .count(),
            values: self.values,
        }
    }

    /// The modelled hardware's whole state, for a search that merges equal
    /// states: its phase, parts, slots, chains, queues' airs and
    /// levers. Its records and counts are history, not state,
    /// and are left out.
    pub fn state_key(&self) -> alloc::string::String
    where
        R: core::fmt::Debug,
        Q: core::fmt::Debug,
    {
        // A list with no frame is as one never made, and the order they were
        // made in is history.
        let mut lists: Vec<_> = self
            .lists
            .0
            .iter()
            .filter(|(_, list)| !list.is_empty())
            .map(|list| alloc::format!("{list:?}"))
            .collect();
        lists.sort_unstable();
        alloc::format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.receive_key(),
            self.phase,
            self.parts,
            self.station,
            self.access_point,
            self.values,
            (&self.seen, self.due),
            lists,
            // Which lending is history.
            self.lent
                .out
                .iter()
                .map(|(_, of)| of.named::<Q>())
                .collect::<Vec<_>>(),
            self.chains
                .iter()
                .map(|chain| (
                    chain.from,
                    chain.on,
                    chain.count,
                    matches!(chain.is, ChainIs::OnAir(_))
                ))
                .collect::<Vec<_>>(),
            self.airs,
            self.says,
        )
    }

    /// The receive side's state: the ring's frames, each place's unit and
    /// whether it is lent, and the returns not yet taken.
    fn receive_key(&self) -> alloc::string::String {
        let places: Vec<Option<(&[u8], PlaceIs, Lies)>> = self
            .places
            .iter()
            .map(|place| {
                place
                    .holds()
                    .then_some((place.bytes.as_slice(), place.is, place.lies))
            })
            .collect();
        // Which installation is history; whether it is still there is not.
        let ring: Vec<_> = self
            .ring
            .iter()
            .chain(&self.running)
            .map(|landed| (landed.bytes.as_slice(), self.crypto(landed), landed.lies))
            .collect();
        alloc::format!(
            "{ring:?}|{}|{places:?}|{:?}",
            self.running.is_some(),
            self.returns.get()
        )
    }

    /// The records of the frames laid on `category`'s lists, each in its
    /// order.
    pub fn queued(&self, category: WmmAccessCategory) -> Vec<R>
    where
        R: Copy,
    {
        self.lists
            .of_category(category)
            .map(|frame| frame.record)
            .collect()
    }

    /// The MPDUs laid on `category`'s lists, as they are now, each in its
    /// order.
    pub fn mpdus(&self, category: WmmAccessCategory) -> Vec<Vec<u8>> {
        self.lists
            .of_category(category)
            .map(|frame| frame.mpdu.clone())
            .collect()
    }

    /// The frame `mpdu` of `I` lies at the tail of `queue`: the seal it was laid with is
    /// compared with its header.
    fn lies<I: InterfaceRole>(&mut self, queue: Q, mpdu: Vec<u8>, (seal, record): (Seal, R)) {
        let protected = mpdu.get(1).is_some_and(|control| control & 0x40 != 0);
        if protected != (seal != Seal::Open) {
            self.counts.unlike_seals = self.counts.unlike_seals.saturating_add(1);
        }
        let frame = Laid {
            record,
            mpdu,
            role: I::ROLE,
            seal,
        };
        self.lists.push(queue, frame);
    }

    /// The frames laid, on every list.
    fn laid(&self) -> usize {
        self.lists.0.iter().map(|(_, list)| list.len()).sum()
    }

    /// Whether a chain is on the air: published, its end not yet come.
    fn on_air(&self) -> bool {
        self.chains
            .iter()
            .any(|chain| matches!(chain.is, ChainIs::OnAir(_)))
    }

    /// The chains the hardware queue of `category` carries: one at most,
    /// but under a fault.
    pub fn chains_on(&self, category: WmmAccessCategory) -> usize {
        self.chains
            .iter()
            .filter(|chain| chain.on == TxContender::Category(category))
            .count()
    }

    /// Each chain on the air whose queue's air, as it is set now, answers
    /// ends, as the hardware's completion: an aggregate's BlockAck
    /// acknowledges what the lever names, once.
    fn answer(&mut self) {
        let fault = self.fault;
        for chain in &mut self.chains {
            let ChainIs::OnAir(ppdu) = chain.is else {
                continue;
            };
            let air = *self.airs.at(chain.on);
            if air.holds() {
                continue;
            }
            chain.is = ChainIs::Ended(match ppdu {
                Ppdu::Single(went) => {
                    let asked = self.lists.of(chain.from).next();
                    // The bits of the window from its start, as the lever names an aggregate's
                    // frames by their positions.
                    let report = asked
                        .filter(|_| matches!(went.single, Single::BlockAckReq(_)))
                        .and_then(|frame| parse_compressed_block_ack_request(&frame.mpdu))
                        .map(|request| {
                            let bits = match core::mem::take(&mut self.says) {
                                PeerSays::Received => u64::MAX,
                                PeerSays::Of(frames) => frames.bits(),
                                PeerSays::Report(report) => return report,
                            };
                            BlockAckReport::new(request.starting_sequence, bits)
                        });
                    let report = report.filter(|_| fault != Some(Fault::BlockAckAsAck));
                    let told = match (fault, went.single.response()) {
                        (Some(Fault::BlockAckAsAck), TxResponse::BlockAck) => TxResponse::Ack,
                        (Some(Fault::UnsolicitedTimesOut), TxResponse::None) => TxResponse::Ack,
                        (_, response) => response,
                    };
                    Sent::Single {
                        went,
                        outcome: single_end(told, air, report),
                    }
                }
                Ppdu::Aggregate(went) => {
                    let frames = self.lists.of(chain.from).take(chain.count.get());
                    let report = block_ack(
                        frames.map(|frame| frame.mpdu.as_slice()),
                        core::mem::take(&mut self.says),
                    );
                    let air = match (fault, air) {
                        (Some(Fault::ReportsTheUnanswered), Air::NoAck) => Air::Ack,
                        (_, air) => air,
                    };
                    Sent::Aggregate {
                        went,
                        outcome: aggregate_end(air, report),
                    }
                }
            });
        }
    }

    /// Each chain that waits for the medium ends unsent.
    fn take_back_the_waiting(&mut self) {
        for chain in &mut self.chains {
            if let ChainIs::OnAir(ppdu) = chain.is
                && *self.airs.at(chain.on) == Air::Waits
            {
                chain.is = ChainIs::Ended(match ppdu {
                    Ppdu::Single(went) => Sent::Single {
                        went,
                        outcome: TxOutcome::Withdrawn,
                    },
                    Ppdu::Aggregate(went) => Sent::Aggregate {
                        went,
                        outcome: TxOutcome::Withdrawn,
                    },
                });
                self.waits.wake();
            }
        }
    }

    /// Switch `fault` on: the model misbehaves so from now on.
    pub const fn fault(&mut self, fault: Fault) {
        self.fault = Some(fault);
    }

    /// Whether `fault` is switched on.
    const fn has(&self, fault: Fault) -> bool {
        match self.fault {
            Some(on) => on as u8 == fault as u8,
            None => false,
        }
    }

    /// The start's programming, in order.
    fn program_start(&mut self) {
        self.parts.on(Part::Interrupts);
        self.program(Programmed::Interrupts(Switched::On));
        self.parts.on(Part::Queues);
        self.program(Programmed::Queues(Switched::On));
        self.parts.on(Part::Walker);
        self.program(Programmed::Walker(Switched::On));
        self.parts.on(Part::MacRuntime);
        self.program(Programmed::MacRuntime(Switched::On));
    }

    /// The stop's taking down, in the start's order reversed, to the reset of the MAC's block.
    fn take_down(&mut self) {
        self.parts.off(Part::MacRuntime);
        self.program(Programmed::MacRuntime(Switched::Off));
        self.parts.off(Part::Walker);
        self.program(Programmed::Walker(Switched::Off));
        self.parts.off(Part::Queues);
        self.program(Programmed::Queues(Switched::Off));
        self.parts.off(Part::Interrupts);
        self.program(Programmed::Interrupts(Switched::Off));
        self.program(Programmed::BlockReset);
        self.parts.off(Part::Busy);
        // The reset clears what the hardware holds of each interface (its
        // keys, agreements and receive rule) and shuts the gate: what the
        // contract's places write at rest.
        if !self.has(Fault::StopLeavesInterfaces) {
            self.station = InterfaceState::empty(pairwise(L::COUNTS.station));
            self.access_point = InterfaceState::empty(pairwise(L::COUNTS.access_point));
        }
        self.installed.clear();
        self.parts.off(Part::Gate);
        // Every start publishes a new ring: what lay in the old one, and the frame that ran,
        // no round is handed.
        if !self.has(Fault::StopKeepsTheRing) {
            self.ring.clear();
            self.running = None;
        }
        // The reset takes the values back to what they were before the
        // start.
        if !self.has(Fault::StopLeavesValues) {
            self.values = Values::default();
        }
    }

    /// End what is on the air, as a stop's reset does: each chain on the
    /// air ends aborted, its end not known, and every frame stays in its
    /// list for the engine to settle and withdraw. The fault leaves the
    /// chains on the air.
    fn abort_air(&mut self) {
        if self.has(Fault::StopLeavesChains) {
            return;
        }
        self.ready.clear();
        for chain in &mut self.chains {
            let ChainIs::OnAir(ppdu) = chain.is else {
                continue;
            };
            let aborted = TxOutcome::Indeterminate(IndeterminateCause::Aborted);
            chain.is = ChainIs::Ended(match ppdu {
                Ppdu::Single(went) => Sent::Single {
                    went,
                    outcome: aborted,
                },
                Ppdu::Aggregate(went) => Sent::Aggregate {
                    went,
                    outcome: TxOutcome::Indeterminate(IndeterminateCause::Aborted),
                },
            });
        }
    }

    /// It is `now` on the clock that the port reads: the last instant that it was given, unless it
    /// is set to a later one.
    pub fn set_clock(&mut self, now: Instant) {
        self.clock = self.clock.max(now);
    }

    /// The beacon's chains go on the hardware queue that `beacons` says, from now on.
    pub const fn set_beacons(&mut self, beacons: BeaconQueue) {
        self.beacons = beacons;
    }

    /// The chain out of `contender`'s hardware queue.
    fn out_of(&self, contender: TxContender) -> Option<&Chain<Q>> {
        let hardware = self.hardware(contender);
        self.chains
            .iter()
            .find(|chain| self.hardware(chain.from.contender()) == hardware)
    }

    /// The hardware queue of `contender`, by the name of one that has it.
    const fn hardware(&self, contender: TxContender) -> TxContender {
        match (contender, self.beacons) {
            (TxContender::Beacon, BeaconQueue::WithVoice) => {
                TxContender::Category(WmmAccessCategory::Voice)
            }
            (own, _) => own,
        }
    }

    /// The queue a chain goes on, published on `contender`'s: the fault puts
    /// every chain on best effort.
    const fn on(&self, contender: TxContender) -> TxContender {
        if self.has(Fault::ChainsOnBestEffort) {
            TxContender::Category(WmmAccessCategory::BestEffort)
        } else {
            self.hardware(contender)
        }
    }

    /// The places of `back` are free.
    fn free(&mut self, back: PlaceSet) {
        for at in Index::<PLACES>::every() {
            if back.has(at.widen()) {
                at.slot(&mut self.places).is = PlaceIs::Free;
            }
        }
    }

    /// The table's read of `place`, one that this port named: it made it of an
    /// index of its own places, so the remainder is the index itself.
    fn own(place: Index<PORT_PLACES>) -> Index<PLACES> {
        Index::residue(place.get())
    }

    /// Whether the ring stands for a joined unit that has no place.
    fn joined_stands(&self) -> bool {
        let joined = |place: &&Place| place.holds() && place.lies == Lies::Joined;
        self.ring
            .front()
            .is_some_and(|front| front.lies == Lies::Joined)
            && self.places.iter().filter(joined).count() >= MODEL_JOINED
            && !self.has(Fault::JoinedPastItsPlaces)
    }

    /// Whether a round would be handed a unit of the ring's.
    fn ring_gives(&self) -> bool {
        !self.ring.is_empty() && self.free_places() > 0 && !self.joined_stands()
    }

    /// The octets in the buffer of `place`.
    fn octets(&self, place: Index<PORT_PLACES>) -> &[u8] {
        let at = Self::own(place);
        let octets = match self.has(Fault::NeighboursOctets) {
            true => Index::<PLACES>::residue(at.get().wrapping_add(1)).entry(&self.places),
            false => at.entry(&self.places),
        };
        octets.bytes.as_slice()
    }

    /// Whether a rule asks for a frame of `head`, on a model that [narrows](Self::narrow).
    fn asked(&self, head: &RxHead) -> bool {
        let rules = [self.station.receive, self.access_point.receive];
        self.passes == Passes::Everything
            || self.has(Fault::HandsTheUnasked)
            || rules.iter().flatten().any(|rule| rule.admits(head))
    }

    /// The first free place.
    fn vacancy(&self) -> Option<Index<PLACES>> {
        Index::every().find(|at: &Index<PLACES>| !at.entry(&self.places).holds())
    }

    fn free_places(&self) -> usize {
        self.places.iter().filter(|place| !place.holds()).count()
    }
}
/// Whether `mpdu`, if it is QoS Data, tells its receiver what `ppdu` awaits of it: Normal Ack, which in
/// an aggregate asks for the BlockAck, or No Ack (IEEE Std 802.11-2024, 9.2.4.5.4).
fn says_what_is_awaited(mpdu: &[u8], ppdu: &WentAs) -> bool {
    let policy = match ppdu {
        Ppdu::Single(went) if matches!(went.single, Single::Unanswered(_)) => QosAckPolicy::NoAck,
        Ppdu::Single(_) | Ppdu::Aggregate(_) => QosAckPolicy::Normal,
    };
    MacHeader::decode(mpdu)
        .and_then(|header| header.qos())
        .is_none_or(|qos| qos.ack_policy() == policy.field())
}

/// The rate a publication goes at and the protection it goes behind: an
/// aggregate's, or a single's.
fn going(ppdu: &WentAs) -> (Went, PhyRate, Protection) {
    match ppdu {
        Ppdu::Single(went) => (Went::Single, went.single.rate(), went.protection),
        Ppdu::Aggregate(aggregate) => (Went::Aggregate, aggregate.rate, aggregate.protection),
    }
}

/// The model's evidence of a response: it came, and nothing of its signal was measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelResponse;

impl AckSnr for ModelResponse {
    fn snr_sample(&self) -> SnrSample {
        SnrSample::Unmeasured
    }
}

impl BlockAckSnr for ModelResponse {
    fn snr_sample(&self) -> SnrSample {
        SnrSample::Unmeasured
    }
}

/// One MPDU's end at `air`, which solicits `response`: one that solicits none went, whoever
/// received it. A BlockAckReq is answered by the BlockAck of `report`, and a frame that solicits
/// one and is none by nobody.
fn single_end(
    response: TxResponse,
    air: Air,
    report: Option<BlockAckReport>,
) -> SingleOutcome<ModelResponse, ()> {
    TxOutcome::Ended(match air {
        Air::Ack if response == TxResponse::BlockAck => match report {
            Some(report) => SingleEnd::Delivered(SingleResponse::BlockAck {
                report,
                ack: ModelResponse,
            }),
            None => SingleEnd::AckTimeout,
        },
        Air::Ack | Air::NoAck if response == TxResponse::None => {
            SingleEnd::Delivered(SingleResponse::Unsolicited)
        }
        Air::Ack => SingleEnd::Delivered(SingleResponse::Ack(ModelResponse)),
        Air::NoAck => SingleEnd::AckTimeout,
        Air::NoCts => SingleEnd::CtsTimeout,
        Air::Collides => SingleEnd::ContentionLimit,
        Air::Deny | Air::Hold | Air::Waits => SingleEnd::AirDenied(()),
        Air::RefusesKey => return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused),
        Air::TakenBack => return TxOutcome::Withdrawn,
    })
}

/// What the peer's next BlockAck says.
#[derive(Clone, Copy, Debug, Default)]
enum PeerSays {
    /// That it received all.
    #[default]
    Received,
    /// That it received the frames of these positions.
    Of(FrameSet),
    /// This, whatever it received.
    Report(BlockAckReport),
}

/// The BlockAck the peer answers the aggregate of the MPDUs `frames` with:
/// its window begins at the first one's sequence number, and the bit of each
/// frame that `says` names by its position, or of every one, is set. The
/// peer reads the numbers from the frames; one without the field it did not
/// receive.
fn block_ack<'f>(frames: impl Iterator<Item = &'f [u8]>, says: PeerSays) -> BlockAckReport {
    let named = match says {
        PeerSays::Received => None,
        PeerSays::Of(frames) => Some(frames),
        PeerSays::Report(report) => return report,
    };
    let mut numbers = frames
        .map(|mpdu| sequence_control(mpdu).map(SequenceNumber::from_sequence_control))
        .enumerate()
        .filter_map(|(position, number)| number.map(|number| (position, number)))
        .peekable();
    let start = numbers
        .peek()
        .map_or(SequenceNumber::ZERO, |&(_, first)| first);
    let bitmap = numbers
        .filter(|&(position, _)| {
            named.is_none_or(|frames| {
                Index::new(position).is_ok_and(|position| frames.contains(position))
            })
        })
        .filter_map(|(_, number)| 1_u64.checked_shl(u32::from(start.forward_distance(number))))
        .fold(0, |bitmap, bit| bitmap | bit);
    BlockAckReport::new(start, bitmap)
}

/// An aggregate's end at `air`, answered with `report` where the air
/// answers.
fn aggregate_end(air: Air, report: BlockAckReport) -> AggregateOutcome<ModelResponse, ()> {
    TxOutcome::Ended(match air {
        Air::Ack => AggregateEnd::Delivered {
            report,
            ack: ModelResponse,
        },
        Air::NoAck => AggregateEnd::AckTimeout,
        Air::NoCts => AggregateEnd::CtsTimeout,
        Air::Collides => AggregateEnd::ContentionLimit,
        Air::Deny | Air::Hold | Air::Waits => AggregateEnd::AirDenied(()),
        Air::RefusesKey => return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused),
        Air::TakenBack => return TxOutcome::Withdrawn,
    })
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> PortBase<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    type Caps = ModelCaps;

    type Layout = L;
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> RadioPort<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    type Channel = SupportedChannel<ModelCaps>;

    fn start(
        &mut self,
        stopped: Stopped<'id>,
        channel: Self::Channel,
        _now: Instant,
    ) -> Starting<'id> {
        self.call();
        self.record.clear();
        self.phase = Phase::Starting;
        self.channel = channel;
        self.program(Programmed::Channel(channel.channel()));
        self.program_start();
        self.key.start(stopped)
    }

    fn poll_start(
        &mut self,
        starting: Starting<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>> {
        self.call();
        if self.parts.has(Part::LifeHeld) {
            self.waits(cx);
            return Ok(StartPoll::Pending(starting));
        }
        if let Some(cause) = self.start_failure.take() {
            if !self.has(Fault::FailedStartKeepsParts) {
                self.take_down();
            }
            if !self.has(Fault::FailedStartKeepsIndication) {
                self.parts.off(Part::NeedsStop);
            }
            self.seen.clear();
            self.due = None;
            self.phase = Phase::Stopped;
            return Err(StartFailed {
                stopped: self.key.start_failed(starting),
                cause,
            });
        }
        self.phase = Phase::Running;
        Ok(StartPoll::Running(self.key.started(starting)))
    }

    fn retune(
        &mut self,
        running: Running<'id>,
        channel: Self::Channel,
        _now: Instant,
    ) -> Retuning<'id> {
        self.call();
        self.gate_used();
        self.phase = Phase::Retuning;
        self.channel = channel;
        self.program(Programmed::Channel(channel.channel()));
        self.key.retune(running)
    }

    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>> {
        self.call();
        if self.parts.has(Part::LifeHeld) {
            self.waits(cx);
            return Ok(RetunePoll::Pending(retuning));
        }
        if let Some(cause) = self.unmoved(RetuneCause::Channel) {
            return Err(RetuneFailure {
                failed: self.key.retune_failed(retuning),
                cause,
            });
        }
        self.phase = Phase::Running;
        Ok(RetunePoll::Running(self.key.retuned(retuning)))
    }

    fn sleep(&mut self, running: Running<'id>, _now: Instant) -> Closing<'id> {
        self.call();
        self.gate_used();
        self.phase = Phase::Closing;
        self.key.close(running)
    }

    fn poll_sleep(
        &mut self,
        closing: Closing<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<ClosePoll<'id>, RetuneFailure<'id>> {
        self.call();
        if self.parts.has(Part::LifeHeld) {
            self.waits(cx);
            return Ok(ClosePoll::Pending(closing));
        }
        if let Some(cause) = self.unmoved(RetuneCause::Rf) {
            return Err(RetuneFailure {
                failed: self.key.close_failed(closing),
                cause,
            });
        }
        self.phase = Phase::Asleep;
        self.program(Programmed::Rf(Switched::Off));
        Ok(ClosePoll::Asleep(self.key.closed(closing)))
    }

    fn wake(&mut self, asleep: Asleep<'id>, _now: Instant) -> Waking<'id> {
        self.call();
        self.gate_used();
        self.phase = Phase::Waking;
        self.key.wake(asleep)
    }

    fn poll_wake(
        &mut self,
        waking: Waking<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<WakePoll<'id>, RetuneFailure<'id>> {
        self.call();
        if self.parts.has(Part::LifeHeld) {
            self.waits(cx);
            return Ok(WakePoll::Pending(waking));
        }
        if let Some(cause) = self.unmoved(RetuneCause::Rf) {
            return Err(RetuneFailure {
                failed: self.key.wake_failed(waking),
                cause,
            });
        }
        self.phase = Phase::Running;
        self.program(Programmed::Rf(Switched::On));
        Ok(WakePoll::Running(self.key.woken(waking)))
    }

    fn stop(&mut self, _right: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id> {
        self.call();
        // The indication has its answer.
        if !self.has(Fault::IndicationToTheEnd) {
            self.parts.off(Part::NeedsStop);
        }
        self.due = None;
        self.left = match (self.has(Fault::StopTakesARunAlone), &from) {
            (
                true,
                StopFrom::Starting(_)
                | StopFrom::Retuning(_)
                | StopFrom::RetuneFailed(_)
                | StopFrom::Closing(_)
                | StopFrom::Asleep(_)
                | StopFrom::Waking(_),
            ) => Left::AsItWas,
            _ => Left::TakenDown,
        };
        self.phase = Phase::Stopping;
        self.key.stop(from)
    }

    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> StopPoll<'id> {
        self.call();
        if self.parts.has(Part::LifeHeld) {
            self.waits(cx);
            return StopPoll::Pending(stopping);
        }
        if self.has(Fault::StopNeverEnds) {
            cx.waker().wake_by_ref();
            return StopPoll::Pending(stopping);
        }
        self.abort_air();
        let keeps = self.has(Fault::DroppedKeepsPlace);
        for place in &mut self.places {
            if place.is == PlaceIs::Staged || place.is.is_taken() && !keeps {
                place.is = PlaceIs::Free;
            }
        }
        if self.left == Left::TakenDown {
            self.take_down();
        }
        if self.has(Fault::DetachStuck) {
            // The reset frees the queue that did not let its chain go.
            self.fault = None;
        }
        self.seen.clear();
        self.parts.off(Part::NeedsStop);
        self.phase = Phase::Stopped;
        StopPoll::Stopped(self.key.stopped(stopping))
    }

    fn poll_units_home(&mut self, cx: &mut Context<'_>) -> Poll<UnitsHome<'id>> {
        self.call();
        let returned = self.returns.replace(PlaceSet::EMPTY);
        self.free(returned);
        let lent =
            !self.out.get().is_empty() || self.places.iter().any(|place| place.is == PlaceIs::Lent);
        let block = self.has(Fault::BlockWaitedFor);
        let mut out = self.lent.out.iter();
        let written =
            out.any(|(_, of)| block || *of != LentFor::Block) && !self.has(Fault::LentForgotten);
        if lent || written {
            self.waits(cx);
            self.waits_for_a_loan(cx);
            Poll::Pending
        } else {
            Poll::Ready(self.key.units_home())
        }
    }

    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.call();
        // After a retirement the state is the state after the install.
        self.free(PlaceSet::ALL);
        self.ring.clear();
        self.key.retire(stopped, units)
    }

    fn release(&mut self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id> {
        self.call();
        self.key.release(rooms, right)
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> PortRates<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn channel(&self) -> Channel {
        self.channel.channel()
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> PortWake<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn poll_facts(&mut self, cx: &mut Context<'_>, now: Instant) -> Facts {
        self.call();
        self.set_clock(now);
        let comes = !self.has(Fault::DeadlineStays);
        if let Some((_, anomaly)) = self.due.take_if(|(at, _)| comes && *at <= now) {
            self.raise(anomaly);
        }
        self.waits(cx);
        // A chain on the air raises once its queue's air, as it is set now,
        // answers; an end not yet settled stays raised.
        self.answer();
        // The place that saw an anomaly gives nothing, and says nothing of what it holds.
        let silent = |place| self.seen.contains(&place) && !self.has(Fault::SeerSpeaks);
        let ended = !silent(Anomaly::DetachStuck)
            && self
                .chains
                .iter()
                .any(|chain| matches!(chain.is, ChainIs::Ended(_)));
        let lies = !silent(Anomaly::WalkerLast) && self.ring_gives();
        // A loan that came home is waited for by a unit without a place, and by whoever waits for all
        // of a stopped radio's.
        let waited =
            self.free_places() == 0 || self.joined_stands() || self.phase == Phase::Stopped;
        if waited && self.returns.get().is_empty() {
            self.waits_for_a_loan(cx);
        }
        let signal = |stands| match stands {
            true => Signal::Raised,
            false => Signal::Quiet,
        };
        let facts = Facts {
            tx: signal(ended),
            rx: signal(lies || waited && !self.returns.get().is_empty()),
            needs_stop: signal(self.parts.has(Part::NeedsStop)),
        };
        if !self.has(Fault::FactsOnce) {
            return facts;
        }
        let said = core::mem::replace(&mut self.said, facts);
        let once = |stands: Signal, said: Signal| signal(stands.is_raised() && !said.is_raised());
        Facts {
            tx: once(facts.tx, said.tx),
            rx: once(facts.rx, said.rx),
            needs_stop: once(facts.needs_stop, said.needs_stop),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.due.map(|(at, _)| at)
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> GatePort<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn gate_opened(&mut self, _token: Sealed) {
        self.call();
        self.gate_used();
        self.parts.on(Part::Gate);
        self.program(Programmed::Gate(Switched::On));
    }

    fn begin_close(&mut self, _token: Sealed, _now: Instant) {
        self.call();
        self.counts.closings = self.counts.closings.saturating_add(1);
        if !self.has(Fault::ClosingLeavesTheWaiting) {
            self.take_back_the_waiting();
        }
    }

    fn poll_close(&mut self, _token: Sealed, _now: Instant) -> Poll<()> {
        self.call();
        self.answer();
        let waits = self.on_air() && !self.has(Fault::GateShutsOverAir);
        if waits || self.has(Fault::ClosingNeverEnds) {
            // The barrier waits for what is on the air.
            return Poll::Pending;
        }
        if !self.has(Fault::GateStaysOpen) {
            self.parts.off(Part::Gate);
        }
        self.program(Programmed::Gate(Switched::Off));
        Poll::Ready(())
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> TxTypes
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    type Room = ModelRoom;
    type Block = ModelBlock;
    type Ack = ModelResponse;
    type BlockAck = ModelResponse;
    type Denial = ();
}

/// Where the chain is that was ready behind one that ended.
#[derive(Clone, Copy)]
enum NextIs {
    OnTheAir,
    None,
}

/// What a publication links and starts, and what is ready behind a chain out.
impl<'id, L: Served, const PLACES: usize, R: Copy, Q: TxQueue, const BUFFERS: usize>
    ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    /// Link the frames of `queue` behind the first `behind` of it, as `publication` chooses.
    fn links<'c>(
        &mut self,
        queue: Q,
        behind: usize,
        publication: &mut impl Publish<'c, R, ModelCaps>,
    ) -> Option<Linked<Q>> {
        let any_seal = self.has(Fault::JoinsAnySeal);
        let asks_on = self.has(Fault::AsksPastTheFirstNo);
        let under_the_first = self.has(Fault::ChainUnderTheFirstKey);
        let mut waiting = self.lists.of(queue).skip(behind);
        let head = waiting.next()?;
        // A frame of another seal ends the chain before it.
        let mut frames = waiting
            .take_while(|frame| any_seal || frame.seal == head.seal)
            .peekable();
        let next = frames.peek().map(|frame| &frame.record);
        let ppdu = publication.first(&head.record, next)?;
        // A chain holds at most `CHAIN_FRAMES`, as the book's: the count is
        // exact.
        let count = match ppdu {
            Ppdu::Single(_) => ChainLength::constant::<1>(),
            Ppdu::Aggregate(_) => {
                let count = frames
                    .by_ref()
                    .take_while(|frame| publication.joins(&frame.record) == Joins::Yes)
                    .take(CHAIN_FRAMES.saturating_sub(1))
                    .fold(ChainLength::constant::<1>(), |count, _| count.increment());
                if asks_on && let Some(behind) = frames.next() {
                    let _: Joins = publication.joins(&behind.record);
                }
                count
            }
        };
        let protection = publication.protection();
        let went = match &ppdu {
            Ppdu::Single(plan) => Ppdu::Single(plan.went(protection)),
            Ppdu::Aggregate(plan) => Ppdu::Aggregate(plan.went(protection)),
        };
        let color = match ppdu {
            Ppdu::Single(Single::Acked(rate)) => match rate.phy() {
                SinglePhy::He(HeSu { color, .. }) => Some(color),
                SinglePhy::Legacy(_) | SinglePhy::Ht(_) => None,
            },
            Ppdu::Single(Single::Unanswered(_) | Single::BlockAckReq(_)) => None,
            Ppdu::Aggregate(aggregate) => match aggregate.rate.phy() {
                AmpduPhy::He(HeSu { color, .. }) => Some(color),
                AmpduPhy::Ht(_) => None,
            },
        };
        // An open chain is linked without a question.
        let key = (head.seal != Seal::Open).then(|| {
            let key = publication.key(&head.record);
            let key = match under_the_first {
                true => ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST)),
                false => key,
            };
            (head.role, key)
        });
        Some(Linked {
            from: queue,
            behind,
            count,
            went,
            color,
            protection,
            key,
            frames: self
                .lists
                .of(queue)
                .skip(behind)
                .take(count.get())
                .map(|frame| frame.mpdu.clone())
                .collect(),
        })
    }

    /// `linked` starts, its first frame the one behind `behind` others of its queue.
    fn starts(
        &mut self,
        linked: Linked<Q>,
        behind: usize,
        contention: Contention<ModelCaps>,
        lifetime: RemainingLifetime,
    ) {
        let Linked {
            from,
            behind: linked_behind,
            count,
            went,
            color,
            protection,
            key,
            frames,
        } = linked;
        assert_eq!(
            behind, linked_behind,
            "the frames before it are as they were"
        );
        let now = self.lists.of(from).skip(behind).take(count.get());
        assert!(
            now.map(|frame| &frame.mpdu).eq(frames.iter()),
            "a chain goes as it was linked: what writes a frame that waits takes it back first"
        );
        let (single, rate, _) = going(&went);
        let sealed = key.map(|(role, key)| {
            let of = |kept: &&Installation| kept.is(role, key);
            SealedUnder {
                role,
                key,
                stamp: self.installed.iter().find(of).map(|kept| kept.stamp),
            }
        });
        if sealed.is_some_and(|sealed| sealed.stamp.is_none()) {
            self.counts.sealed_by_nothing = self.counts.sealed_by_nothing.saturating_add(1);
        }
        if let Some(stamp) = sealed.and_then(|sealed| sealed.stamp) {
            for mpdu in &frames {
                let Some((number, frame)) = under_a_number(mpdu) else {
                    continue;
                };
                let first = self
                    .numbers
                    .entry((stamp, number))
                    .or_insert_with(|| frame.clone());
                if *first != frame {
                    self.counts.numbers_twice = self.counts.numbers_twice.saturating_add(1);
                }
            }
        }
        for mpdu in &frames {
            assert!(
                says_what_is_awaited(mpdu, &went),
                "a QoS frame says another Ack Policy than its publication awaits: {went:?}, {mpdu:x?}"
            );
        }
        self.published.push(Publication {
            single,
            sealed,
            rate,
            color,
            protection,
            aifsn: contention.aifsn,
            backoff: contention.backoff.field(),
            counts: contention.counts,
            lifetime,
            frames,
        });
        if self.has(Fault::LastPlanForAll) {
            for chain in &mut self.chains {
                if let ChainIs::OnAir(plan) = &mut chain.is {
                    *plan = went;
                }
            }
        }
        self.chains.push(Chain {
            from,
            on: self.on(from.contender()),
            count,
            sealed,
            is: ChainIs::OnAir(went),
            again: false,
        });
    }

    /// The chain that is ready behind the one that ended goes where `next` says how, and is none
    /// otherwise.
    fn next_goes(
        &mut self,
        (ended, sent): (&Chain<Q>, &SentOf<Self>),
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<ModelCaps>>,
    ) -> NextIs {
        let Some(at) = self.ready.iter().position(|(on, _)| *on == ended.on) else {
            return NextIs::None;
        };
        let (_, linked) = self.ready.remove(at);
        if !sent.answered() {
            return NextIs::None;
        }
        let first = self.frames_of(ended.from, 0, ended.count);
        let ready = self.frames_of(linked.from, linked.behind, linked.count);
        let start = first
            .zip(ready)
            .and_then(|(ended, ready)| next(Behind { ended, sent, ready }));
        let Some(Start {
            contention,
            lifetime,
        }) = start
        else {
            return NextIs::None;
        };
        let behind = linked.behind;
        self.starts(linked, behind, contention, lifetime);
        NextIs::OnTheAir
    }

    /// The `count` frames of `queue` behind the first `behind`, by their records.
    fn frames_of(&self, queue: Q, behind: usize, count: ChainLength) -> Option<Frames<'_, Q, R>> {
        let mut records = self
            .lists
            .of(queue)
            .skip(behind)
            .take(count.get())
            .map(|frame| &frame.record);
        let head = records.next()?;
        Some(Frames {
            queue,
            head,
            last: records.last().unwrap_or(head),
            count,
        })
    }

    /// A frame of `queue` that waits is withdrawn or written: a chain that is ready of it is none
    /// first.
    fn touches_what_waits(&mut self, queue: Q) {
        self.ready.retain(|(_, linked)| linked.from != queue);
    }
}

impl<'id, L: Served, const PLACES: usize, R: Copy, Q: TxQueue, const BUFFERS: usize>
    TxPort<Q, R, ModelCaps, MODEL_TX_BYTES, BUFFERS> for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn lend(&mut self, queue: Q::Lent, front: FrontLength) -> Result<ModelRoom, NoBuffer> {
        self.call();
        if self.buffers_free() == Length::ZERO {
            return Err(NoBuffer);
        }
        Ok(self.lent.lend(LentFor::Queue(queue), front))
    }

    fn lend_block(&mut self) -> Result<ModelBlock, NoBuffer> {
        self.call();
        if self.buffers_free() == Length::ZERO {
            return Err(NoBuffer);
        }
        let room = self.lent.lend(LentFor::Block, FrontLength::ETHERNET);
        Ok(ModelBlock(room))
    }

    fn lay_block<I: InterfaceRole, T>(
        &mut self,
        queue: Q,
        ModelBlock(mut room): ModelBlock,
        length: Length<MODEL_TX_BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<R>, T>,
    ) -> Result<(), T> {
        self.call();
        let _: Option<Q::Lent> = self.lent.back(&room);
        room.octets.truncate(length.get());
        let LayingBlock { seal, record } = write(&mut room.octets)?;
        self.lies::<I>(queue, room.octets, (seal, record));
        Ok(())
    }

    fn block_unused(&mut self, ModelBlock(room): ModelBlock) {
        self.call();
        let _: Option<Q::Lent> = self.lent.back(&room);
    }

    fn lay<I: InterfaceRole, T>(
        &mut self,
        mut room: ModelRoom,
        write: impl FnOnce(Q::Lent, Front<'_>) -> Result<Laying<R, MODEL_TX_BYTES>, T>,
    ) -> Result<(), NotLaid<T>> {
        self.call();
        let queue = self.lent.back(&room).ok_or(NotLaid::Disowned)?;
        let front = Front::of(&mut room.octets, room.front);
        let Laying {
            seal,
            record,
            length,
        } = write(queue, front).map_err(NotLaid::Refused)?;
        room.octets.truncate(length.get());
        self.lies::<I>(queue.into(), room.octets, (seal, record));
        Ok(())
    }

    fn unused(&mut self, room: ModelRoom) {
        self.call();
        if self.has(Fault::UnusedKeepsBuffer) {
            return;
        }
        let _: Option<Q::Lent> = self.lent.back(&room);
    }

    fn rooms_out(&self) -> Length<BUFFERS> {
        let block = self.has(Fault::BlockIsARoom);
        let rooms = self.lent.out.iter();
        Length::clamped(
            rooms
                .filter(|(_, of)| block || *of != LentFor::Block)
                .count(),
        )
    }

    fn buffers_free(&self) -> Length<BUFFERS> {
        let lent = self.lent.out.len().saturating_add(self.lent.earlier);
        let taken = self.laid().saturating_add(lent);
        Length::clamped(BUFFERS.saturating_sub(taken))
    }

    fn disown(&mut self, queue: Q::Lent) {
        self.call();
        if self.has(Fault::DisownForgotten) {
            return;
        }
        for (_, of) in &mut self.lent.out {
            if *of == LentFor::Queue(queue) {
                *of = LentFor::Nobody;
            }
        }
    }

    fn publish<'c>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<'c, R, ModelCaps>,
    ) -> Published {
        // A publication answers no chain: a chain ends at the next
        // settlement or service, after the time its air took.
        self.call();
        if self.out_of(queue.contender()).is_some() {
            return Published::Busy;
        }
        let Some(linked) = self.links(queue, 0, publication) else {
            return Published::Nothing;
        };
        // The contention and the lifetime are asked once, as the chain
        // starts; the lifetime of the frames that went.
        let contention = publication.contention();
        let mut records = self.lists.of(queue).map(|frame| &frame.record);
        let Some(head) = records.next() else {
            return Published::Nothing;
        };
        let rest = records.take(linked.count.get().saturating_sub(1));
        let lifetime = publication.lifetime(head, rest);
        self.starts(linked, 0, contention, lifetime);
        Published::Sent
    }

    fn prepare<'c>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<'c, R, ModelCaps>,
    ) -> Prepared {
        self.call();
        let contender = queue.contender();
        self.unprepare(contender);
        let Some(chain) = self.out_of(contender) else {
            return Prepared::Free;
        };
        let behind = if chain.from == queue {
            chain.count.get()
        } else {
            0
        };
        let on = self.on(contender);
        match self.links(queue, behind, publication) {
            Some(linked) => {
                self.ready.push((on, linked));
                Prepared::Ready
            }
            None => Prepared::Nothing,
        }
    }

    fn ready(&self, contender: TxContender) -> Option<Q> {
        let on = self.on(contender);
        let (_, linked) = self.ready.iter().find(|(at, _)| *at == on)?;
        Some(linked.from)
    }

    fn unprepare(&mut self, contender: TxContender) {
        let on = self.on(contender);
        self.ready.retain(|(at, _)| *at != on);
    }

    fn settle<T: Settlement<R>>(
        &mut self,
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<ModelCaps>>,
        ended: impl FnOnce(Q, SentOf<Self>) -> T,
    ) -> Option<T> {
        self.call();
        self.answer();
        let (at, sent) = self
            .chains
            .iter()
            .enumerate()
            .find_map(|(at, chain)| match chain.is {
                ChainIs::Ended(sent) => Some((at, sent)),
                ChainIs::OnAir(_) => None,
            })?;
        if self.has(Fault::DetachStuck) {
            // The queue does not let the chain go: the port raises its
            // anomaly and the chain stays, giving nothing.
            self.raise(Anomaly::DetachStuck);
        }
        if self.seen.contains(&Anomaly::DetachStuck) {
            return None;
        }
        let twice = self.has(Fault::SettlesTwice) && !self.chains.iter().any(|chain| chain.again);
        let chain = self.chains.remove(at);
        if self.has(Fault::SettlementLost) {
            drop(self.lists.list(chain.from)?.pop_front());
            return None;
        }
        if twice {
            self.chains.push(Chain {
                count: ChainLength::ZERO,
                again: true,
                ..chain
            });
        }
        let went = self.next_goes((&chain, &sent), next);
        let mut settlement = ended(chain.from, sent);
        let fault = self.fault;
        let mut left = 0_usize;
        let list = self.lists.list(chain.from)?;
        let mut kept = VecDeque::new();
        for mut frame in list
            .drain(..chain.count.get().min(list.len()))
            .collect::<Vec<_>>()
        {
            let mut written = frame.record;
            let delivery = match went {
                NextIs::None => settlement.frame(&mut written),
                NextIs::OnTheAir => {
                    settlement.left(&mut written);
                    Delivery::Leaves
                }
            };
            if fault != Some(Fault::RecordUnwritten) {
                frame.record = written;
            }
            match delivery {
                Delivery::Leaves => left = left.saturating_add(1),
                Delivery::Kept => {
                    let mut mpdu = frame.mpdu.clone();
                    settlement.retry(&frame.record, &mut mpdu);
                    if fault != Some(Fault::RewriteLost) {
                        frame.mpdu = mpdu;
                    }
                    kept.push_back(frame);
                }
            }
        }
        if fault == Some(Fault::KeptGoesLast) {
            list.extend(kept);
        } else {
            for frame in kept.into_iter().rev() {
                list.push_front(frame);
            }
        }
        if self.has(Fault::SettledKeepsBuffer) {
            for _ in 0..left {
                drop(self.lent.lend(LentFor::Nobody, FrontLength::ETHERNET));
            }
        }
        Some(settlement)
    }

    fn held(&self) -> impl Deref<Target = Q::Set> {
        let laid = self.lists.0.iter().filter(|(_, list)| !list.is_empty());
        let lent = self.lent.out.iter().filter_map(|(_, of)| match of.named() {
            LentFor::Queue(queue) => Some(queue),
            LentFor::Nobody | LentFor::Block => None,
        });
        let mut held = Q::Set::EMPTY;
        for queue in laid.map(|(queue, _)| *queue).chain(lent) {
            held.insert(queue);
        }
        Counted(held)
    }

    fn queue(&self, queue: Q) -> QueueNow<BUFFERS> {
        // A lay refuses past the buffers: the count is exact.
        let laid = self
            .lists
            .of(queue)
            .fold(Length::ZERO, |laid, _| laid.increment());
        let any = self.has(Fault::AnyChainCounts);
        let chain = self.chains.iter().find(|chain| any || chain.from == queue);
        QueueNow {
            laid,
            lent: self
                .lent
                .out
                .iter()
                .filter(|(_, of)| of.named() == LentFor::Queue(queue))
                .fold(Length::ZERO, |lent, _| lent.increment()),
            out: chain.map_or(ChainLength::ZERO, |chain| chain.count),
        }
    }

    fn air(&self, contender: TxContender) -> HardwareIs {
        match self.out_of(contender) {
            None => HardwareIs::Free,
            Some(_) => HardwareIs::Out,
        }
    }

    fn withdraw(&mut self, queue: Q) -> Option<R> {
        self.call();
        self.touches_what_waits(queue);
        let out = self
            .chains
            .iter()
            .find(|chain| chain.from == queue)
            .map_or(0, |chain| chain.count.get());
        let newest = self.has(Fault::NewestWithdrawn);
        let list = self.lists.list(queue)?;
        let at = match newest {
            true => list.len().saturating_sub(1).max(out),
            false => out,
        };
        list.remove(at).map(|frame| frame.record)
    }

    fn rewrite(&mut self, queue: Q, mut write: impl FnMut(&mut R, &mut [u8])) {
        self.call();
        self.touches_what_waits(queue);
        let out = self
            .chains
            .iter()
            .find(|chain| chain.from == queue)
            .filter(|_| !self.has(Fault::RewriteLendsTheChain))
            .map_or(0, |chain| chain.count.get());
        let missed = usize::from(self.has(Fault::RewriteMissesTheLast));
        let copied = self.has(Fault::RewriteLendsARecordsCopy);
        let Some(list) = self.lists.list(queue) else {
            return;
        };
        let reached = list.len().saturating_sub(missed);
        for frame in list.iter_mut().take(reached).skip(out) {
            let mut copy = frame.record;
            let record = if copied { &mut copy } else { &mut frame.record };
            write(record, &mut frame.mpdu);
        }
    }

    fn rewrite_head(&mut self, queue: Q, write: impl FnOnce(&mut R, &mut [u8])) {
        let mut write = Some(write);
        self.rewrite(queue, |record, mpdu| {
            if let Some(write) = write.take() {
                write(record, mpdu);
            }
        });
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> LinkCommands<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        slot: &PairwiseSlot<'id, I>,
        peer: IndividualAddress,
        key: &Ccmp128Key,
    ) {
        self.ready.clear();
        self.writes();
        let place = ChainKey::Pairwise(slot.at());
        self.key_written::<I>(place);
        let key = match self.has(Fault::KeyUnwritten) {
            true => [0; 16],
            false => *key.as_bytes(),
        };
        self.set_pairwise::<I>(slot.at(), Some(HeldPairwise { peer, key }));
        self.stamp_key(I::ROLE, place, KeyOf::Pairwise(peer));
    }

    fn remove_pairwise<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        key: &InstalledPairwise<'id, I>,
    ) {
        self.ready.clear();
        self.writes();
        let place = ChainKey::Pairwise(key.at());
        self.key_written::<I>(place);
        self.set_pairwise::<I>(key.at(), None);
        self.of::<I>().ends_protection();
        self.unstamp_key(I::ROLE, place);
    }

    fn install_group<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        slot: &GroupSlot<'id, I>,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) {
        self.ready.clear();
        self.writes();
        let place = ChainKey::Group(slot.at());
        self.key_written::<I>(place);
        let key = *key.as_bytes();
        self.set_group::<I>(slot.at(), Some(HeldGroup { key_id, key }));
        self.stamp_key(I::ROLE, place, KeyOf::Group(key_id));
    }

    fn remove_group<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        installed: &InstalledGroup<'id, I>,
    ) {
        self.ready.clear();
        self.writes();
        let place = ChainKey::Group(installed.at());
        self.key_written::<I>(place);
        self.set_group::<I>(installed.at(), None);
        self.of::<I>().ends_protection();
        self.unstamp_key(I::ROLE, place);
    }

    fn add_agreement<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<Self::Caps>,
    ) {
        self.writes();
        let (peer, tid, start, window) = agreement.get();
        let tid = match self.has(Fault::TidUnwritten) {
            true => Tid::constant::<0>(),
            false => tid,
        };
        let held = HeldAgreement {
            peer,
            tid,
            start,
            window,
        };
        self.set_agreement::<I>(slot.at(), Some(held));
    }

    fn end_agreement<I: InterfaceRole>(&mut self, _token: Sealed, agreement: &Agreement<'id, I>) {
        self.writes();
        self.set_agreement::<I>(agreement.at(), None);
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> ControlCommands<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    fn set_receive<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        _off: &ReceiveOff<'id, I>,
        address: IndividualAddress,
        rule: &I::Receive<Self::Caps>,
        protection: InterfaceProtection,
    ) {
        self.ready.clear();
        self.writes();
        let protection = match self.has(Fault::SettingDropsProtection) {
            true => InterfaceProtection::Open,
            false => protection,
        };
        self.protects::<I>(protection);
        self.set_receive::<I>(Some(HeldRule::of::<I>(address, rule, protection)));
    }

    fn change_receive<I: InterfaceRole>(
        &mut self,
        _token: Sealed,
        _receiving: &Receiving<'id, I>,
        rule: &I::Receive<Self::Caps>,
        protection: InterfaceProtection,
    ) {
        self.ready.clear();
        self.writes();
        let Some(held) = self.of::<I>().receive else {
            return;
        };
        self.protects::<I>(protection);
        let changed = HeldRule::of::<I>(held.address, rule, protection);
        self.set_receive::<I>(Some(match self.has(Fault::ChangeUnwritten) {
            true => HeldRule { protection, ..held },
            false => changed,
        }));
    }

    fn end_receive<I: InterfaceRole>(&mut self, _token: Sealed, _receiving: &Receiving<'id, I>) {
        self.ready.clear();
        self.writes();
        if !self.has(Fault::EndLeavesReceive) {
            self.set_receive::<I>(None);
            self.of::<I>().ends_protection();
        }
    }

    fn start_tsf(&mut self, _token: Sealed, _stopped: &TsfStopped<'id>) -> Instant {
        self.writes();
        self.program(Programmed::Tsf(TsfIs::Running(self.clock)));
        self.access_point.tsf = Some(self.clock);
        self.clock
    }

    fn stop_tsf(&mut self, _token: Sealed, _running: &TsfRunning<'id>) {
        self.writes();
        if self.access_point.tsf.is_none() {
            self.counts.tsf_stopped_twice = self.counts.tsf_stopped_twice.saturating_add(1);
        }
        if !self.has(Fault::TsfRunsOn) {
            self.access_point.tsf = None;
        }
        self.program(Programmed::Tsf(TsfIs::Stopped));
    }

    fn set_values(&mut self, values: ValueCommand) {
        self.writes();
        let programmed = match values {
            ValueCommand::SetHe(he) => {
                if let StationHe::Color(color) = he {
                    // The rest of what the MAC holds of the BSS stands, and the report with it.
                    self.values.he = self.values.he.map(|held| match held {
                        StationHe::Bss { set, .. } => StationHe::Bss { color, set },
                        StationHe::He { association, set } => StationHe::He {
                            association: association.in_color(color),
                            set,
                        },
                        StationHe::Off | StationHe::Color(_) => held,
                    });
                } else {
                    self.values.he = Some(he);
                    // The leave has the start's report again, and an association writes some of it anew.
                    self.values.report = None;
                }
                Programmed::He
            }
            ValueCommand::SetSoundingReport(report) => {
                self.values.report = Some(report);
                Programmed::SoundingReport
            }
            ValueCommand::SetPower(limit) => {
                self.values.power = limit;
                Programmed::Power
            }
        };
        self.program(programmed);
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize>
    ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    /// What the hardware holds of the interface `I`: each interface's
    /// state is its own, reached by its role.
    const fn of<I: InterfaceRole>(&mut self) -> &mut InterfaceState {
        match I::ROLE {
            VifRole::Station => &mut self.station,
            VifRole::AccessPoint => &mut self.access_point,
        }
    }

    /// The receive rule of `I` is `rule`, or none.
    fn set_receive<I: InterfaceRole>(&mut self, rule: Option<HeldRule>) {
        self.of::<I>().receive = rule;
        self.program(Programmed::Receive(I::ROLE, rule));
    }

    /// A pairwise key place of `I` now holds `key`, or none.
    fn set_pairwise<I: InterfaceRole>(&mut self, at: PairwiseAt, key: Option<HeldPairwise>) {
        if let Some(place) = self.of::<I>().pairwise.get_mut(usize::from(at.number())) {
            *place = key;
        }
        self.program(Programmed::Pairwise(I::ROLE, at, key));
        if key.is_none() && self.has(Fault::RemovalClearsOtherKeys) {
            // The fault: a removal clears every other pairwise key place,
            // of each interface.
            for state in [&mut self.station, &mut self.access_point] {
                state.pairwise.iter_mut().for_each(|place| *place = None);
            }
        }
    }

    fn set_group<I: InterfaceRole>(&mut self, at: GroupAt, key: Option<HeldGroup>) {
        *at.of::<MODEL_GROUPS>().slot(&mut self.of::<I>().groups) = key;
        self.program(Programmed::Group(I::ROLE, at, key));
    }

    fn set_agreement<I: InterfaceRole>(
        &mut self,
        at: AgreementAt,
        agreement: Option<HeldAgreement>,
    ) {
        *at.of::<MODEL_AGREEMENTS>()
            .slot(&mut self.of::<I>().agreements) = agreement;
        self.program(Programmed::Agreement(I::ROLE, at, agreement));
        if agreement.is_none() && self.has(Fault::EndClearsOtherAgreements) {
            let other = match I::ROLE {
                VifRole::Station => &mut self.access_point,
                VifRole::AccessPoint => &mut self.station,
            };
            other.agreements = [None; MODEL_AGREEMENTS];
        }
    }

    /// The MAC does `protection` with the protected frames of `I`. A change of it while a key of
    /// `I` is installed, or a sealed frame of `I` is laid, is counted: what it does to such a
    /// frame is not known.
    fn protects<I: InterfaceRole>(&mut self, protection: InterfaceProtection) {
        let sealed = self
            .lists
            .0
            .iter()
            .flat_map(|(_, list)| list)
            .any(|frame| frame.role == I::ROLE && frame.seal != Seal::Open);
        let state = self.of::<I>();
        let changes = core::mem::replace(&mut state.protection, protection) != protection;
        if changes && (state.keyed() || sealed) {
            let changed = &mut self.counts.protections_changed_under_a_key;
            *changed = changed.saturating_add(1);
        }
    }

    /// The key at `place` of `I` is written: a chain that it sealed and that is still on the air
    /// is counted.
    fn key_written<I: InterfaceRole>(&mut self, place: ChainKey) {
        let under = self.chains.iter().any(|chain| {
            matches!(chain.is, ChainIs::OnAir(_))
                && chain
                    .sealed
                    .is_some_and(|sealed| (sealed.role, sealed.key) == (I::ROLE, place))
        });
        if under {
            self.counts.keys_under_air = self.counts.keys_under_air.saturating_add(1);
        }
    }
}

impl<'id, L: Served, const PLACES: usize, R, Q: TxQueue, const BUFFERS: usize> ReceivePort<'id>
    for ModelPort<'id, L, PLACES, R, Q, BUFFERS>
{
    type Meta = ModelMeta;
    type Held = ModelHeld;
    type Lent = ModelLent;
    const STAGING: usize = PLACES;
    const RING: RingUnits = RingUnits::constant::<RING_UNITS>();

    fn round_open(&mut self, _seal: &Sealed, now: Instant) -> usize {
        self.call();
        self.set_clock(now);
        self.counts.rounds = self.counts.rounds.saturating_add(1);
        let returned = self.returns.replace(PlaceSet::EMPTY);
        self.free(returned);
        if self.has(Fault::DroppedFreesPlace) {
            for place in &mut self.places {
                if place.is.is_taken() {
                    place.is = PlaceIs::Free;
                }
            }
        }
        returned.len()
    }

    fn round_service(&mut self, _: &Sealed, staged: &mut StagedPlaces) {
        self.counts.services = self.counts.services.saturating_add(1);
        if self.seen.contains(&Anomaly::WalkerLast) {
            // The place that saw the anomaly gives nothing until the stop.
            return;
        }
        if self.has(Fault::TakenPlaceWritten)
            && let Some(taken) = self.places.iter_mut().find(|place| place.holds())
        {
            taken.bytes.fill(LEFT_OCTET);
        }
        while let Some(free) = self.vacancy() {
            if staged.len() >= self.frontier
                || (self.has(Fault::ServiceOneShort) && self.free_places() == 1)
            {
                break;
            }
            let stands = self.joined_stands();
            let next = match (self.has(Fault::RingBackwards), self.ring.front()) {
                (true, _) => self.ring.pop_back(),
                (false, Some(_)) if stands => match self.has(Fault::JoinedIsPassed) {
                    true => self.ring.remove(1),
                    // Neither it nor what is behind it.
                    false => None,
                },
                (false, _) => self.ring.pop_front(),
            };
            let Some(landed) = next else {
                break;
            };
            let crypto = self.crypto(&landed);
            let Landed {
                bytes, meta, lies, ..
            } = landed;
            let meta = RxMeta { crypto, ..meta };
            if let (bytes, left @ 1..) = &mut self.traffic {
                *left = left.saturating_sub(1);
                self.ring.push_back(Landed {
                    bytes: bytes.clone(),
                    meta: RxMeta::unavailable(meta.channel),
                    lies: Lies::InABuffer,
                    under: None,
                });
            }
            self.counts.decodes = self.counts.decodes.saturating_add(1);
            let mut head = RxHead::of(&bytes);
            let mut bytes = bytes;
            // Of sealed data whose key it lacks the port says the header alone, where the access point's rule asks for it.
            if meta.crypto == RxEvidence::Unavailable
                && let Some(mut sealed) = head
                && sealed.without_key().is_some()
                && self
                    .access_point
                    .receive
                    .is_some_and(|rule| rule.admits(&sealed))
            {
                (head, bytes) = (Some(sealed), Vec::new());
            }
            let head = head.filter(|head| self.asked(head));
            let Some(head) = head else {
                self.counts.dropped = self.counts.dropped.saturating_add(1);
                if self.has(Fault::DropKeepsPlace) {
                    free.slot(&mut self.places).is = PlaceIs::Staged;
                }
                continue;
            };
            *free.slot(&mut self.places) = Place {
                staged: Staged {
                    head,
                    meta: ModelMeta(meta),
                },
                bytes,
                lies,
                is: PlaceIs::Staged,
            };
            staged.push(free.widen());
        }
    }

    fn round_stands(&mut self, _: &Sealed) -> Signal {
        match self.joined_stands() && !self.has(Fault::StandsUnsaid) {
            true => Signal::Raised,
            false => Signal::Quiet,
        }
    }

    fn round_take(&mut self, _: &Sealed, place: Index<PORT_PLACES>) -> Option<Taken<Self::Held>> {
        let at = Self::own(place).entry(&self.places);
        if at.is != PlaceIs::Staged {
            return None;
        }
        let last = at.lies == Lies::Joined && {
            let lent = |at: &&Place| {
                at.lies == Lies::Joined && matches!(at.is, PlaceIs::Taken | PlaceIs::Lent)
            };
            let lent = self.places.iter().filter(lent).count();
            (self.keeps_joined || lent.saturating_add(1) >= MODEL_JOINED)
                && !self.has(Fault::LastIsLent)
        };
        self.out.set(self.out.get().with(place));
        let held = ModelHeld {
            buffer: place,
            out: Rc::clone(&self.out),
        };
        let (is, taken) = match last {
            true => (PlaceIs::TakenLast, Taken::Last(held)),
            false => (PlaceIs::Taken, Taken::Lendable(held)),
        };
        Self::own(place).slot(&mut self.places).is = is;
        Some(taken)
    }

    fn round_unit(&self, _: &Sealed, place: Index<PORT_PLACES>) -> &Staged<Self::Meta> {
        &Self::own(place).entry(&self.places).staged
    }

    fn round_held<'s>(
        &'s self,
        _: &Sealed,
        _: Index<PORT_PLACES>,
        held: &'s Self::Held,
    ) -> &'s [u8] {
        self.octets(held.buffer)
    }

    fn round_lend(
        &mut self,
        _: &Sealed,
        place: Index<PORT_PLACES>,
        held: Self::Held,
    ) -> Self::Lent {
        Self::own(place).slot(&mut self.places).is = if self.has(Fault::LendFreesPlace) {
            self.out.set(self.out.get().without(place));
            PlaceIs::Free
        } else {
            PlaceIs::Lent
        };
        ModelLent {
            place,
            octets: self.octets(held.buffer).to_vec(),
            _held: held,
            returns: Rc::clone(&self.returns),
            waits: self.loans.clone(),
        }
    }

    fn round_close(&mut self, _seal: &Sealed, back: PlaceSet) -> Rest {
        self.call();
        self.counts.closes = self.counts.closes.saturating_add(1);
        self.free(back);
        let gives =
            !self.seen.contains(&Anomaly::WalkerLast) || self.has(Fault::RoundAsksForNothing);
        if gives && self.ring_gives() {
            Rest::Round
        } else {
            Rest::Signal
        }
    }
}

#[cfg(test)]
mod places {
    use super::*;
    use oer_protocols_ieee80211_contracts_lower_mac::LayoutCounts;

    /// The model holds a pairwise key place for each of its layout's: a
    /// station's one, an access point's one a client.
    #[test]
    fn the_model_holds_every_pairwise_place_of_its_layout() {
        let of = |counts: LayoutCounts| (pairwise(counts.station), pairwise(counts.access_point));
        assert_eq!(of(StationModel::COUNTS), (1, 0));
        assert_eq!(of(AccessPointModel::<3>::COUNTS), (0, 3));
        assert_eq!(of(StationAccessPointModel::<2>::COUNTS), (1, 2));
    }
}
