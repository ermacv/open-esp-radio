//! The engine's transmit half (`design/engine-contract-2026-11-15.md`,
//! B3e, under `design/port-contract-2026-11-16.md` where the two differ):
//! one sans-IO core an interface, between the port, the network's
//! transport and the interface's controller.
//!
//! **A state is a sum.** The engine is written where it lives, once, of
//! its layout's rights (each form's `place`), and holds every place of the
//! contract for the installation's life: the data plane, the
//! gate's, the keys', the groups', the receive agreements' and the rule's
//! places. The data's state is stopped or flowing; a peer's entry is free, or linked with its link. Where a large value is built into a
//! variant (a link at an association), the copy is marked at its site for
//! the audit of copies and frames.
//!
//! The data's stop answers at once: the intake closes, every link ends,
//! and what the port holds of an ended link on a free hardware queue is
//! withdrawn. A chain still on the air stays the port's: the radio's stop
//! ends it, and at the radio's stop the places rest in place
//! ([`StoppedData::rest`]), each chain the stop ended settled, its frames
//! lost with their fate unknown, and every frame left withdrawn.
//!
//! A controller lent the engine in its step reads a **view of a place** and
//! acts on its variant: a transition is a method of the variant's handle,
//! so it exists only where it may happen, and nothing outlives the step:
//!
//! - [`DataPlace`]: [`RestedData::flows`]; [`FlowingData::peer`],
//!   [`FlowingData::gate`], [`FlowingData::stop`]; [`StoppedData::rest`];
//! - [`PeerPlace`]: `FreePeer::link`; [`LinkedPeer::unlink`],
//!   [`LinkedPeer::hold`], [`LinkedPeer::release`],
//!   [`LinkedPeer::own_number`], [`LinkedPeer::naming`],
//!   [`LinkedPeer::bar_owed`], [`LinkedPeer::tx_agreement_ended`];
//! - [`NamePlace`]: [`UnnamedTids::name`]; [`DrainingTid::release`];
//!   [`NamedTid::release`],
//!   [`NamedTid::tx_agreement`]: a TID's agreement begins only on its named
//!   number;
//! - the gate's, the contract's own ([`GateNow`]), lent with the port
//!   inside [`FlowingData::gate`], which makes the intake's pass after it;
//!   its closing ends in the port ([`Told::gate_closed`]);
//! - [`KeyPlace`]: [`EmptyKey::install`], [`InstalledKey::remove`]: a key goes
//!   into an empty place alone;
//! - [`GroupKeyPlace`], a group key's by its key ID:
//!   [`EmptyGroupKey::install`], [`InstalledGroupKey::remove`]. A key, a receive agreement and
//!   the receive rule are written through the port at once, in the
//!   engine's step; a key only while nothing protected is on the air,
//!   which the engine waits for itself: its intake stands until the write
//!   ([`Told::key_ended`]).
//!
//! The pump calls the sections, functions of what woke it, each lent the
//! port, the network's end, the rate policy, the events' sink and the
//! controller's end ([`Turn`]): [`Engine::offered`] (the intake: drain,
//! fill, publish, again while it moved something, within one budget; a
//! budget that ran out with more to take owes a round), [`Engine::round`]
//! and [`Engine::transmitted`] (each chain's end, pulled, its settlement,
//! the gate's closing and the key that waits, the intake). The pump makes the installation machine's
//! `Rest` of the answer.
//!
//! Data is sent by one code whoever it is for ([`DataPlane`]): a station's
//! to its access point, an access point's to its clients, aggregated under
//! each peer's transmit agreements. Each MSDU is laid by copy into the port's
//! book ([`EnginePort`]), the network's memory going home at once, and each
//! publication is named from the records the port shows. What differs is the
//! engine's form ([`Form`]): a station's ([`Aggregating`]) names a frame's
//! peer by its one link and holds the link's keys; an access point's
//! ([`Singles`]) names a client by its address, and its clients' data is open.
//!
//! An engine has one interface (step 3 of the plan): its form takes its
//! interface's bundle (`Form::Rights`) for the installation's life.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::{NonZeroU8, NonZeroUsize};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, BackoffSource, ControlCommands, EmptyGroup, GateIs, GateNow,
    GroupNow, GroupPlace, GroupSlot, HardwareIs, Ieee80211Capabilities, InterfaceLayout,
    InterfaceRights, InterfaceRole, KeyIs, KeyNow, KeyPlace as PortKeyPlace, LinkCommands, PLACES,
    PairwiseSlot, PortRate, PortSink, RadioLayout, ReceiveOff, Received, RetryPlan, RulePlace,
    RxHead, RxMetadata, Signal, Station as StationRole, Stopped, SupportedEdca, TbttEvent,
    TransmitGate, TxFacts, TxTypes, UnitHandle,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_installation::Rest;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    BankShare, RX_BLOCK_ACK_WINDOW, RxAgreements, RxBlockAckReply, RxBlockAckStorage,
    RxBlockAckTypes, RxLane,
};
#[cfg(test)]
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpReplayLane;
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_core_upper_mac::duplicate::RxDuplicateFilter;
pub use oer_protocols_ieee80211_core_upper_mac::fragmentation::FragmentContext;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::Fragments;
use oer_protocols_ieee80211_wire::ap::PsPoll;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::data::{MsduHeader, PeerQos};
use oer_protocols_ieee80211_wire::management::AssociationId;
#[cfg(test)]
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;

use crate::events::{DataEvent, DataLoss};
use crate::numbers::{LinkSpace, TxKey, TxNumbers};
use crate::plane::PeerLink;
use crate::plane::{
    AggregateRates, BssData, DataLink, DataPlane, Intake, IntakeRefusal, Offered, PlanRates,
    PpduPlan, Publishing, RateLesson, Starting, TxWindow, Waits, rest_port,
};
use crate::queues::{PeerSet, QueueId, TxQueues, rank};
pub use crate::record::{AggregatePlan, EnginePort, EngineTx, Frame, SinglePlan};

/// The network's end of the data path, which the binding implements over
/// the network's own interface. The network names no IEEE 802.11 type: the
/// engine reads an MSDU's Ethernet frame in its memory, copies it into the
/// port's buffer and hands the memory back, and hands it the Ethernet
/// frames of received units. `M` is the network's handle of an
/// MSDU's memory, `L` a received unit the port lends.
pub trait Network<M, L> {
    /// The next MSDU the network offers; `None` while it offers none.
    fn take(&mut self) -> Option<M>;

    /// The length of `memory`'s Ethernet frame.
    fn length(&self, memory: &M) -> usize;

    /// The user priority the network gave `memory`'s MSDU.
    fn priority(&self, memory: &M) -> WmmUserPriority;

    /// The Ethernet frame of `memory`, `length` octets: its header, then its
    /// payload. Read for a copy.
    fn frame<'m>(&'m self, memory: &'m M, length: usize) -> &'m [u8];

    /// The engine is done with `memory`: its MSDU was copied into the
    /// port's buffer, refused, or lost to the data, as the events told.
    fn home(&mut self, memory: M);

    /// What the network takes of received frames now. The value is read
    /// once a round and spent a delivery at a time; while the network holds
    /// a lent unit, the binding counts it against its lend limit, which
    /// leaves the ring its reserve.
    fn room(&self) -> Room;

    /// A received unit lent in place: its one Ethernet frame is `frame`.
    /// It comes home when the network drops it.
    fn lent(&mut self, permit: LendPermit, unit: L, frame: EthernetSpan);

    /// A received MSDU's Ethernet frame, to copy into the network's
    /// storage now: its unit goes back to the ring after the call.
    fn copied(&mut self, permit: CopyPermit, frame: &[u8]);
}

/// The rate policy the engine asks a publication's rates of and teaches
/// each end. A generic parameter of its sections, so its set is closed.
pub trait Rates<'id, K> {
    /// The plan of a single MPDU of a publication's `plan`, asked at each
    /// publication (its stage) and settlement (its transmissions); `None`
    /// when the policy gives none now, and the frame waits in its list until
    /// a plan, its lifetime or its link's end.
    fn single<const PEERS: usize>(
        &mut self,
        plan: PpduPlan<PEERS>,
    ) -> Option<RetryPlan<PortRate<'id, K>>>;

    /// The rates of an aggregate of a publication's `plan`; `None` when the
    /// policy sends no aggregate now, and the list's head goes as a single
    /// MPDU. The answer may stay unused, and being asked changes nothing in
    /// the policy ([`PlanRates::aggregate`]).
    fn aggregate<const PEERS: usize>(
        &mut self,
        plan: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'id, K>>;

    /// What an end of `peer`'s data teaches.
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        lesson: RateLesson<A, B, D>,
        now: Instant,
    );
}

/// The policy's rates, as the plane asks them.
struct Planned<'a, R>(&'a mut R);

impl<'id, K, R: Rates<'id, K>, const PEERS: usize> PlanRates<'id, K, PEERS> for Planned<'_, R> {
    fn single(&mut self, plan: PpduPlan<PEERS>) -> Option<RetryPlan<PortRate<'id, K>>> {
        self.0.single(plan)
    }

    fn aggregate(&mut self, plan: PpduPlan<PEERS>) -> Option<AggregateRates<'id, K>> {
        self.0.aggregate(plan)
    }
}

/// The sink of a port's service: the TBTT goes to the controller.
struct Tbtt<'a, 'id, C> {
    told: &'a mut C,
    brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

impl<'a, 'id, C> Tbtt<'a, 'id, C> {
    const fn of(told: &'a mut C) -> Self {
        Self {
            told,
            brand: PhantomData,
        }
    }
}

impl<'id, C: Told<'id>> PortSink for Tbtt<'_, 'id, C> {
    fn tbtt(&mut self, event: TbttEvent) {
        self.told.tbtt(event);
    }
}

/// What the engine tells the interface's controller in a section, handed
/// over at once: the pump's end of the controller.
pub trait Told<'id> {
    /// The port served a TBTT of the station's schedule.
    fn tbtt(&mut self, event: TbttEvent);

    /// The gate's closing ended: the gate is shut.
    fn gate_closed(&mut self);

    /// A key's write that waited for the air is written.
    fn key_ended(&mut self, end: KeyEnd);

    /// The receive agreements owe `peer` a reply (an ADDBA Response or a
    /// DELBA): its linked peer's `rx_reply` holds it.
    fn reply_owed<const PEERS: usize>(&mut self, peer: Peer<PEERS>);

    /// A received management frame or EAPOL of `peer` (`None`: of no linked
    /// peer), read in place inside the round: it goes back to the ring
    /// after the call. A Block Ack Action among them is verified by the
    /// controller, which hands a receive agreement's back
    /// (`LinkedPeer::verified_action`).
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        peer: Option<Peer<PEERS>>,
        frame: &Received<'_, M>,
    );

    /// What an access point hears of its clients, before the frame that says
    /// it goes its own way. A station's engine tells none.
    fn client<const PEERS: usize>(&mut self, event: ClientEvent<PEERS>);

    /// The TID `peer`'s link named ([`UnnamedTids::name`]) has nothing in
    /// the port's places: `number` is the one its next data MPDU carries,
    /// for an ADDBA Request's Starting Sequence Number (IEEE Std
    /// 802.11-2020, 9.4.1.13).
    fn tid_named<const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        tid: WmmUserPriority,
        number: SequenceNumber,
    );
}

/// What an access point's controller is told of a client from the frames the
/// ring gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientEvent<const PEERS: usize> {
    /// The client said whether it listens: with its first frame, and as it
    /// changes.
    Power(Peer<PEERS>, StaPowerManagement),
    /// The client asked for one frame, by the identifier it says is its own.
    Polled(Peer<PEERS>, AssociationId),
    /// Data or a PS-Poll came from an address that has no link.
    Stranger(IndividualAddress),
}

/// What one section is lent: the port, the network's end, the rate policy,
/// the events' sink, the controller's end, the source of the backoff draws
/// and the section's one instant.
pub struct Turn<'t, P, N, R, E, C, D> {
    pub port: &'t mut P,
    pub network: &'t mut N,
    pub rates: &'t mut R,
    pub events: &'t mut E,
    pub told: &'t mut C,
    /// The source each chain's start draws its backoff of
    /// ([`BackoffSource`]).
    pub draws: &'t mut D,
    pub now: Instant,
}

/// A peer of an engine of `PEERS`: an index of its table, checked when it
/// is made, the one check of a peer's number.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Peer<const PEERS: usize>(Index<PEERS>);

impl<const PEERS: usize> Peer<PEERS> {
    /// The peer at `index`, when the table has it.
    pub const fn new(index: u8) -> Option<Self> {
        match Index::try_from_byte(index) {
            Some(index) => Some(Self(index)),
            None => None,
        }
    }

    /// Its number, as the controller names it.
    pub const fn to_u8(self) -> u8 {
        self.0.to_u8()
    }

    /// The peer at a table's `index`.
    pub(crate) const fn of_index(index: Index<PEERS>) -> Self {
        Self(index)
    }

    /// Every peer, in their order.
    pub(crate) fn every() -> impl Iterator<Item = Self> {
        Index::every().into_iter().map(Self)
    }

    /// Its entry of a table of the peers.
    pub(crate) fn read<T: Copy>(self, table: &[T; PEERS]) -> T {
        self.0.read(table)
    }

    pub(crate) fn entry<T>(self, table: &[T; PEERS]) -> &T {
        self.0.entry(table)
    }

    pub(crate) fn slot<T>(self, table: &mut [T; PEERS]) -> &mut T {
        self.0.slot(table)
    }
}

/// A station's one peer: its access point.
pub const ACCESS_POINT: Peer<1> = Peer(Index::FIRST);

/// The link's numbers have no space of that kind: a link without QoS has
/// no TID spaces (its peer did not negotiate QoS).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoSpace;

mod sealed {
    pub trait Sealed {}
}

/// The layout of a station alone: what a station's engine runs on.
pub type StationLayout<const GROUPS: usize, const AGREEMENTS: usize> =
    <Aggregating as Form>::Layout<1, GROUPS, AGREEMENTS>;

/// The layout of an access point of `PEERS` clients alone, a pairwise key
/// place a client: what an access point's engine runs on.
pub type AccessPointLayout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    <Singles as Form>::Layout<PEERS, GROUPS, AGREEMENTS>;

/// How an interface's data goes: a closed set, a form a role.
pub trait Form: sealed::Sealed {
    /// The role of the interface whose data goes so.
    type Role: InterfaceRole;
    /// What an interface of the form has while its data flows.
    type Run: Copy;
    /// The interface's pairwise key places as the form holds them, a place
    /// a peer, built once for the installation's life.
    type Keys<'id, T, const PEERS: usize>: KeyPlaces<'id, T, PEERS>;
    /// The rights of the form's layout, its interface's bundle of a
    /// pairwise place a peer, which the engine's places are built of
    /// ([`Engine::place`]).
    type Rights<'id, const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize>;
    /// The layout of an installation of this form's one interface.
    type Layout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize>;
}

/// A station's data.
#[derive(Debug)]
pub struct Aggregating;

/// An access point's data.
#[derive(Debug)]
pub struct Singles;

impl sealed::Sealed for Aggregating {}
impl sealed::Sealed for Singles {}

impl Form for Aggregating {
    type Role = StationRole;
    type Run = ();
    type Keys<'id, T, const PEERS: usize> = StationKey<'id, T>;
    type Rights<'id, const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
        InterfaceRights<'id, StationRole, PEERS, GROUPS, AGREEMENTS>;
    type Layout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
        RadioLayout<(InterfaceLayout<StationRole, PEERS, GROUPS, AGREEMENTS>,)>;
}

impl Form for Singles {
    type Role = AccessPointRole;
    /// Its own address, its BSSID.
    type Run = IndividualAddress;
    type Keys<'id, T, const PEERS: usize> = ApKeys<'id, PEERS>;
    type Rights<'id, const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
        InterfaceRights<'id, AccessPointRole, PEERS, GROUPS, AGREEMENTS>;
    type Layout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
        RadioLayout<(InterfaceLayout<AccessPointRole, PEERS, GROUPS, AGREEMENTS>,)>;
}

/// A station's link to its access point, as its controller links it: the
/// plane's data state, the port's link its frames are laid for, and the
/// link's transmit numbers.
pub struct StationLink<K, L> {
    pub data: DataLink<K>,
    pub port: L,
    pub numbers: TxNumbers,
}

/// An access point's link to one client, as its controller links it: the
/// plane's data state, the port's link its frames are laid for, and the
/// link's transmit numbers. Its data is open: protection comes with the
/// access point's keys, and a link that asks for it has its MSDUs refused
/// ([`IntakeRefusal::NoKey`]).
pub struct ClientLink<L> {
    pub data: PeerLink,
    pub port: L,
    pub numbers: TxNumbers,
}

/// What the controller was last told of a client's power state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PowerTold {
    /// Nothing: no frame of the client's came on this link.
    Nothing,
    Said(StaPowerManagement),
}

/// The station's pairwise key: the contract's place, which holds what the
/// engine keeps of the key exactly while the port's key is installed, and
/// the write that waits for the air.
pub struct StationKey<'id, T> {
    place: PortKeyPlace<'id, StationRole, LinkKey<T>>,
    write: KeyWrite<T>,
}

/// What the engine keeps of an installed pairwise key, in the key's place:
/// it begins and ends with the installation, so a frame is counted against
/// no key but the one installed.
struct LinkKey<T> {
    /// The link's transmit key of packet numbers `T`.
    transmit: T,
    /// The highest packet number taken as received, a lane a TID (IEEE Std
    /// 802.11-2020, 12.5.3.4.4).
    receive: CcmpRxReplayState,
}

/// The key write the station's key waits for: the engine's own wait for
/// the frames written under the installed key to end. A key is written
/// only while nothing protected is on the air.
enum KeyWrite<T> {
    /// Nothing waits.
    Quiet,
    /// This key is installed once the air is quiet, into the empty place.
    Install(NewKey<T>),
    /// The installed key is removed once the air is quiet.
    Removal,
}

/// What the engine keeps of an installed group key, in the key's place.
pub struct GroupKey {
    /// The key ID its frames name.
    key_id: GroupKeyId,
    /// The highest packet number taken as received, a lane a TID.
    receive: CcmpRxReplayState,
}

/// A key's air, as the intake reads it.
pub enum KeyAir<'a, T> {
    /// No write waits: the intake goes, protected with the link's transmit
    /// key while the port's key is installed.
    Quiet(Option<&'a mut T>),
    /// An installation or a removal waits for the air: nothing goes.
    Waits,
}

/// An access point's pairwise key places, a place a client, all empty:
/// the engine holds them idle, the clients' keys being its controller's
/// (step 16 of the plan installs them through the engine).
pub struct ApKeys<'id, const PEERS: usize>([PairwiseSlot<'id, AccessPointRole>; PEERS]);

mod keys_sealed {
    /// The key places of this crate's forms.
    pub trait Sealed {}
}

impl<T> keys_sealed::Sealed for StationKey<'_, T> {}
impl<const PEERS: usize> keys_sealed::Sealed for ApKeys<'_, PEERS> {}

/// Whether an interface's key write waits for the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyWriteIs {
    /// No write waits.
    Quiet,
    /// An installation or a removal waits for the air.
    Waits,
}

/// What an interface's pairwise key places are, as its form holds them,
/// with the write that waits for the air: a closed set. An access point's
/// places wait for nothing.
pub trait KeyPlaces<'id, T, const PEERS: usize>: keys_sealed::Sealed {
    /// `peer`'s key as the intake reads it: with its transmit key while the
    /// port's is installed, or a write that waits for the air.
    fn air(&mut self, peer: Peer<PEERS>) -> KeyAir<'_, T>;

    /// Whether a write of `peer`'s key waits for the air: its data waits
    /// until it is written.
    fn write_is(&self, peer: Peer<PEERS>) -> KeyWriteIs;

    /// The radio stopped: each place rests empty, the link's transmit key
    /// with its installed key, and a write that waited is dropped. The
    /// data's stop writes nothing here: stopped data writes no key and
    /// tells no key's end, the stop being the end of every key of the run,
    /// which the controller forgets at its own end of it; the port's key
    /// stays installed until the radio's stop.
    fn rest(&mut self, stopped: &Stopped<'id>);

    /// The places, as the search that merges equal states names them.
    #[cfg(test)]
    fn describe(&self) -> std::string::String;
}

/// A station has one peer, whose key this is.
impl<'id, T, const PEERS: usize> KeyPlaces<'id, T, PEERS> for StationKey<'id, T> {
    fn air(&mut self, _peer: Peer<PEERS>) -> KeyAir<'_, T> {
        match self.write {
            KeyWrite::Quiet => KeyAir::Quiet(self.place.live_mut().map(|key| &mut key.transmit)),
            KeyWrite::Install(_) | KeyWrite::Removal => KeyAir::Waits,
        }
    }

    fn write_is(&self, _peer: Peer<PEERS>) -> KeyWriteIs {
        match self.write {
            KeyWrite::Quiet => KeyWriteIs::Quiet,
            KeyWrite::Install(_) | KeyWrite::Removal => KeyWriteIs::Waits,
        }
    }

    fn rest(&mut self, stopped: &Stopped<'id>) {
        self.write = KeyWrite::Quiet;
        self.place.rest(stopped, |_key| {});
    }

    #[cfg(test)]
    fn describe(&self) -> std::string::String {
        let write = match &self.write {
            KeyWrite::Quiet => "quiet",
            KeyWrite::Install(_) => "installing",
            KeyWrite::Removal => "removing",
        };
        let mut name = std::format!("{write} {:?}", self.place.is());
        if let Some(key) = self.place.live() {
            name.push_str(&taken_lanes(&key.receive));
        }
        name
    }
}

impl<'id, T> StationKey<'id, T> {
    /// The empty key of `slot`.
    const fn new(slot: PairwiseSlot<'id, StationRole>) -> Self {
        Self {
            place: PortKeyPlace::new(slot),
            write: KeyWrite::Quiet,
        }
    }

    /// Write what waits through `port`, the air being quiet: what ended,
    /// for the controller; `None` when nothing waited.
    fn write<P: LinkCommands<'id>>(&mut self, port: &mut P) -> Option<KeyEnd> {
        match core::mem::replace(&mut self.write, KeyWrite::Quiet) {
            KeyWrite::Quiet => None,
            KeyWrite::Install(NewKey {
                peer,
                key,
                spp,
                transmit,
            }) => {
                // An installation is asked of an empty place's view alone,
                // and nothing is written while it waits: the place is empty.
                let KeyNow::Empty(empty) = self.place.now() else {
                    return None;
                };
                // A new key was used for nothing yet: every lane begins at
                // zero, the number no frame carries.
                let live = LinkKey {
                    transmit,
                    receive: CcmpRxReplayState::new(CcmpPacketNumber::ZERO),
                };
                empty.install(port, peer, &key, spp, live);
                Some(KeyEnd::Installed)
            }
            KeyWrite::Removal => {
                // The removal writes the empty slot in the place; the empty
                // view it answers is the place's, read again at its next
                // write.
                if let KeyNow::Installed(live) = self.place.now() {
                    live.remove(port, |_old| {});
                }
                Some(KeyEnd::Removed)
            }
        }
    }

    /// The receive frontiers of the installed key; none without one, and
    /// none from its removal's asking on: its frames are refused though the
    /// port still decrypts them.
    fn received(&mut self) -> Option<&mut CcmpRxReplayState> {
        match self.write {
            KeyWrite::Quiet | KeyWrite::Install(_) => {
                self.place.live_mut().map(|key| &mut key.receive)
            }
            KeyWrite::Removal => None,
        }
    }

    /// The link ends: an installed key is removed once the air is quiet, a
    /// key that waited to be installed is not. An empty place with nothing
    /// waiting is left as it is.
    fn end(&mut self) {
        match (&self.write, self.place.is()) {
            (KeyWrite::Quiet, KeyIs::Empty) => {}
            _ => self.write = KeyWrite::Removal,
        }
    }
}

impl<'id, T, const PEERS: usize> KeyPlaces<'id, T, PEERS> for ApKeys<'id, PEERS> {
    fn air(&mut self, _peer: Peer<PEERS>) -> KeyAir<'_, T> {
        KeyAir::Quiet(None)
    }

    fn write_is(&self, _peer: Peer<PEERS>) -> KeyWriteIs {
        KeyWriteIs::Quiet
    }

    /// Nothing is installed: the places are empty.
    fn rest(&mut self, _stopped: &Stopped<'id>) {}

    #[cfg(test)]
    fn describe(&self) -> std::string::String {
        "idle".into()
    }
}

/// A key the controller installs: the port's entry (its peer, the key and
/// the association's SPP A-MSDU decision) and the link's transmit key of
/// packet numbers.
pub struct NewKey<T> {
    pub peer: IndividualAddress,
    pub key: Ccmp128Key,
    pub spp: Spp,
    pub transmit: T,
}

/// The owners the receive agreements hold: the port's slots and running
/// agreements, and the handles of the units the reorder retains.
pub struct EngineAgreements<'id, I, K>(PhantomData<(Brand<'id>, Of<I>, K)>);

/// The interface a type is of.
type Of<I> = fn() -> I;

/// The port's link of a peer of form `F` over port `P`.
type LinkOf<P, F> = <P as TxTypes>::Link<<F as Form>::Role>;

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = fn(&'id ()) -> &'id ();

impl<'id, I: InterfaceRole, K: Ieee80211Capabilities> RxBlockAckTypes
    for EngineAgreements<'id, I, K>
{
    type Frame = UnitHandle<'id>;
    type Caps = K;
}

/// The receive agreements of the data: `AGREEMENTS` banks, each the port's
/// slot's place, for the agreements of `PEERS` peers, and a cell for each
/// place a port may have, since every unit the reorder retains is in one.
type Agreements<'id, I, K, const PEERS: usize, const AGREEMENTS: usize, const WINDOW: usize> =
    RxBlockAckStorage<'id, I, EngineAgreements<'id, I, K>, PEERS, AGREEMENTS, PLACES, WINDOW>;

/// The radio's and the interface's places and parts, built once for the
/// installation's life: they stay while the data flows and while it is
/// stopped, and rest at each radio's stop.
struct Places<
    'id,
    F: Form,
    P: oer_protocols_ieee80211_contracts_lower_mac::PortBase<'id>,
    T,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> {
    /// The data plane: the BSS and each peer's link.
    plane: DataPlane<P::Caps, PEERS>,
    /// The installation's transmit gate, whose state lies here alone.
    gate: TransmitGate<'id>,
    /// The pairwise key places, with the write that waits for the air.
    keys: F::Keys<'id, T, PEERS>,
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID; an access point's stay empty
    /// until step 16 installs its keys through the engine.
    groups: [GroupPlace<'id, F::Role, GroupKey>; GROUPS],
    /// The peers' receive agreements and the reorder.
    agreements: Agreements<'id, F::Role, P::Caps, PEERS, AGREEMENTS, WINDOW>,
    /// The received units the engine holds for the network.
    receive: Receive<'id>,
    /// The interface's receive rule's place, off: the engine holds it idle,
    /// its controller asks for its rule (step 16 sets it through the
    /// engine).
    rule: RulePlace<'id, F::Role>,
}

impl<
    'id,
    F: Form,
    P: oer_protocols_ieee80211_contracts_lower_mac::PortBase<'id>,
    T,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Places<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, WINDOW>
{
    /// The places of `plane`, the pairwise key places `keys`, the
    /// group slots, the receive agreements, the receive rule, the gate and
    /// the receive half.
    fn new(
        plane: DataPlane<P::Caps, PEERS>,
        keys: F::Keys<'id, T, PEERS>,
        groups: [GroupSlot<'id, F::Role>; GROUPS],
        agreements: Agreements<'id, F::Role, P::Caps, PEERS, AGREEMENTS, WINDOW>,
        rule: ReceiveOff<'id, F::Role>,
        gate: TransmitGate<'id>,
        receive: Receive<'id>,
    ) -> Self {
        Self {
            plane,
            gate,
            keys,
            groups: groups.map(GroupPlace::new),
            agreements,
            receive,
            rule: RulePlace::new(rule),
        }
    }
}

/// The data's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Data<R> {
    /// The data is stopped: nothing is laid or published, and what the run
    /// wrote stays until the radio's stop.
    Stopped,
    /// The places rest, as before the first run.
    Rested,
    /// The data flows, of an interface with `R`.
    Flowing(R),
}

/// Whether a link's data goes, as its controller says: at the link's making,
/// and at each hold and release of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carrying {
    /// Its data goes.
    Carrying,
    /// Its data waits, and what the peer sends of it is refused.
    Held,
}

/// A link's [`Carrying`], and since when it is held: of the links with a frame
/// laid the one held longest gives a buffer that another's data needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Carriage {
    Carrying,
    Held { since: Instant },
}

impl Carriage {
    const fn new(carrying: Carrying, now: Instant) -> Self {
        match carrying {
            Carrying::Carrying => Self::Carrying,
            Carrying::Held => Self::Held { since: now },
        }
    }

    const fn is(self) -> Carrying {
        match self {
            Self::Carrying => Carrying::Carrying,
            Self::Held { .. } => Carrying::Held,
        }
    }

    /// Hold it from `now` on, or as long as it is held already.
    const fn hold(&mut self, now: Instant) {
        if let Self::Carrying = self {
            *self = Self::Held { since: now };
        }
    }
}

/// Whether a TID's intake is held for a number the controller names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Hold {
    Nothing,
    /// The TID was named: its number is told once the port's places hold
    /// nothing of it, so nothing of it is below the number.
    Draining(WmmUserPriority),
    /// Its number was told: it waits for the agreement's start on it, or
    /// for the controller's release.
    Named(WmmUserPriority, SequenceNumber),
}

impl Hold {
    /// The TID whose intake waits.
    const fn tid(self) -> Option<WmmUserPriority> {
        match self {
            Self::Nothing => None,
            Self::Draining(tid) | Self::Named(tid, _) => Some(tid),
        }
    }
}

/// A linked peer: its link and its state.
struct Linked<L> {
    /// The port's link its frames are laid for.
    port: L,
    /// The link's transmit numbers.
    numbers: TxNumbers,
    carriage: Carriage,
    hold: Hold,
    /// The last frame accepted from the peer in each of its sequence
    /// spaces: a link's, so a new link remembers nothing of the last.
    accepted: RxDuplicateFilter,
    /// When a frame of it last came, or its link was made.
    heard: Instant,
    /// What its frames said of its power state.
    told: PowerTold,
}

/// One entry of the peer table.
enum Entry<L> {
    Free,
    Linked(Linked<L>),
}

/// The sooner of two rests: a round before any wake, else the earlier
/// instant, a wake with none being the latest.
fn earliest(first: Rest, second: Rest) -> Rest {
    match (first, second) {
        (Rest::Round, _) | (_, Rest::Round) => Rest::Round,
        (Rest::Wake(Some(a)), Rest::Wake(Some(b))) => Rest::Wake(Some(a.min(b))),
        (Rest::Wake(Some(at)), Rest::Wake(None)) | (Rest::Wake(None), Rest::Wake(Some(at))) => {
            Rest::Wake(Some(at))
        }
        (Rest::Wake(None), Rest::Wake(None)) => Rest::Wake(None),
    }
}

/// What is wrong with an engine over `staging` places with the receive
/// window `window` under a capability of `max_window`, if anything: a port
/// stages into at most the contract's places; the window is 1 to the
/// capability; the reorder's frames (the window) leave a staging place free.
const fn engine_refusal(staging: usize, window: usize, max_window: u16) -> Option<&'static str> {
    if staging > PLACES {
        Some("a port stages into at most the contract's PLACES")
    } else if window == 0 || window > max_window as usize {
        Some("the receive window is 1 to the capabilities' rx_block_ack_max_window")
    } else if window >= staging {
        Some("the receive window is below the port's staging places: WINDOW < STAGING")
    } else {
        None
    }
}

/// The receive half's policy values, the composition's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceivePolicy {
    /// How long a data unit may wait for the network, from the moment it
    /// began to wait.
    pub late: Duration,
    /// How long a receive agreement's reorder holds a hole open before it
    /// gives the missing frames up.
    pub gap: Duration,
    /// How many receive agreements one peer may have at once: the banks are
    /// all the peers'.
    pub agreements: BankShare,
    /// The most units the port's ring holds, which the composition builds
    /// it of: what a key's removal reads at most.
    pub ring: RingUnits,
    /// How long an MSDU in fragments may take from its first to its last
    /// (dot11MaxReceiveLifetime, IEEE Std 802.11-2020, 10.5).
    pub reassembly: Duration,
}

/// How many received units a port's ring holds at most, one at least.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RingUnits(NonZeroU8);

impl RingUnits {
    /// A ring of `UNITS`.
    pub const fn constant<const UNITS: u8>() -> Self {
        Self(
            const {
                match NonZeroU8::new(UNITS) {
                    Some(units) => units,
                    None => panic!("a ring holds a unit at least"),
                }
            },
        )
    }
}

/// The units of one moment that may still lie in the port's ring, one at
/// least: a bound, since the ring says no more than whether it is empty.
///
/// A round takes one unit of the ring at least, staged or dropped by the
/// port, since a place is free at each round's close (the pressure rule
/// keeps one); and the ring gives its units in the order they came. So after
/// as many units as it holds, or as many rounds, nothing of that moment is
/// in it, however busy the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Backlog(NonZeroUsize);

impl Backlog {
    /// Of this moment: what a ring holds at most.
    fn of(ring: RingUnits) -> Self {
        Self(NonZeroUsize::from(ring.0))
    }

    /// What is left after a round that staged `staged` units and left the
    /// ring as `ring` says; `None` when nothing is.
    fn after(self, staged: usize, ring: Ring) -> Option<Self> {
        match ring {
            Ring::Empty => None,
            Ring::Holds => NonZeroUsize::new(self.0.get().saturating_sub(staged.max(1))).map(Self),
        }
    }
}

/// The engine of one interface: `PEERS` peers, a pool of `POOL` MSDUs of
/// the network's handles `M`, its interface's rights of a layout of a
/// pairwise key place a peer, `GROUPS` group key slots and `AGREEMENTS`
/// receive agreements, a port of `FRAMES` transmit buffers of `BYTES`
/// octets, and the receive window `WINDOW` (16 unless the composition names another, from 1
/// to the port's `rx_block_ack_max_window`; the reorder holds a window of
/// frames, `WINDOW < STAGING`).
pub struct Engine<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    /// The MSDUs a section takes at most.
    budget: u8,
    /// The most units the port's ring holds.
    ring: RingUnits,
    /// The places, built once.
    places: Places<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, WINDOW>,
    data: Data<F::Run>,
    /// Linked only while the data flows: a stop ends every link.
    entries: [Entry<LinkOf<P, F>>; PEERS],
    queues: TxQueues<M, POOL, PEERS>,
    /// The relations were checked: no engine is built without them.
    _fits: EngineFits,
}

/// The proof that an engine's relations hold, of no size: made only by
/// [`Engine::GEOMETRY`], and held by every engine.
#[derive(Clone, Copy, Debug)]
pub struct EngineFits(());

/// The seal of the forms' halves: only this crate makes one, so only the
/// engine's sections call them.
#[derive(Debug)]
pub struct Seal(());

/// The form-specific half of the sections, which only the engine calls
/// ([`Seal`]).
pub trait Sections<
    'id,
    P: oer_protocols_ieee80211_contracts_lower_mac::DataPlanePort<'id>,
    M,
    const PEERS: usize,
>
{
    /// The rights of the form's layout: its interface's.
    type Rights;
    /// The role of the engine's one interface.
    type Role: InterfaceRole;
    /// The link's transmit key.
    type Key: TxKey;

    /// The peer an MSDU goes to, or why it is refused.
    ///
    /// # Errors
    ///
    /// It names nobody that is linked.
    fn receiver<N: Network<M, P::Lent>>(
        &self,
        _seal: Seal,
        network: &N,
        memory: &M,
    ) -> Result<Peer<PEERS>, IntakeRefusal>;

    /// Write the key that waits, once nothing protected is on the air:
    /// what ended, for the controller; `None` while it waits, or when
    /// nothing waits.
    fn write_key(&mut self, _seal: Seal, port: &mut P) -> Option<(Peer<PEERS>, KeyEnd)>;

    /// `peer`'s link ended: its group keys are removed, its pairwise key's
    /// removal is asked for.
    fn end_keys(&mut self, _seal: Seal, peer: Peer<PEERS>, port: &mut P) -> GroupKeys;

    /// One receive round over the port, the form's links naming a frame's
    /// peer, as `flow` says: a stopping round takes nothing and sends back
    /// what waits. A Block Ack Action of a peer the controller `verified` is
    /// offered to the agreements first.
    fn receive_round<N: Network<M, P::Lent>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        _seal: Seal,
        flow: Flow,
        verified: Option<(Peer<PEERS>, BlockAckAction)>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded;
}

/// The engine type of a handle's methods.
macro_rules! engine {
    () => {
        Engine<'id, P, F, T, PEERS, POOL, GROUPS, AGREEMENTS, M, BYTES, FRAMES, WINDOW>
    };
}

/// A station's engine type.
macro_rules! station {
    () => {
        Engine<'id, P, Aggregating, T, 1, POOL, GROUPS, AGREEMENTS, M, BYTES, FRAMES, WINDOW>
    };
}

/// An access point's engine type.
macro_rules! access_point {
    () => {
        Engine<'id, P, Singles, T, PEERS, POOL, GROUPS, AGREEMENTS, M, BYTES, FRAMES, WINDOW>
    };
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
{
    /// The engine's relations, checked where it is built: a port stages
    /// into at most the contract's places; the receive window is 1 to the
    /// port's `rx_block_ack_max_window`, and the reorder's frames (the
    /// window) leave a staging place free (`WINDOW <= FRAMES < STAGING`).
    pub const GEOMETRY: EngineFits = {
        if let Some(refusal) =
            engine_refusal(P::STAGING, WINDOW, P::Caps::CAPS.rx_block_ack_max_window)
        {
            panic!("{}", refusal);
        }
        EngineFits(())
    };

    /// The engine of stopped data written into `slot`, taking at most
    /// `budget` MSDUs a section (at least one), with its `places` and the
    /// proof that their queues are closed. Each form's `place` builds them
    /// of its layout's rights.
    fn assemble<'s>(
        slot: &'s mut MaybeUninit<Self>,
        budget: u8,
        ring: RingUnits,
        places: Places<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, WINDOW>,
    ) -> &'s mut Self {
        slot.write(Self {
            budget: if budget == 0 { 1 } else { budget },
            ring,
            places,
            data: Data::Rested,
            entries: [const { Entry::Free }; PEERS],
            queues: TxQueues::new(),
            _fits: Self::GEOMETRY,
        })
    }

    /// The data's place: what it is now, and the transitions it offers.
    pub fn data(&mut self) -> DataPlace<'_, Self> {
        match self.data {
            Data::Stopped => DataPlace::Stopped(StoppedData(self)),
            Data::Rested => DataPlace::Rested(RestedData(self)),
            Data::Flowing(_) => DataPlace::Flowing(FlowingData(self)),
        }
    }

    /// `peer`'s linked entry. Its callers are the views of a linked peer
    /// (`LinkedPeer`, `DrainingTid`, `NamedTid`), made only by
    /// `FlowingData::peer` on flowing data with that entry linked, and
    /// holding the engine by `&mut`: neither the data nor the entry
    /// changes while one lives, so the data is not asked again.
    ///
    /// The entry's `Option` stays: the entry is a sum the engine holds, and
    /// the view reaches it through the whole engine, whose methods (the
    /// receive round, the intake) take it by `&mut self`. Narrowing it in
    /// the type needs the view to hold the linked entry beside the rest of
    /// the engine, a split of the engine's place the methods do not admit.
    /// A free entry here is a contract between this module's views and
    /// its table, not a refusal: its callers do nothing.
    fn linked_mut(&mut self, peer: Peer<PEERS>) -> Option<&mut Linked<LinkOf<P, F>>> {
        match peer.slot(&mut self.entries) {
            Entry::Linked(linked) => Some(linked),
            Entry::Free => None,
        }
    }

    /// The places, while the data flows.
    const fn running_mut(
        &mut self,
    ) -> Option<&mut Places<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, WINDOW>> {
        match self.data {
            Data::Flowing(_) => Some(&mut self.places),
            Data::Stopped | Data::Rested => None,
        }
    }

    /// The receive refusals counted so far, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_refusals(&self) -> RxRefusals {
        self.places.receive.refusals()
    }

    /// The received units the engine holds: waiting for the network, and
    /// retained by the reorder, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_held(&mut self) -> (usize, usize) {
        (
            self.places.receive.waiting(),
            self.places.agreements.retained(),
        )
    }

    /// The MSDUs the queues hold.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.queues.count()
    }
}

/// The group keys a link's end removed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupKeys {
    /// None was installed.
    None,
    Removed,
}

/// How a key's write ended, as the controller is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyEnd {
    /// The key is installed: protected data goes under it.
    Installed,
    /// The installed key is removed ([`InstalledKey::remove`]): the slot is
    /// empty.
    Removed,
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
where
    Self: Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The network has MSDUs.
    pub fn offered<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.intake(turn)
    }

    /// The pump's turn: a round a section owed, or a deadline.
    pub fn round<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let places = self.advance_places(turn);
        earliest(places, self.intake(turn))
    }

    /// The port's transmit facts: each chain's end, then
    /// the places' waits, then the intake.
    pub fn transmitted<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.ended(facts, tbtt, turn);
        let places = self.advance_places(turn);
        earliest(places, self.intake(turn))
    }

    /// The ring has units: one receive round.
    pub fn received<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// The network gave lent units back: one receive round, which takes
    /// them first.
    pub fn returned<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// A receive wake's instant: the pressure episode's bound or the ring's
    /// continuation. One receive round.
    pub fn due<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// End `peer`'s link: its queued MSDUs go home, its entry is free.
    fn unlink<N: Network<M, P::Lent>, R, E: EventSink<DataEvent>, C, D: BackoffSource>(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        while let Some(msdu) = self.queues.pop_peer(peer) {
            report(turn.events, || DataEvent::DataLost(DataLoss::LeftBehind));
            turn.network.home(msdu.memory);
        }
        // Its accounts start anew at its next link (`link`): what is still
        // on the air charges them after this.
        self.forget_fragments(peer);
        // A chain on the air settles at its end, its frames leaving without
        // a lesson.
        self.places.plane.stop(peer, turn.port, turn.events);
        *peer.slot(&mut self.entries) = Entry::Free;
        // What it had in the port gave its places.
        self.queues.unblock();
    }

    /// Link the free `peer`: the plane holds `data`, a copy once an
    /// association, its entry the port's link and the numbers.
    fn link<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        peer: Peer<PEERS>,
        data: PeerLink,
        port: LinkOf<P, F>,
        numbers: TxNumbers,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let ampdu = turn.port.ampdu_capabilities();
        self.places.plane.link(peer, data, ampdu);
        *peer.slot(&mut self.entries) = Entry::Linked(Linked {
            port,
            numbers,
            carriage: Carriage::new(carrying, turn.now),
            hold: Hold::Nothing,
            accepted: RxDuplicateFilter::new(),
            heard: turn.now,
            told: PowerTold::Nothing,
        });
        // The peer's accounts start anew: what was on the air when its last
        // link ended charged them after the unlink.
        self.queues.reset_peer(peer);
        self.intake(turn)
    }

    /// End `peer`'s receive agreements: what they retain goes back
    /// undelivered. Its caller opens a receive round after it.
    fn end_agreements<N, R, E, C, D>(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        let Places {
            receive,
            agreements,
            ..
        } = &mut self.places;
        receive.end_agreements(turn.port, agreements, peer, turn.now);
    }

    /// What the network offers, into the queues while the pool has room;
    /// what has no link goes back at once. Whether it moved anything.
    ///
    /// Longest run: `POOL` takes a turn. Every take, queued or refused,
    /// counts against `drawn`, which the turn's passes share: a refused
    /// MSDU takes no place, and the network may offer again at once what
    /// it was handed home. What it still offers at the bound stays with it,
    /// and the turn answers `Rest::Round` (`intake`).
    fn drain<N: Network<M, P::Lent>, R, E: EventSink<DataEvent>, C, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        drawn: &mut usize,
    ) -> bool {
        let mut moved = false;
        while *drawn < POOL && self.queues.has_room() {
            let Some(memory) = turn.network.take() else {
                break;
            };
            *drawn = drawn.saturating_add(1);
            moved = true;
            match self.route(turn.network, &memory) {
                Ok(queue) => {
                    let length = turn.network.length(&memory);
                    let priority = turn.network.priority(&memory);
                    if let Err(memory) = self.queues.push_parts(queue, memory, length, priority) {
                        // The pool had room: this does not happen.
                        report(turn.events, || DataEvent::DataLost(DataLoss::Overflow));
                        turn.network.home(memory);
                    }
                }
                Err(reason) => {
                    report(turn.events, || DataEvent::MsduRefused(reason));
                    turn.network.home(memory);
                }
            }
        }
        moved
    }

    /// The queue an MSDU goes into, or why it is refused.
    fn route<N: Network<M, P::Lent>>(
        &self,
        network: &N,
        memory: &M,
    ) -> Result<QueueId<PEERS>, IntakeRefusal> {
        let Data::Flowing(_) = self.data else {
            return Err(IntakeRefusal::NoLink);
        };
        let peer = self.receiver(Seal(()), network, memory)?;
        let plane = &self.places.plane;
        if plane.link_of(peer).is_none() {
            return Err(IntakeRefusal::NoLink);
        }
        plane
            .tid(peer, network.priority(memory))
            .map(|tid| QueueId::new(peer, tid))
            .ok_or(IntakeRefusal::NoAdmittedAccessCategory)
    }

    /// What `peer` began in fragments goes on with nothing: its link ends, or
    /// its key is removed. An installation needs no such call: what began
    /// while no key was installed has unprotected parts alone, with which no
    /// protected one goes on.
    fn forget_fragments(&mut self, peer: Peer<PEERS>) {
        if let Some(link) = self.places.plane.link_of(peer) {
            self.places.receive.forget_fragments(link.header.receiver());
        }
    }

    /// A receive round of flowing data; stopped data reads nothing, the
    /// ring's units being the port's until its stop.
    fn receive_flowing<N: Network<M, P::Lent>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        match self.data {
            Data::Flowing(_) => self.receive_round(Seal(()), Flow::Flowing, None, turn).rest,
            Data::Stopped | Data::Rested => Rest::Wake(None),
        }
    }

    /// A key was removed: read what the ring held then, so that no frame
    /// decrypted under it is left to be counted under the next one of its
    /// name. Such a frame finds no key and is refused.
    ///
    /// What lands meanwhile is not waited for ([`Backlog`]).
    ///
    /// Longest run: `ring` units and one round's staging places more. A
    /// role removes a key at a leave, and a group key at its renewal.
    fn read_out<N: Network<M, P::Lent>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let mut backlog = Backlog::of(self.ring);
        loop {
            let round = self.receive_round(Seal(()), Flow::Flowing, None, turn);
            match backlog.after(round.staged, round.ring) {
                Some(left) => backlog = left,
                None => return round.rest,
            }
        }
    }

    /// The places' waits: the gate's closing polled, the key that waits
    /// written ([`Self::write_waiting`]).
    fn advance_places<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        if let Some(running) = self.running_mut()
            && let GateNow::Closing(closing) = running.gate.now()
            && closing
                .poll(turn.port, turn.now, &mut Tbtt::of(&mut *turn.told))
                .is_ok()
        {
            turn.told.gate_closed();
        }
        self.write_waiting(turn).unwrap_or(Rest::Wake(None))
    }

    /// The key's write that waits, once the air is quiet, and its end told;
    /// `None` when nothing was written. A removal is told once nothing
    /// received under the key is left, in the reorder or in the ring
    /// ([`Self::read_out`]): what that leaves is answered.
    fn write_waiting<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Option<Rest> {
        if let Some((peer, end)) = self.write_key(Seal(()), turn.port) {
            // What the port holds unpublished was written under the old
            // key: it is withdrawn, its numbers back.
            self.keyed(peer, turn.port, turn.events);
            let rest = match end {
                KeyEnd::Removed => self.read_out(turn),
                KeyEnd::Installed => Rest::Wake(None),
            };
            turn.told.key_ended(end);
            self.queues.unblock();
            return Some(rest);
        }
        None
    }

    /// The intake: drain, fill, publish, again while it moved something,
    /// within one budget. A round is owed when the budget ran out with more
    /// to take, or the turn took its `POOL` from the network.
    ///
    /// A publication that went, or dropped what waited, lifts the queues'
    /// blocks: what waited for it is laid in its place.
    ///
    /// Longest run: budget + `POOL` + `FRAMES` + 2 passes. A pass goes on
    /// only when it moved something: a take from the network (at most `POOL`
    /// a turn, `drain`), an MSDU into the form (at most the budget a turn,
    /// `fill`), a publication (at most one a hardware queue a turn: a chain
    /// is on the air until its end, which no pass brings) or a drop (of a
    /// frame that waited since before the turn: at most the port's); one more
    /// pass finds nothing.
    fn intake<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.tell_drained(turn.port, turn.told);
        let mut taken = 0;
        let mut drawn = 0;
        loop {
            let drained = self.drain(turn, &mut drawn);
            let filled = self.fill(turn, &mut taken);
            let published = self.publish(turn);
            if published != Publishing::Nothing {
                self.queues.unblock();
            }
            if !drained && filled == 0 && published == Publishing::Nothing {
                break;
            }
        }
        if (taken >= self.budget && self.owes_intake()) || drawn >= POOL {
            Rest::Round
        } else {
            Rest::Wake(None)
        }
    }

    /// The peers whose data goes: linked, not held, no write of their key
    /// waiting for the air.
    fn going(&self) -> PeerSet<PEERS> {
        let mut going = PeerSet::EMPTY;
        for peer in Peer::every() {
            if let Entry::Linked(linked) = peer.entry(&self.entries)
                && linked.carriage == Carriage::Carrying
                && self.places.keys.write_is(peer) == KeyWriteIs::Quiet
            {
                going.insert(peer);
            }
        }
        going
    }

    /// Whether `queue`'s intake waits for a number the controller names.
    fn named(&self, queue: QueueId<PEERS>) -> bool {
        match queue.peer().entry(&self.entries) {
            Entry::Linked(linked) => linked.hold.tid() == Some(queue.tid()),
            Entry::Free => false,
        }
    }

    /// Lay queued MSDUs into the port, counting each taken against the
    /// budget in `taken`: the MSDUs that left their queues (laid or
    /// refused).
    fn fill<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        taken: &mut u8,
    ) -> u8 {
        // Stopped data lays nothing, and the gate's closing stops the
        // intake.
        if !matches!(self.data, Data::Flowing(_)) || self.places.gate.is() == GateIs::Closing {
            return 0;
        }
        let going = self.going();
        let mut moved: u8 = 0;
        // Each pass takes an MSDU against the budget or blocks a queue. The
        // one after a held peer's buffer was taken lays into it.
        let passes = usize::from(self.budget).saturating_add(QueueId::<PEERS>::COUNT);
        for _ in 0..passes.saturating_mul(2) {
            if *taken >= self.budget {
                break;
            }
            let Some(queue) = self.queues.select(None) else {
                break;
            };
            let peer = queue.peer();
            // A peer whose data waits lays nothing, nor a TID that is named:
            // its list empties.
            if !going.has(peer) || self.named(queue) {
                self.queues.block(queue);
                continue;
            }
            let Some(msdu) = self.queues.oldest(queue) else {
                break;
            };
            let (Entry::Linked(linked), KeyAir::Quiet(key)) =
                (peer.slot(&mut self.entries), self.places.keys.air(peer))
            else {
                self.queues.block(queue);
                continue;
            };
            let intake = self.places.plane.intake(
                turn.port,
                |peer| going.has(peer),
                &linked.port,
                Offered {
                    peer,
                    frame: turn.network.frame(&msdu.memory, msdu.length),
                    priority: msdu.priority,
                    now: turn.now,
                },
                &mut linked.numbers,
                key,
            );
            let refusal = match intake {
                Intake::Taken(_) => None,
                Intake::Refused(reason) => Some(reason),
                // This TID waits for its window, or its access category for
                // its hardware queue: its next MSDU stays at the head.
                Intake::Wait(Waits::Queue | Waits::Window) => {
                    self.queues.block(queue);
                    continue;
                }
                // Its MSDU is laid in the next pass, or waits.
                Intake::Wait(Waits::Buffers) => {
                    if give_up_held(turn.port, &self.entries, turn.events) {
                        continue;
                    }
                    break;
                }
            };
            let Some(msdu) = self.queues.pop(queue) else {
                break;
            };
            *taken = taken.saturating_add(1);
            moved = moved.saturating_add(1);
            if let Some(reason) = refusal {
                report(turn.events, || DataEvent::MsduRefused(reason));
            }
            // Copied into the port's buffer, or refused: the memory goes
            // home either way.
            turn.network.home(msdu.memory);
        }
        moved
    }

    /// Publish each access category's lists whose hardware queue is free:
    /// what it did.
    fn publish<N, R: Rates<'id, P::Caps>, E: EventSink<DataEvent>, C, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Publishing {
        if !matches!(self.data, Data::Flowing(_)) {
            return Publishing::Nothing;
        }
        let going = self.going();
        let Places { plane, gate, .. } = &mut self.places;
        let GateNow::Open(gate) = gate.now() else {
            return Publishing::Nothing;
        };
        let queues = &self.queues;
        plane.publish(
            turn.port,
            &gate,
            |peer| going.has(peer),
            |among| queues.least_air(among),
            Starting {
                now: turn.now,
                rates: &mut Planned(&mut *turn.rates),
                draws: turn.draws,
            },
            turn.events,
        )
    }

    /// Whether an MSDU waits that would be taken now.
    fn owes_intake(&self) -> bool {
        matches!(self.data, Data::Flowing(_))
            && Peer::every().any(|peer| {
                WmmUserPriority::ALL
                    .into_iter()
                    .map(|tid| QueueId::new(peer, tid))
                    .any(|queue| self.queues.ready(queue) && !self.named(queue))
            })
    }

    /// Settle every chain the port ended, and serve the port's transmit
    /// facts.
    fn ended<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        // Stopped data reads no end: what was on the air at its stop is the
        // port's, settled at the radio's stop.
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        let plane = &mut self.places.plane;
        // A chain a hardware queue at most.
        for _ in WmmAccessCategory::ALL {
            let mut rates = Planned(&mut *turn.rates);
            let Some(ended) = plane.completed(turn.port, turn.now, &mut rates, turn.events) else {
                break;
            };
            if let Some(lesson) = ended.lesson {
                turn.rates.learn(ended.queue.peer(), lesson, turn.now);
            }
            self.queues.charge(ended.queue, ended.cost);
        }
        // A hardware queue may be free again.
        self.queues.unblock();
        turn.port
            .serve(facts, tbtt, turn.now, &mut Tbtt::of(&mut *turn.told));
    }

    /// The transmit key of `peer`'s link changed: what the port holds,
    /// written under the old one, is withdrawn, no chain of it on the air
    /// since the write waited.
    fn keyed<E: EventSink<DataEvent>>(&mut self, peer: Peer<PEERS>, port: &mut P, events: &mut E) {
        let plane = &mut self.places.plane;
        let withdrawn = plane.withdraw_unpublished(peer, port, events);
        let Entry::Linked(linked) = peer.slot(&mut self.entries) else {
            return;
        };
        for tid in WmmUserPriority::ALL {
            let queue = QueueId::new(peer, tid);
            let went = tid.select(&withdrawn);
            // A number never transmitted named nothing to anyone: the
            // TID's counter goes back to the oldest of them, when they are
            // its last draws. A named TID's list holds nothing of it, so
            // nothing sets it back below its told number.
            if let Some(next) = went.rewind_to(linked.numbers.next(tid)) {
                linked.numbers.rewind(tid, next);
            }
            // A number that was transmitted was seen: the window moves past
            // it and a BlockAckReq to its new head is owed.
            if went.transmitted {
                plane.rehead(queue, linked.numbers.next(tid));
            }
        }
    }

    /// Take the next number of `peer`'s link's own space.
    fn own_number(&mut self, peer: Peer<PEERS>) -> Option<SequenceNumber> {
        self.linked_mut(peer)?.numbers.take(LinkSpace::Station)
    }

    /// Name `tid` of `peer`'s link: its intake waits from now.
    ///
    /// # Errors
    ///
    /// The link has no sequence space per TID; nothing changed.
    fn name_tid(&mut self, peer: Peer<PEERS>, tid: WmmUserPriority) -> Result<(), NoSpace> {
        match self.linked_mut(peer) {
            Some(linked) if linked.numbers.qos() => {
                linked.hold = Hold::Draining(tid);
                Ok(())
            }
            _ => Err(NoSpace),
        }
    }

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        for peer in Peer::<PEERS>::every() {
            let Entry::Linked(linked) = peer.slot(&mut self.entries) else {
                continue;
            };
            let Hold::Draining(tid) = linked.hold else {
                continue;
            };
            // None of its numbers waits in the port or is on the air.
            if port.queue(QueueId::new(peer, tid)).laid.get() != 0 {
                continue;
            }
            let number = linked.numbers.next(tid);
            linked.hold = Hold::Named(tid, number);
            told.tid_named(peer, tid, number);
        }
    }
}
/// What the data is now: a view of the engine's own place, lent for the
/// step.
pub enum DataPlace<'a, E> {
    /// The data is stopped: its places rest at the radio's stop.
    Stopped(StoppedData<'a, E>),
    /// The places rest: the data may flow. No key, agreement or link of an
    /// earlier run is left.
    Rested(RestedData<'a, E>),
    /// The data flows: its peers and its gate.
    Flowing(FlowingData<'a, E>),
}

/// The stopped data's handle.
pub struct StoppedData<'a, E>(&'a mut E);

/// The handle of data whose places rest.
pub struct RestedData<'a, E>(&'a mut E);

/// The flowing data's handle.
pub struct FlowingData<'a, E>(&'a mut E);

/// What a peer's place is now.
pub enum PeerPlace<'a, E, const PEERS: usize> {
    /// It has no link.
    Free(FreePeer<'a, E, PEERS>),
    /// It has one.
    Linked(LinkedPeer<'a, E, PEERS>),
}

/// A free peer's handle.
pub struct FreePeer<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// A linked peer's handle.
pub struct LinkedPeer<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// What a linked peer's named TID is now: one TID at a time is named.
pub enum NamePlace<'a, E, const PEERS: usize> {
    /// No TID is named: one may be.
    Unnamed(UnnamedTids<'a, E, PEERS>),
    /// A TID was named: its intake waits, and its number is told
    /// ([`Told::tid_named`]) once the port's places hold nothing of it.
    Draining(DrainingTid<'a, E, PEERS>),
    /// Its number was told: its intake waits for the agreement's start on
    /// it or for the controller's release.
    Named(NamedTid<'a, E, PEERS>),
}

/// The handle of a link with no TID named.
pub struct UnnamedTids<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// The handle of a named TID whose number is not told yet.
pub struct DrainingTid<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
    tid: WmmUserPriority,
}

/// The handle of a named TID whose number was told.
pub struct NamedTid<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
    tid: WmmUserPriority,
    number: SequenceNumber,
}

/// A reply the receive agreements owe, lent the controller's step.
pub struct RxReply<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    reply: RxBlockAckReply,
    lane: RxLane<PEERS>,
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RxReply<'_, engine!(), PEERS>
{
    /// The Action body to send.
    pub const fn body(&self) -> &[u8] {
        self.reply.body()
    }

    /// The reply went: it is owed no more.
    pub fn sent(self) {
        self.engine.places.agreements.sent(self.lane);
    }
}

/// What the station's key place is now.
pub enum KeyPlace<'a, E> {
    /// Empty, and no write waits: a key may be installed.
    Empty(EmptyKey<'a, E>),
    /// A key is installed, and no write waits: it may be removed.
    Installed(InstalledKey<'a, E>),
    /// A key's write (its installation or its removal) waits for the air;
    /// it ends in [`Told::key_ended`].
    Writing(WritingKey<'a, E>),
}

/// What the station's group key of one key ID is now.
pub enum GroupKeyPlace<'a, 'id, E> {
    /// None is installed, and a slot is empty: one may be.
    Empty(EmptyGroupKey<'a, 'id>),
    /// None is installed, and every slot holds a key of another ID: one of
    /// them is removed first.
    Full,
    /// It is installed.
    Installed(InstalledGroupKey<'a, E>),
}

/// The handle of a group key that is not installed: the contract's proof of
/// an empty slot.
pub struct EmptyGroupKey<'a, 'id> {
    slot: EmptyGroup<'a, 'id, StationRole, GroupKey>,
    key_id: GroupKeyId,
}

/// The handle of an installed group key.
pub struct InstalledGroupKey<'a, E> {
    engine: &'a mut E,
    key_id: GroupKeyId,
}

/// The empty key place's handle.
pub struct EmptyKey<'a, E>(&'a mut E);

/// The handle of the place of an installed key.
pub struct InstalledKey<'a, E>(&'a mut E);

/// The handle of a key's place whose write waits: it offers no transition.
pub struct WritingKey<'a, E>(PhantomData<&'a mut E>);

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The receive refusals counted so far, by reason.
    pub fn refusals(&self) -> RxRefusals {
        self.0.places.receive.refusals()
    }

    /// `peer`'s place.
    pub fn peer(&mut self, peer: Peer<PEERS>) -> PeerPlace<'_, engine!(), PEERS> {
        let engine = &mut *self.0;
        if let Entry::Linked(_) = peer.entry(&engine.entries) {
            PeerPlace::Linked(LinkedPeer { engine, peer })
        } else {
            PeerPlace::Free(FreePeer { engine, peer })
        }
    }

    /// Lend the gate's view and the port to `act`, then make the intake's
    /// pass, in which what `act` let go goes: what `act` answered, and the
    /// pass's rest. `act` opens the shut gate by the controller's half of
    /// the run, begins an open gate's closing, which ends in
    /// [`Told::gate_closed`], or makes a retune's request under the shut
    /// gate.
    pub fn gate<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
        O,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        act: impl FnOnce(GateNow<'_, 'id>, &mut P) -> O,
    ) -> (O, Rest) {
        let engine = &mut *self.0;
        let answer = act(engine.places.gate.now(), turn.port);
        (answer, engine.intake(turn))
    }

    /// Stop the data, as the installation machine asks, at once: every
    /// link ends, its queued data goes home and what the port holds of it
    /// on a free hardware queue is withdrawn, what waits for the network
    /// and what the reorder retains go back. Nothing waits for the air: a
    /// chain on it stays the port's, which the radio's stop ends; the gate
    /// and a key's change that waits stay as they are. The places rest at
    /// the radio's stop ([`StoppedData::rest`]).
    pub fn stop<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        let engine = self.0;
        for peer in Peer::<PEERS>::every() {
            if let Entry::Linked(_) = peer.entry(&engine.entries) {
                engine.unlink(peer, turn);
            }
        }
        // What waited for the network and what the reorder retains go back;
        // the ring's units stay the port's, for its stop.
        let _: Rounded = engine.receive_round(Seal(()), Flow::Stopping, None, turn);
        // With no link, what the network still offers goes back, up to
        // `POOL` takes; what it offers past them stays its own.
        let mut drawn = 0;
        engine.drain(turn, &mut drawn);
        engine.data = Data::Stopped;
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// End the link: its queued data goes home, and its keys end with it.
    /// The group's are removed at once; the pairwise key is, once nothing
    /// written under it is on the air ([`Told::key_ended`] with
    /// [`KeyEnd::Removed`]), its frames refused from now on. What the ring
    /// held of them is read, once after them all. A link made anew finds no
    /// key of this one: whoever has the last network's group key, which is
    /// each of its clients, is not heard on the next.
    pub fn unlink<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        engine.end_agreements(peer, turn);
        engine.unlink(peer, turn);
        let groups = engine.end_keys(Seal(()), peer, turn.port);
        // Each of these opens a receive round.
        let received = match (engine.write_waiting(turn), groups) {
            // The pairwise key is removed too, and the ring read after both.
            (Some(rest), _) => rest,
            (None, GroupKeys::Removed) => engine.read_out(turn),
            (None, GroupKeys::None) => engine.receive_flowing(turn),
        };
        let places = engine.advance_places(turn);
        earliest(earliest(received, places), engine.intake(turn))
    }

    /// Change the linked entry, then run a receive round (a hold or its
    /// release changes what the units that wait may do: a held link's are
    /// refused at the head, and the head's bound stays armed) and the
    /// intake. The handle borrows the engine, so the peer is linked while
    /// the handle lives.
    fn change<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        change: impl FnOnce(&mut Linked<LinkOf<P, F>>),
    ) -> Rest {
        if let Some(linked) = self.engine.linked_mut(self.peer) {
            change(linked);
        }
        self.engine.queues.unblock();
        let received = self.engine.receive_flowing(turn);
        let places = self.engine.advance_places(turn);
        earliest(earliest(received, places), self.engine.intake(turn))
    }

    /// Hold the link's data.
    pub fn hold<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let now = turn.now;
        self.change(turn, |linked| linked.carriage.hold(now))
    }

    /// Let it go again.
    pub fn release<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.change(turn, |linked| linked.carriage = Carriage::Carrying)
    }

    /// Whether data waits for the peer, in the engine's queues or in the
    /// port, not on the air: what an access point's beacon says of a client
    /// that sleeps. It is read from the lists and kept beside none.
    pub fn buffered(&self, port: &P) -> BufferedTraffic {
        let laid =
            |tid: WmmUserPriority| port.queue(QueueId::new(self.peer, tid)).waiting().get() != 0;
        if self.engine.queues.holds(self.peer) || WmmUserPriority::ALL.into_iter().any(laid) {
            BufferedTraffic::Buffered
        } else {
            BufferedTraffic::Clear
        }
    }

    /// The BlockAckReq owed for `tid`, to its window's head: the plane's
    /// window holds the debt.
    pub fn bar_owed(&mut self, tid: WmmUserPriority) -> Option<SequenceNumber> {
        let queue = QueueId::new(self.peer, tid);
        self.engine.places.plane.bar_owed(queue)
    }

    /// The BlockAckReq owed for `tid` went: it is owed no more.
    pub fn bar_sent(&mut self, tid: WmmUserPriority) {
        let queue = QueueId::new(self.peer, tid);
        self.engine.places.plane.bar_sent(queue);
    }

    /// The TID's transmit agreement ended.
    pub fn tx_agreement_ended<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let engine = &mut *self.engine;
        let queue = QueueId::new(self.peer, tid);
        engine.places.plane.agreement(queue, None);
        engine.queues.unblock();
        engine.intake(turn)
    }

    /// Take the next number of the link's own space, for a frame of the
    /// controller that carries it (management, EAPOL, a non-QoS BSS's data).
    /// `None` never for a linked peer's handle, which borrows the engine.
    pub fn own_number(&mut self) -> Option<SequenceNumber> {
        self.engine.own_number(self.peer)
    }

    /// The place of the link's named TID.
    pub fn naming(&mut self) -> NamePlace<'_, engine!(), PEERS> {
        let hold = self
            .engine
            .linked_mut(self.peer)
            .map_or(Hold::Nothing, |linked| linked.hold);
        let (engine, peer) = (&mut *self.engine, self.peer);
        match hold {
            Hold::Nothing => NamePlace::Unnamed(UnnamedTids { engine, peer }),
            Hold::Draining(tid) => NamePlace::Draining(DrainingTid { engine, peer, tid }),
            Hold::Named(tid, number) => NamePlace::Named(NamedTid {
                engine,
                peer,
                tid,
                number,
            }),
        }
    }

    /// The reply the receive agreements owe the peer (an ADDBA Response
    /// or a DELBA body), when they owe one: the controller sends it, then
    /// says so ([`RxReply::sent`]).
    pub fn rx_reply(&mut self) -> Option<RxReply<'_, engine!(), PEERS>> {
        let (lane, reply) = self.engine.places.agreements.next_reply(self.peer.0)?;
        Some(RxReply {
            engine: &mut *self.engine,
            reply,
            lane,
        })
    }

    /// The link's state, for the crate's search.
    #[cfg(test)]
    pub(crate) fn is_held(&mut self) -> bool {
        self.engine
            .linked_mut(self.peer)
            .is_some_and(|linked| linked.carriage.is() == Carrying::Held)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> UnnamedTids<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Name `tid`: its intake waits from now, and its number is told
    /// ([`Told::tid_named`]) once the port's places hold nothing of it, at
    /// once when they hold nothing now. The number is not taken: the TID's
    /// first data MPDU after carries it.
    ///
    /// # Errors
    ///
    /// The link has no TID's space: its peer did not negotiate QoS. Nothing
    /// changed.
    pub fn name<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Result<Rest, NoSpace> {
        let Self { engine, peer } = self;
        engine.name_tid(peer, tid)?;
        Ok(engine.intake(turn))
    }
}
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> DrainingTid<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The controller releases the name before its number was told: the
    /// TID's intake goes on.
    pub fn release<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }
}
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> NamedTid<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The number told: the one its next data MPDU carries.
    pub const fn number(&self) -> SequenceNumber {
        self.number
    }

    /// The controller releases the name (the exchange that carried the
    /// number was refused or failed): the TID's intake goes on, its first
    /// data MPDU carrying the number.
    pub fn release<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }

    /// The named TID's transmit agreement is operational with a window of
    /// `size`, 1 to 64. Its head is the number told: the ADDBA Request's
    /// Starting Sequence Number, which the peer counts from (IEEE Std
    /// 802.11-2020, 10.25.2). The name's hold ends.
    pub fn tx_agreement<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        size: u16,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self {
            engine,
            peer,
            tid,
            number,
        } = self;
        let window = TxWindow::new(number, size);
        engine
            .places
            .plane
            .agreement(QueueId::new(peer, tid), Some(window));
        unhold(engine, peer, turn)
    }
}

/// A name's hold ends: the TID's intake goes on.
fn unhold<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    N: Network<M, P::Lent>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
    D: BackoffSource,
>(
    engine: &mut engine!(),
    peer: Peer<PEERS>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let Some(linked) = engine.linked_mut(peer) {
        linked.hold = Hold::Nothing;
    }
    engine.queues.unblock();
    engine.intake(turn)
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    T,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RestedData<'a, station!()>
{
    /// The data flows.
    pub fn flows(self) -> FlowingData<'a, station!()> {
        let engine = self.0;
        engine.data = Data::Flowing(());
        FlowingData(engine)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RestedData<'a, access_point!()>
{
    /// The data of the access point at `address` flows, its BSSID: the
    /// frames to it are read, a stranger's too.
    pub fn flows(self, address: IndividualAddress) -> FlowingData<'a, access_point!()> {
        let engine = self.0;
        engine.data = Data::Flowing(address);
        FlowingData(engine)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> StoppedData<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            M,
            PEERS,
            Rights = F::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The radio stopped: every place rests by the radio's `Stopped`,
    /// lent, in place. Each chain the stop ended is settled, its frames
    /// lost with their fate unknown, and every frame the port holds is
    /// withdrawn ([`DataLoss::LeftBehind`]); a key's, a receive agreement's
    /// and the gate's places rest, the gate shut. Nothing is refused.
    pub fn rest<E: EventSink<DataEvent>>(
        self,
        stopped: &Stopped<'id>,
        port: &mut P,
        events: &mut E,
    ) {
        let engine = self.0;
        rest_port::<P, E, PEERS, BYTES, FRAMES>(port, events);
        let places = &mut engine.places;
        places.keys.rest(stopped);
        for group in &mut places.groups {
            group.rest(stopped, |_key| {});
        }
        places.agreements.rest(stopped);
        places.rule.rest(stopped);
        places.gate.rest(stopped);
        engine.data = Data::Rested;
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FreePeer<'a, station!(), 1>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the access point: the plane takes the link's data state, the
    /// entry the port's link and the numbers. While the gate is open its data
    /// goes from this call on, or waits, as `carrying` says.
    pub fn link<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        link: StationLink<P::Caps, P::Link<StationRole>>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        let StationLink {
            data,
            port,
            numbers,
        } = link;
        let DataLink { bss, peer: link } = data;
        engine.places.plane.join(bss);
        engine.link(peer, link, port, numbers, carrying, turn)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FreePeer<'a, access_point!(), PEERS>
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the client; its data goes from this call on, or waits, as
    /// `carrying` says.
    pub fn link<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        link: ClientLink<P::Link<AccessPointRole>>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        let ClientLink {
            data,
            port,
            numbers,
        } = link;
        engine.link(peer, data, port, numbers, carrying, turn)
    }
}

/// The station's key: its link's pairwise key, changed once the air is
/// quiet.
impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, station!(), 1>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The key's place.
    pub fn key(&mut self) -> KeyPlace<'_, station!()> {
        let engine = &mut *self.engine;
        let keys = &engine.places.keys;
        match (keys.write_is(ACCESS_POINT), keys.place.is()) {
            (KeyWriteIs::Waits, _) => KeyPlace::Writing(WritingKey(PhantomData)),
            (KeyWriteIs::Quiet, KeyIs::Empty) => KeyPlace::Empty(EmptyKey(engine)),
            (KeyWriteIs::Quiet, KeyIs::Installed) => KeyPlace::Installed(InstalledKey(engine)),
        }
    }

    /// The group key of `key_id`: at most one is installed of an ID, so a
    /// frame's CCMP header names its key.
    pub fn group_key(&mut self, key_id: GroupKeyId) -> GroupKeyPlace<'_, 'id, station!()> {
        let engine = &mut *self.engine;
        let installed = |group: &GroupPlace<'id, StationRole, GroupKey>| {
            group.live().is_some_and(|key| key.key_id == key_id)
        };
        if engine.places.groups.iter().any(installed) {
            return GroupKeyPlace::Installed(InstalledGroupKey { engine, key_id });
        }
        let empty = engine
            .places
            .groups
            .iter_mut()
            .find_map(|group| match group.now() {
                GroupNow::Empty(slot) => Some(slot),
                GroupNow::Installed(_) => None,
            });
        match empty {
            Some(slot) => GroupKeyPlace::Empty(EmptyGroupKey { slot, key_id }),
            None => GroupKeyPlace::Full,
        }
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> EmptyKey<'a, station!()>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Install `key` as the link's: the intake stands, and once nothing is
    /// on the air it is written; then what the port holds unpublished goes
    /// home and the key is the link's ([`Told::key_ended`]).
    ///
    /// Its frames are counted from the first. The place was empty, and what
    /// a removed key left in the ring was read at its removal: no frame of
    /// another installation is counted under this one.
    pub fn install<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        key: NewKey<T>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let engine = self.0;
        // The handle is an empty place's: the installation waits for the
        // air, and is written at once when it is quiet.
        if let Some(running) = engine.running_mut() {
            running.keys.write = KeyWrite::Install(key);
        }
        let places = engine.advance_places(turn);
        earliest(places, engine.intake(turn))
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> InstalledKey<'a, station!()>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Remove the link's key: the intake stands, its frames are refused from
    /// now on, its receive agreements end, what they retained goes back
    /// undelivered, and once nothing protected is on the air the key is
    /// removed; then what the port holds unpublished goes home, and the
    /// slot is empty
    /// ([`Told::key_ended`] with [`KeyEnd::Removed`]). What the ring held of
    /// the key is read before that, and refused: protected data finds
    /// no key from then on and is refused, sent or received.
    pub fn remove<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let engine = self.0;
        if let Some(running) = engine.running_mut() {
            running.keys.write = KeyWrite::Removal;
        }
        // What the agreements retain was received under the key, and what
        // the fragments' contexts hold.
        engine.end_agreements(ACCESS_POINT, turn);
        engine.forget_fragments(ACCESS_POINT);
        let received = match engine.write_waiting(turn) {
            Some(rest) => rest,
            None => engine.receive_flowing(turn),
        };
        let places = engine.advance_places(turn);
        earliest(earliest(received, places), engine.intake(turn))
    }
}

/// What is asked of an access point's client.
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, access_point!(), PEERS>
{
    /// When a frame of the client last came, or else when its link was made.
    /// `None` never for a linked peer's handle, which borrows the engine.
    pub fn last_heard(&self) -> Option<Instant> {
        match self.peer.entry(&self.engine.entries) {
            Entry::Linked(linked) => Some(linked.heard),
            Entry::Free => None,
        }
    }
}

impl<'id> EmptyGroupKey<'_, 'id> {
    /// Install `key` through `port` at once: group frames of its ID are
    /// taken from now on, each packet number above `received`, the highest
    /// the access point says it used (the Key RSC of the message that
    /// carried the key: IEEE Std 802.11-2020, 12.7.2).
    ///
    /// The slot was empty and no key of the ID was installed: what a
    /// removed one left in the ring was read at its removal.
    pub fn install<P: ControlCommands<'id>>(
        self,
        key: &Ccmp128Key,
        received: CcmpPacketNumber,
        port: &mut P,
    ) {
        let Self { slot, key_id } = self;
        let live = GroupKey {
            key_id,
            receive: CcmpRxReplayState::new(received),
        };
        slot.install(port, key_id, key, live);
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> InstalledGroupKey<'a, station!()>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Remove the key at once, and read what the ring held under it: when
    /// this returns no frame of it is left, and another key of its ID may be
    /// installed. Its group frames still in the ring are lost.
    pub fn remove<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, key_id } = self;
        for group in &mut engine.places.groups {
            if group.live().is_some_and(|key| key.key_id == key_id)
                && let GroupNow::Installed(live) = group.now()
            {
                live.remove(turn.port, |_key| {});
            }
        }
        engine.read_out(turn)
    }
}

/// What the station's controller hands back to it.
impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, station!(), 1>
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// A Block Ack Action of the access point the controller took from a
    /// protected frame ([`Told::frame`]) and verified: the agreements take
    /// it in one receive round, in which what it released is delivered. The
    /// engine has no key of management frames, so on a link that protects
    /// them ([`PeerLink::management`](crate::plane::PeerLink::management))
    /// this is an Action's one way to the agreements.
    pub fn verified_action<
        N: Network<M, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        action: BlockAckAction,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Rounded { rest, .. } =
            self.engine
                .receive_round(Seal(()), Flow::Flowing, Some((self.peer, action)), turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.engine.advance_places(turn))
    }
}

impl<
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> station!()
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
{
    /// The station's engine of stopped data, written into `slot` and built
    /// once of its interface's `rights` and the installation's `gate`, which
    /// it holds for the installation's life: the plane, its pairwise key
    /// place, its group slots, its receive agreements and its rule. It takes
    /// at most `budget` MSDUs a section (at least one), its receive half
    /// under `policy`, the composition's.
    pub fn place<'s, const CONTEXTS: usize>(
        slot: &'s mut MaybeUninit<Self>,
        budget: u8,
        policy: ReceivePolicy,
        rights: <Aggregating as Form>::Rights<'id, 1, GROUPS, AGREEMENTS>,
        gate: TransmitGate<'id>,
        fragments: &'id mut [FragmentContext; CONTEXTS],
    ) -> &'s mut Self {
        let InterfaceRights {
            pairwise: [pairwise],
            groups,
            agreements,
            receive: rule,
        } = rights;
        let places = Places::new(
            // Its BSS is known at its link.
            DataPlane::new(BssData::unknown()),
            StationKey::new(pairwise),
            groups,
            RxBlockAckStorage::new(agreements, policy.gap, policy.agreements),
            rule,
            gate,
            Receive::new(policy.late, Fragments::new(fragments, policy.reassembly)),
        );
        Self::assemble(slot, budget, policy.ring, places)
    }
}

/// Whether a link's receive agreements are admitted: a QoS link's are.
const fn admitted(qos: PeerQos) -> RxAgreements {
    match qos {
        PeerQos::Qos => RxAgreements::Admitted,
        PeerQos::NonQos => RxAgreements::Declined,
    }
}

/// The one sender a linked station hears, its access point: its frames to
/// the station or to a group.
struct FromAccessPoint<'a, 'id, const GROUPS: usize> {
    peer: RxPeer<1>,
    pairwise: Option<&'a mut CcmpRxReplayState>,
    groups: &'a mut [GroupPlace<'id, StationRole, GroupKey>; GROUPS],
    accepted: &'a mut RxDuplicateFilter,
}

impl<const GROUPS: usize> Senders<1> for Option<FromAccessPoint<'_, '_, GROUPS>> {
    fn of(&self, receiver: Eui48, transmitter: Eui48) -> Option<RxPeer<1>> {
        let from = self.as_ref()?;
        let to_us = receiver == from.peer.own || IndividualAddress::new(receiver).is_none();
        (transmitter == from.peer.address.get() && to_us).then_some(from.peer)
    }

    /// A station has no clients.
    fn heard<M>(&mut self, _view: &Received<'_, M>, _now: Instant) -> Option<ClientEvent<1>> {
        None
    }

    fn carrying(&self, transmitter: Eui48) -> Option<Carrying> {
        let from = self.as_ref()?;
        (transmitter == from.peer.address.get()).then_some(from.peer.carrying)
    }

    fn checks(&mut self, _peer: Peer<1>, under: Option<KeyName>) -> Option<Checks<'_>> {
        let FromAccessPoint {
            pairwise,
            groups,
            accepted,
            ..
        } = self.as_mut()?;
        let key = match under {
            None => None,
            Some(KeyName::Pairwise) => pairwise.as_deref_mut(),
            Some(KeyName::Group(key_id)) => groups
                .iter_mut()
                .filter_map(GroupPlace::live_mut)
                .find(|key| key.key_id == key_id)
                .map(|key| &mut key.receive),
        };
        Some(Checks { key, accepted })
    }
}

/// The senders of an access point at `bssid`, its linked clients: their frames
/// to it.
struct Clients<'a, K, L, const PEERS: usize> {
    entries: &'a mut [Entry<L>; PEERS],
    plane: &'a DataPlane<K, PEERS>,
    /// None while the data does not flow: then nothing is anyone's.
    bssid: Option<IndividualAddress>,
}

impl<K: Ieee80211Capabilities, L, const PEERS: usize> Clients<'_, K, L, PEERS> {
    /// The client at `transmitter`, with its link.
    fn at(&self, transmitter: Eui48) -> Option<(Peer<PEERS>, &PeerLink)> {
        self.plane.at(transmitter)
    }

    /// The same client's entry, lent.
    fn at_mut(&mut self, transmitter: Eui48) -> Option<(Peer<PEERS>, &mut Linked<L>)> {
        let (peer, _) = self.plane.at(transmitter)?;
        match peer.slot(self.entries) {
            Entry::Linked(linked) => Some((peer, linked)),
            Entry::Free => None,
        }
    }

    /// Whether the client at `transmitter` carries.
    fn carriage(&self, peer: Peer<PEERS>) -> Option<Carrying> {
        match peer.entry(self.entries) {
            Entry::Linked(linked) => Some(linked.carriage.is()),
            Entry::Free => None,
        }
    }
}

impl<K: Ieee80211Capabilities, L, const PEERS: usize> Senders<PEERS> for Clients<'_, K, L, PEERS> {
    fn of(&self, receiver: Eui48, transmitter: Eui48) -> Option<RxPeer<PEERS>> {
        let own = self.bssid?.get();
        if receiver != own {
            return None;
        }
        let (peer, link) = self.at(transmitter)?;
        Some(RxPeer {
            peer,
            address: IndividualAddress::new(transmitter)?,
            agreements: admitted(link.header.peer_qos()),
            own,
            protection: link.header.protection(),
            management: link.management,
            carrying: self.carriage(peer)?,
        })
    }

    fn heard<M>(&mut self, view: &Received<'_, M>, now: Instant) -> Option<ClientEvent<PEERS>> {
        let own = self.bssid?.get();
        let header = match view.head {
            RxHead::Frame(header) => header,
            RxHead::Control(_) => {
                let poll = PsPoll::parse(view.bytes).filter(|poll| poll.receiver == own)?;
                return match self.at_mut(poll.transmitter) {
                    Some((peer, linked)) => {
                        linked.heard = now;
                        Some(ClientEvent::Polled(peer, poll.association))
                    }
                    None => IndividualAddress::new(poll.transmitter).map(ClientEvent::Stranger),
                };
            }
        };
        let data = header.control.is_data();
        // A data frame to an access point is To DS (IEEE Std 802.11-2020,
        // 9.2.4.1.4); a management frame has neither bit.
        if header.receiver != own || header.control.ds() != u16::from(data) {
            return None;
        }
        let Some((peer, linked)) = self.at_mut(header.transmitter) else {
            return IndividualAddress::new(header.transmitter)
                .filter(|_| data)
                .map(ClientEvent::Stranger);
        };
        linked.heard = now;
        let said = if header.control.fields().power_management() {
            StaPowerManagement::PowerSave
        } else {
            StaPowerManagement::Active
        };
        // It holds from the end of a frame exchange on: not while more
        // fragments follow (IEEE Std 802.11-2020, 11.2.3.2).
        if header.control.more_fragments() || linked.told == PowerTold::Said(said) {
            return None;
        }
        linked.told = PowerTold::Said(said);
        Some(ClientEvent::Power(peer, said))
    }
    fn carrying(&self, transmitter: Eui48) -> Option<Carrying> {
        let (peer, _) = self.at(transmitter)?;
        self.carriage(peer)
    }

    /// A client's key is not the engine's yet: its protected frames are
    /// refused, no key.
    fn checks(&mut self, peer: Peer<PEERS>, _under: Option<KeyName>) -> Option<Checks<'_>> {
        match peer.slot(self.entries) {
            Entry::Linked(linked) => Some(Checks {
                key: None,
                accepted: &mut linked.accepted,
            }),
            Entry::Free => None,
        }
    }
}

/// A station: its access point's link, its pairwise and its group keys.
impl<
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> Sections<'id, P, M, 1> for station!()
where
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Rights = <Aggregating as Form>::Rights<'id, 1, GROUPS, AGREEMENTS>;
    type Role = StationRole;
    type Key = T;

    /// Everything goes to its access point.
    fn receiver<N: Network<M, P::Lent>>(
        &self,
        _seal: Seal,
        _network: &N,
        _memory: &M,
    ) -> Result<Peer<1>, IntakeRefusal> {
        Ok(ACCESS_POINT)
    }

    fn write_key(&mut self, _seal: Seal, port: &mut P) -> Option<(Peer<1>, KeyEnd)> {
        let Data::Flowing(_) = self.data else {
            return None;
        };
        // A key is written only while nothing protected is on the air: the
        // chains written under the installed key ended and settled first.
        let quiet = WmmAccessCategory::ALL
            .iter()
            .all(|category| port.air(*category) == HardwareIs::Free);
        if !quiet {
            return None;
        }
        self.places.keys.write(port).map(|end| (ACCESS_POINT, end))
    }

    fn end_keys(&mut self, _seal: Seal, _peer: Peer<1>, port: &mut P) -> GroupKeys {
        let Places { keys, groups, .. } = &mut self.places;
        keys.end();
        let mut ended = GroupKeys::None;
        for group in groups {
            if let GroupNow::Installed(live) = group.now() {
                live.remove(port, |_key| {});
                ended = GroupKeys::Removed;
            }
        }
        ended
    }

    fn receive_round<N: Network<M, P::Lent>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        _seal: Seal,
        flow: Flow,
        verified: Option<(Peer<1>, BlockAckAction)>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded {
        let Places {
            plane,
            receive,
            agreements,
            keys,
            groups,
            ..
        } = &mut self.places;
        // The access point's frames to the station or to a group, while it
        // is linked at an individual address.
        let senders = match (plane.link_of(ACCESS_POINT), &mut self.entries) {
            (Some(link), [Entry::Linked(linked)]) => IndividualAddress::new(link.header.receiver())
                .map(|address| FromAccessPoint {
                    peer: RxPeer {
                        peer: ACCESS_POINT,
                        address,
                        own: link.header.transmitter(),
                        protection: link.header.protection(),
                        management: link.management,
                        carrying: linked.carriage.is(),
                        agreements: admitted(link.header.peer_qos()),
                    },
                    pairwise: keys.received(),
                    groups,
                    accepted: &mut linked.accepted,
                }),
            _ => None,
        };
        let from = senders.as_ref().map(|from| from.peer);
        receive.round(
            turn.port,
            turn.network,
            turn.told,
            turn.now,
            Links {
                flow,
                verified: from.zip(verified.map(|(_, action)| action)),
                senders,
                agreements,
            },
        )
    }
}

/// An access point: its clients by their addresses.
impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> Sections<'id, P, M, PEERS> for access_point!()
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Rights = <Singles as Form>::Rights<'id, PEERS, GROUPS, AGREEMENTS>;
    type Role = AccessPointRole;
    type Key = T;

    /// The client at the MSDU's destination.
    fn receiver<N: Network<M, P::Lent>>(
        &self,
        _seal: Seal,
        network: &N,
        memory: &M,
    ) -> Result<Peer<PEERS>, IntakeRefusal> {
        let frame = network.frame(memory, network.length(memory));
        let (msdu, _) = MsduHeader::parse(frame).map_err(|_| IntakeRefusal::ShortFrame)?;
        // A frame of one client's for another, or a flood of the network
        // behind: an access point forwards none.
        if msdu.ether_type == EtherType::EAPOL {
            return Err(IntakeRefusal::ForwardedEapol);
        }
        let client = self.places.plane.at(msdu.destination);
        client.map(|(peer, _)| peer).ok_or(IntakeRefusal::NoLink)
    }

    fn write_key(&mut self, _seal: Seal, _port: &mut P) -> Option<(Peer<PEERS>, KeyEnd)> {
        // The access point's data writes no key in this half.
        None
    }

    /// A client's key is not the engine's yet, and the group's outlives a
    /// client's link.
    fn end_keys(&mut self, _seal: Seal, _peer: Peer<PEERS>, _port: &mut P) -> GroupKeys {
        GroupKeys::None
    }

    fn receive_round<N: Network<M, P::Lent>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        _seal: Seal,
        flow: Flow,
        _verified: Option<(Peer<PEERS>, BlockAckAction)>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded {
        let Places {
            plane,
            receive,
            agreements,
            ..
        } = &mut self.places;
        // A client's frames to the access point.
        receive.round(
            turn.port,
            turn.network,
            turn.told,
            turn.now,
            Links {
                flow,
                verified: None,
                agreements,
                senders: Clients {
                    entries: &mut self.entries,
                    plane,
                    bssid: match self.data {
                        Data::Flowing(own) => Some(own),
                        Data::Stopped | Data::Rested => None,
                    },
                },
            },
        )
    }
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> access_point!()
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
{
    /// The access point's engine of stopped data, written into `slot` and
    /// built once of its interface's `rights` and the installation's `gate`,
    /// which it holds for the installation's life: its clients' pairwise key
    /// places, its group slots, its receive agreements and its rule. It
    /// takes at most `budget` MSDUs a section (at least one), its receive
    /// half under `policy`, the composition's; its chains contend by `edca`,
    /// its BSS's EDCA set, and its MSDUs live by it. Each access category's
    /// window starts at its ECWmin.
    pub fn place<'s, const CONTEXTS: usize>(
        slot: &'s mut MaybeUninit<Self>,
        budget: u8,
        policy: ReceivePolicy,
        edca: SupportedEdca<P::Caps>,
        rights: <Singles as Form>::Rights<'id, PEERS, GROUPS, AGREEMENTS>,
        gate: TransmitGate<'id>,
        fragments: &'id mut [FragmentContext; CONTEXTS],
    ) -> &'s mut Self {
        let InterfaceRights {
            pairwise,
            groups,
            agreements,
            receive: rule,
        } = rights;
        let places = Places::new(
            // The access point's BSS is no HE BSS: it has no color, and no
            // frame of its links goes in an HE PPDU.
            DataPlane::new(BssData {
                edca,
                ..BssData::unknown()
            }),
            // The access point's clients' keys are its controller's: the
            // engine holds their places idle until step 16 installs them
            // through it.
            ApKeys(pairwise),
            groups,
            RxBlockAckStorage::new(agreements, policy.gap, policy.agreements),
            rule,
            gate,
            Receive::new(policy.late, Fragments::new(fragments, policy.reassembly)),
        );
        Self::assemble(slot, budget, policy.ring, places)
    }
}

/// No buffer is free: of the peers that are held the one held longest
/// gives one, its oldest frame of the lowest access category it has laid.
/// The frame is lost, as told; whether one was taken.
///
/// A held peer's frames stay in the port, since their memory went home
/// as they were laid: without this, enough sleepers would leave no buffer
/// to anyone.
///
/// SOURCE: IEEE Std 802.11-2020, 11.2.3.6, k) (an access point may
/// delete what it buffers when buffers are short). The bound of
/// 11.2.3.10, the station's Listen Interval, is of a deletion for age;
/// the time here only orders the clients.
fn give_up_held<
    'id,
    P,
    L,
    E: EventSink<DataEvent>,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
    entries: &[Entry<L>; PEERS],
    events: &mut E,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let laid = |peer: Peer<PEERS>| {
        WmmUserPriority::ALL
            .into_iter()
            .map(move |tid| QueueId::new(peer, tid))
            .filter(|queue| port.queue(*queue).waiting().get() != 0)
            .min_by_key(|queue| rank(queue.tid()))
    };
    let longest = Peer::<PEERS>::every()
        .filter_map(|peer| match peer.entry(entries) {
            Entry::Linked(Linked {
                carriage: Carriage::Held { since },
                ..
            }) => Some((*since, laid(peer)?)),
            Entry::Linked(_) | Entry::Free => None,
        })
        .min_by_key(|(since, _)| *since);
    let Some((_, queue)) = longest else {
        return false;
    };
    let taken = port.withdraw(queue).is_some();
    if taken {
        report(events, || DataEvent::DataLost(DataLoss::HeldTooLong));
    }
    taken
}

/// The lanes of `receive` that took a number, for the search's key: the
/// rest are as they began.
#[cfg(test)]
fn taken_lanes(receive: &CcmpRxReplayState) -> std::string::String {
    (0..16)
        .filter_map(Tid::new)
        .map(CcmpReplayLane::Tid)
        .chain([CcmpReplayLane::NonQos])
        .map(|lane| (lane, receive.highest(lane)))
        .filter(|(_, highest)| *highest != CcmpPacketNumber::ZERO)
        .map(|(lane, highest)| std::format!(" {lane:?}:{}", highest.value()))
        .collect()
}

#[cfg(test)]
impl GroupKey {
    fn key(&self) -> std::string::String {
        std::format!("{:?}{}", self.key_id, taken_lanes(&self.receive))
    }
}

#[cfg(test)]
impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    M,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
where
    LinkOf<P, F>: core::fmt::Debug,
    M: core::fmt::Debug,
{
    /// The engine's whole state, read from its private fields, for the
    /// search that merges equal states.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a `String` takes every write"
    )]
    pub(crate) fn key(&self) -> std::string::String {
        use core::fmt::Write;
        let running =
            |name: &str, running: &Places<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, WINDOW>| {
                std::format!(
                    "{name}|{}|{:?} {} {:?}|{}",
                    running.receive.key(running.agreements.deadline()),
                    running.gate.is(),
                    running.keys.describe(),
                    running
                        .groups
                        .iter()
                        .map(|group| group.live().map(GroupKey::key))
                        .collect::<std::vec::Vec<_>>(),
                    running.plane.key()
                )
            };
        let mut key = std::format!(
            "{}|{}|",
            self.budget,
            running(
                match self.data {
                    Data::Stopped => "stopped",
                    Data::Rested => "rested",
                    Data::Flowing(_) => "flowing",
                },
                &self.places
            )
        );
        for entry in &self.entries {
            let _ = match entry {
                Entry::Free => write!(key, "free;"),
                Entry::Linked(linked) => write!(
                    key,
                    "{:?}|{:?}|{:?}|{:?}|{:?}|{:?};",
                    linked.port,
                    linked.numbers.state_key(),
                    // A station is told of no client's state.
                    (PEERS > 1).then_some((linked.heard, linked.told)),
                    // Of one peer no other is held before it.
                    (linked.carriage.is(), (PEERS > 1).then_some(linked.carriage)),
                    linked.hold,
                    // A filter that accepted nothing is as any other.
                    (linked.accepted != RxDuplicateFilter::new()).then_some(linked.accepted)
                ),
            };
        }
        let _ = write!(key, "{}", self.queues.key());
        key
    }
}

mod receive;
pub use receive::{AMSDU_MSDUS, CopyPermit, EthernetSpan, LendPermit, Room, RxRefusal, RxRefusals};
use receive::{Checks, Flow, KeyName, Links, Receive, Ring, Rounded, RxPeer, Senders};

#[cfg(test)]
#[expect(
    clippy::let_underscore_must_use,
    reason = "a result dropped in a test loses no product's value"
)]
mod tests;
