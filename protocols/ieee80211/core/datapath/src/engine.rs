//! The engine's transmit half (`design/engine-contract-2026-11-15.md`,
//! B3e, under `design/port-contract-2026-11-16.md` where the two differ):
//! one sans-IO core an interface, between the port, the network's
//! transport and the interface's controller.
//!
//! **A state is a sum.** The engine is built where it lives
//! ([`Engine::new`] is `const`): the data's state is stopped, or flowing
//! or stopping with everything the running data holds (the plane built
//! with its arenas or the access point's lanes, the gate's and the keys'
//! places, the receive agreements' banks, the rights); a peer's entry is
//! free, or linked with its link. Where a large value is built into a variant (the plane at the
//! data's start, a link at an association, the running data at its stop),
//! the copy is marked at its site for the audit of copies and frames.
//!
//! A controller lent the engine in its step reads a **view of a place** and
//! acts on its variant: a transition is a method of the variant's handle,
//! so it exists only where it may happen, and nothing outlives the step:
//!
//! - [`DataPlace`]: [`StoppedData::flows`]; [`FlowingData::peer`],
//!   [`FlowingData::gate`], [`FlowingData::stop`]; [`StoppingData::poll`];
//! - [`PeerPlace`]: `FreePeer::link`; [`LinkedPeer::unlink`],
//!   [`LinkedPeer::hold`], [`LinkedPeer::release`],
//!   [`LinkedPeer::own_number`], [`LinkedPeer::naming`], and on the
//!   station's form `LinkedPeer::tx_agreement_ended`;
//! - [`NamePlace`]: [`UnnamedTids::name`]; [`DrainingTid::release`];
//!   [`NamedTid::release`], and on the station's form
//!   `NamedTid::tx_agreement`: a TID's agreement begins only on its named
//!   number;
//! - [`GatePlace`]: [`ShutGate::open`]; [`OpenGate::close`]; the closing
//!   ends in the port, and the closed gate goes to the controller
//!   ([`Told::gate_closed`]);
//! - [`KeyPlace`]: [`IdleKey::change`]. A key, a receive agreement and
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
//! the other arena at once when the end allows it, the gate's closing and
//! the key that waits, the intake). The pump makes the installation machine's
//! `Rest` of the answer.
//!
//! An interface's data goes in one of two forms ([`Form`], D1 of the
//! engine's contract): a station's in the port's two arenas ([`Arenas`],
//! the [`DataPlane`]), an access point's as single MPDUs ([`Singles`]), a
//! lane's at a time in its queue's chain of one, until its aggregation.
//! Every frame goes by its memory's handle, its front written into the
//! headroom, and its memory comes home at its settlement.
//!
//! An engine has one interface (step 3 of the plan): its form takes the
//! radio's rights and its interface's bundle (`Form::Rights`) and gives
//! both back at the data's stop.

use core::marker::PhantomData;
use oer_portable_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};

use oer_portable_events::{EventSink, report};
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_contracts_port::{
    AccessPoint as AccessPointRole, ByCategory, DataPlanePort, First, FreeQueue, GateClosed,
    GateIs, GateNow, GateOpen, GroupSlot, HEADROOM, HeaderLen, Ieee80211Capabilities,
    InterfaceLayout, InterfaceRights, InterfaceRole, KeyIs, KeyNow, KeyPlace as PortKeyPlace,
    LinkCommands, LongChain, MpduLength, OneFrame, OnePpdu, PLACES, PairwiseSlot, PortRate,
    PortSink, QueueIs, QueueNow, QueuePlaces, RadioLayout, RadioPort, RadioRights, ReceiveOff,
    Received, RetryPlan, RxHeader, RxMetadata, Second, Signal, SingleEnd, Station as StationRole,
    TbttEvent, TransmitGate, TransmitPort, TxFacts, TxOutcome, UnitHandle,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_installation::{DataStop, Rest};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    RX_BLOCK_ACK_WINDOW, ReplyPlace, RxAgreements, RxBlockAckStorage, RxBlockAckTypes,
};
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::block_ack::frame::ADDBA_ACTION_BODY_LEN;
use oer_protocols_ieee80211_wire::data::{
    DataInterfaceRole, LLC_SNAP_HEADER_LEN, MsduHeader, PeerQos, plan_data_encapsulation,
};
use oer_protocols_ieee80211_wire::frame::{MacHeader, QosAckPolicy};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::{LinkProtection, Spp};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use crate::cost::single_cost;
use crate::events::{DataEvent, DataLoss};
use crate::numbers::{LinkSpace, TxKey, TxNumbers};
use crate::plane::{
    AggregateRates, DataLink, DataPlane, Intake, IntakeRefusal, OutboundMsdu, PlanRates, PpduPlan,
    RateLesson, TxWindow, Waits,
};
use crate::queues::{QueueId, TxQueues};

/// The FCS every MPDU carries on the air (IEEE Std 802.11-2020, 9.2.4.8).
const FCS_LEN: u32 = 4;

/// The network's end of the data path, which the binding implements over
/// the network's own interface. The network names no IEEE 802.11 type: the
/// engine reads an MSDU's Ethernet frame in its memory, and hands it the
/// Ethernet frames of received units. `M` is the network's handle of an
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

    /// The memory comes home: the MSDU was delivered, lost, refused or
    /// copied out. The engine does not rely on what the network does with
    /// it: a turn takes at most `POOL` MSDUs, whatever the network offers.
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
    /// The plan of a single MPDU of an arena's `plan` to `peer`; `None`
    /// when the policy gives none now, and the arena waits.
    fn arena_single<const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        plan: PpduPlan,
    ) -> Option<RetryPlan<PortRate<'id, K>>>;

    /// The rates of an aggregate of an arena's `plan` to `peer`; `None`
    /// when the policy gives none now, and the arena waits.
    fn arena_aggregate<const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        plan: PpduPlan,
    ) -> Option<AggregateRates<'id, K>>;

    /// The retry plan of a single to `peer` of `tid`; `None` when the
    /// policy gives none now, and the MSDU waits.
    fn single<const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        tid: WmmUserPriority,
    ) -> Option<RetryPlan<PortRate<'id, K>>>;

    /// What an end of `peer`'s data teaches.
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        lesson: RateLesson<A, B, D>,
        now: Instant,
    );
}

/// The rates of `peer`'s arenas, as the plane asks them.
struct PeerRates<'a, R, const PEERS: usize> {
    rates: &'a mut R,
    peer: Peer<PEERS>,
}

impl<'id, K, R: Rates<'id, K>, const PEERS: usize> PlanRates<'id, K> for PeerRates<'_, R, PEERS> {
    fn single(&mut self, plan: PpduPlan) -> Option<RetryPlan<PortRate<'id, K>>> {
        self.rates.arena_single(self.peer, plan)
    }

    fn aggregate(&mut self, plan: PpduPlan) -> Option<AggregateRates<'id, K>> {
        self.rates.arena_aggregate(self.peer, plan)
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

    /// The gate's closing ended: the closed gate is the controller's again.
    fn gate_closed(&mut self, gate: GateClosed<'id>);

    /// A key's write that waited for the air is written.
    fn key_ended(&mut self, end: KeyEnd);

    /// The receive agreements owe a reply (an ADDBA Response or a DELBA):
    /// the station's linked peer's `rx_reply` holds it.
    fn reply_owed(&mut self);

    /// A received management frame or EAPOL of `peer` (`None`: of no linked
    /// peer), read in place inside the round: it goes back to the ring
    /// after the call.
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        peer: Option<Peer<PEERS>>,
        frame: &Received<'_, M>,
    );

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

/// What one section is lent: the port, the network's end, the rate policy,
/// the events' sink, the controller's end and the section's one instant.
pub struct Turn<'t, P, N, R, E, C> {
    pub port: &'t mut P,
    pub network: &'t mut N,
    pub rates: &'t mut R,
    pub events: &'t mut E,
    pub told: &'t mut C,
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
pub type StationLayout<const SLOTS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    <Arenas as Form>::Layout<1, SLOTS, GROUPS, AGREEMENTS>;

/// The long chains an engine's layout gives: the plane's two.
pub type EngineLongs = (First, Second);

/// The layout of an access point of `PEERS` clients alone, a pairwise key
/// place a client: what an access point's engine runs on.
pub type AccessPointLayout<
    const PEERS: usize,
    const SLOTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> = <Singles as Form>::Layout<PEERS, SLOTS, GROUPS, AGREEMENTS>;

/// How an interface's data goes: a closed set, a form a role.
pub trait Form: sealed::Sealed {
    /// The role of the interface whose data goes so.
    type Role: InterfaceRole;
    /// What the form holds while its data runs.
    type Running<'id, P: TransmitPort<'id>, const PEERS: usize, const SLOTS: usize>;
    /// What a linked peer's entry keeps of its link.
    type Entry<L, T>;
    /// The interface's pairwise key places as the form holds them while
    /// its data runs, a place a peer.
    type Keys<'id, T, const PEERS: usize>: KeyPlaces;
    /// The rights of the form's layout, the radio's and its interface's
    /// bundle of a pairwise place a peer, which the installation machine
    /// hands over when the data flows and takes back when it stops.
    type Rights<
        'id,
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    >;
    /// The layout of an installation of this form's one interface.
    type Layout<
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    >;
}

/// A station's data, in the port's two arenas.
#[derive(Debug)]
pub struct Arenas;

/// An access point's data, as single MPDUs by their memory's handle.
#[derive(Debug)]
pub struct Singles;

impl sealed::Sealed for Arenas {}
impl sealed::Sealed for Singles {}

impl Form for Arenas {
    type Role = StationRole;
    type Running<'id, P: TransmitPort<'id>, const PEERS: usize, const SLOTS: usize> =
        StationRunning<'id, P, SLOTS>;
    type Entry<L, T> = StationEntry<L>;
    type Keys<'id, T, const PEERS: usize> = StationKey<'id, T>;
    type Rights<
        'id,
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    > = (
        RadioRights<'id, EngineLongs, SLOTS>,
        InterfaceRights<'id, StationRole, PEERS, GROUPS, AGREEMENTS>,
    );
    type Layout<
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    > = RadioLayout<EngineLongs, SLOTS, (InterfaceLayout<StationRole, PEERS, GROUPS, AGREEMENTS>,)>;
}

impl Form for Singles {
    type Role = AccessPointRole;
    type Running<'id, P: TransmitPort<'id>, const PEERS: usize, const SLOTS: usize> =
        ApRunning<'id, P, PEERS, SLOTS>;
    type Entry<L, T> = ClientLink<L>;
    type Keys<'id, T, const PEERS: usize> = ApKeys<'id, PEERS>;
    type Rights<
        'id,
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    > = (
        RadioRights<'id, EngineLongs, SLOTS>,
        InterfaceRights<'id, AccessPointRole, PEERS, GROUPS, AGREEMENTS>,
    );
    type Layout<
        const PEERS: usize,
        const SLOTS: usize,
        const GROUPS: usize,
        const AGREEMENTS: usize,
    > = RadioLayout<
        EngineLongs,
        SLOTS,
        (InterfaceLayout<AccessPointRole, PEERS, GROUPS, AGREEMENTS>,),
    >;
}

/// A station's link to its access point, as its controller links it: the
/// plane's data state, the port's link its arenas open for, and the link's
/// transmit numbers.
pub struct StationLink<L> {
    pub data: DataLink,
    pub port: L,
    pub numbers: TxNumbers,
}

/// What a station's linked entry keeps; the plane holds the link's data
/// state.
pub struct StationEntry<L> {
    port: L,
    numbers: TxNumbers,
}

/// An access point's link to one client: its address, its own, whether it
/// negotiated QoS, the port's link its chains open for and the link's
/// transmit numbers. Its data is open: protection comes with the access
/// point's keys.
pub struct ClientLink<L> {
    pub client: [u8; 6],
    pub access_point: [u8; 6],
    pub qos: PeerQos,
    pub port: L,
    pub numbers: TxNumbers,
}

/// What a station's data holds while it runs: the plane, built with the
/// two long chains and the four queues.
pub struct StationRunning<'id, P: TransmitPort<'id>, const SLOTS: usize> {
    plane: DataPlane<'id, P, SLOTS>,
}

/// What an access point's data holds while it runs: a lane a transmit
/// queue, by its category, and the long chains,
/// which its data does not use until its aggregation.
pub struct ApRunning<'id, P: TransmitPort<'id>, const PEERS: usize, const SLOTS: usize> {
    /// The queues' places, a lane each: free, or its chain of one on the
    /// air with what the engine keeps of its single.
    lanes: QueuePlaces<'id, P, InFlight<'id, P::Caps, PEERS>>,
    chains: (LongChain<'id, First, SLOTS>, LongChain<'id, Second, SLOTS>),
}

/// What the engine keeps of a single in flight, for its end.
struct InFlight<'id, K, const PEERS: usize> {
    queue: QueueId<PEERS>,
    plan: RetryPlan<PortRate<'id, K>>,
    psdu: u32,
}

impl<K, const PEERS: usize> Clone for InFlight<'_, K, PEERS> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K, const PEERS: usize> Copy for InFlight<'_, K, PEERS> {}

/// The station's pairwise key: the contract's place, which holds the
/// link's transmit key of packet numbers `T` exactly while the port's key
/// is installed, and the write that waits for the air.
pub struct StationKey<'id, T> {
    place: PortKeyPlace<'id, StationRole, T>,
    write: KeyWrite<T>,
}

/// The key write the station's key waits for: the engine's own wait for
/// the frames written under the installed key to end. A key is written
/// only while nothing protected is on the air.
enum KeyWrite<T> {
    /// Nothing waits.
    Quiet,
    /// This key is installed once the air is quiet: the installed key's
    /// removal first, then its installation.
    Change(KeyChange<T>),
    /// The data's stop: the installed key is removed once the air is
    /// quiet, and the removal is told.
    Removal,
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
    /// A change or a removal waits for the air.
    Waits,
}

/// What an interface's pairwise key places are while its data runs, as its
/// form holds them, with the write that waits for the air: a closed set.
/// An access point's places wait for nothing.
pub trait KeyPlaces: keys_sealed::Sealed {
    /// Whether a write waits for the air: the intake stops until it is
    /// written.
    fn write_is(&self) -> KeyWriteIs;

    /// The data stops: a change that waits is dropped, and the installed
    /// key's removal waits for the air instead.
    fn stop(&mut self);

    /// The places, as the search that merges equal states names them.
    #[cfg(test)]
    fn describe(&self) -> &'static str;
}

impl<T> KeyPlaces for StationKey<'_, T> {
    fn write_is(&self) -> KeyWriteIs {
        match self.write {
            KeyWrite::Quiet => KeyWriteIs::Quiet,
            KeyWrite::Change(_) | KeyWrite::Removal => KeyWriteIs::Waits,
        }
    }

    fn stop(&mut self) {
        // A change that waits is the stopped link's: it is not installed,
        // and the removal is told in its place.
        let owes = self.write_is() == KeyWriteIs::Waits || self.place.is() == KeyIs::Installed;
        self.write = if owes {
            KeyWrite::Removal
        } else {
            KeyWrite::Quiet
        };
    }

    #[cfg(test)]
    fn describe(&self) -> &'static str {
        match (&self.write, self.place.is()) {
            (KeyWrite::Quiet, KeyIs::Empty) => "empty",
            (KeyWrite::Quiet, KeyIs::Installed) => "installed",
            (KeyWrite::Change(_), KeyIs::Empty) => "empty, installing",
            (KeyWrite::Change(_), KeyIs::Installed) => "installed, changing",
            (KeyWrite::Removal, KeyIs::Empty) => "empty, removal told",
            (KeyWrite::Removal, KeyIs::Installed) => "installed, removing",
        }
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
            KeyWrite::Removal => {
                if let KeyNow::Installed(live) = self.place.now() {
                    live.remove(port, |_old| {});
                }
                Some(KeyEnd::Removed)
            }
            KeyWrite::Change(KeyChange {
                peer,
                key,
                spp,
                transmit,
            }) => {
                let empty = match self.place.now() {
                    KeyNow::Installed(live) => live.remove(port, |_old| {}),
                    KeyNow::Empty(empty) => empty,
                };
                empty.install(port, peer, &key, spp, transmit);
                Some(KeyEnd::Installed)
            }
        }
    }

    /// The link's transmit key, while the port's key is installed and no
    /// write waits: a write that waits stops the intake.
    fn transmit(&mut self) -> Option<&mut T> {
        match self.write {
            KeyWrite::Quiet => self.place.live_mut(),
            KeyWrite::Change(_) | KeyWrite::Removal => None,
        }
    }
}

impl<const PEERS: usize> KeyPlaces for ApKeys<'_, PEERS> {
    fn write_is(&self) -> KeyWriteIs {
        KeyWriteIs::Quiet
    }

    /// Nothing is installed: the clients' keys are the controller's.
    fn stop(&mut self) {}

    #[cfg(test)]
    fn describe(&self) -> &'static str {
        "idle"
    }
}

/// A key the controller installs: the port's entry (its peer, the key and
/// the association's SPP A-MSDU decision) and the link's transmit key of
/// packet numbers.
pub struct KeyChange<T> {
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

/// What a linked peer's entry of form `F` keeps of its link over port `P`.
type EntryOf<'id, P, F, T> = <F as Form>::Entry<
    <P as oer_protocols_ieee80211_contracts_port::TransmitPort<'id>>::Link<<F as Form>::Role>,
    T,
>;

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = fn(&'id ()) -> &'id ();

/// The rights the data's stop gives back: its layout's `R`, and the port
/// `P`'s closing, each queue's right as it was, which the radio's stop
/// takes.
pub type DataRights<'id, P, R> = (R, <P as RadioPort<'id>>::Closing);

impl<'id, I: InterfaceRole, K: Ieee80211Capabilities> RxBlockAckTypes
    for EngineAgreements<'id, I, K>
{
    type Frame = UnitHandle<'id>;
    type Caps = K;
}

/// The receive agreements of the data: `AGREEMENTS` banks, each the port's
/// slot's place, and the reorder's frames (its window; the engine's count
/// keeps a place free for the frame that closes a hole).
type Agreements<'id, I, K, const AGREEMENTS: usize, const WINDOW: usize> =
    RxBlockAckStorage<'id, I, EngineAgreements<'id, I, K>, u8, AGREEMENTS, WINDOW, WINDOW>;

/// The radio's and the interface's rights and parts while the data runs.
struct Running<
    'id,
    F: Form,
    P: TransmitPort<'id>,
    T,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> {
    form: F::Running<'id, P, PEERS, SLOTS>,
    /// The gate the controller lends: shut, open or closing.
    gate: TransmitGate<'id>,
    /// The pairwise key places, with the write that waits for the air.
    keys: F::Keys<'id, T, PEERS>,
    /// The group key slots, empty: the engine holds them idle, its
    /// controller installs the group keys (step 16 does it through the
    /// engine).
    groups: [GroupSlot<'id, F::Role>; GROUPS],
    /// The receive agreements and the reorder: a station's, which phase B
    /// alone admits; an access point's banks stay free.
    agreements: Agreements<'id, F::Role, P::Caps, AGREEMENTS, WINDOW>,
    /// The received units the engine holds for the network.
    receive: Receive<'id>,
    /// The interface's receive rule, off: the engine holds it idle, its
    /// controller asks for its rule (step 16 sets it through the engine).
    rule: ReceiveOff<'id, F::Role>,
}

/// The data's state.
enum Data<
    'id,
    F: Form,
    P: TransmitPort<'id>,
    T,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> {
    /// The installation machine holds the rights.
    Stopped,
    /// The data flows.
    Flowing(Running<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, SLOTS, WINDOW>),
    /// Asked to stop: every link ended; what is on the air or in the gate's
    /// closing ends first.
    Stopping(Running<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, SLOTS, WINDOW>),
}

/// A link's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Carrying {
    /// Its data goes.
    Carrying,
    /// Its data waits: the controller holds the link.
    Held,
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

/// A linked peer: its link, its state, and the BlockAckReqs owed it.
struct Linked<E> {
    link: E,
    carrying: Carrying,
    hold: Hold,
    /// A BlockAckReq owed a TID, to the window's head.
    owed: [Option<SequenceNumber>; 8],
}

/// One entry of the peer table.
enum Entry<E> {
    Free,
    Linked(Linked<E>),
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
}

/// The engine of one interface: `PEERS` peers, a pool of `POOL` MSDUs, the
/// radio's rights and its interface's of a layout of a pairwise key place a
/// peer, `GROUPS` group key slots and `AGREEMENTS` receive agreements, long
/// chains of `SLOTS`, and the
/// receive window `WINDOW` (16 unless the composition names another, from 1
/// to the port's `rx_block_ack_max_window`; the reorder holds a window of
/// frames, `WINDOW < STAGING`).
pub struct Engine<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    /// The MSDUs a section takes at most.
    budget: u8,
    /// The receive half's policy values.
    policy: ReceivePolicy,
    /// The links made: a link's generation, which its receive agreements
    /// belong to.
    links: u8,
    data: Data<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, SLOTS, WINDOW>,
    /// Linked only while the data flows: a stop ends every link.
    entries: [Entry<EntryOf<'id, P, F, T>>; PEERS],
    queues: TxQueues<P::Memory, POOL, PEERS>,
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
pub trait Sections<'id, P: DataPlanePort<'id>, const PEERS: usize> {
    /// The rights of the form's layout: the radio's and its interface's.
    type Rights;
    /// The role of the engine's one interface.
    type Role: InterfaceRole;
    /// The link's transmit key.
    type Key;

    /// The data flows, with its rights.
    fn start(&mut self, _seal: Seal, rights: Self::Rights, idle: ByCategory<P::QueueIdle>);

    /// The queue an MSDU goes into, or why it is refused.
    fn route<N: Network<P::Memory, P::Lent>>(
        &self,
        _seal: Seal,
        network: &N,
        memory: &P::Memory,
    ) -> Result<QueueId<PEERS>, IntakeRefusal>;

    /// Take queued MSDUs into the form's places, counting each taken
    /// against the budget in `taken`: the MSDUs that left their queues
    /// (taken, sent or refused).
    fn fill<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
        taken: &mut u8,
    ) -> u8;

    /// Put the next arena on the air: the plan that went.
    fn publish<N, R: Rates<'id, P::Caps>, E, C>(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Option<PpduPlan>;

    /// The queue the next MSDU would be taken from now.
    fn next_queue(&self, _seal: Seal) -> Option<QueueId<PEERS>>;

    /// Read the end of the form's air and settle it, and serve the port's
    /// transmit facts.
    fn ended<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    );

    /// Write the key that waits, once nothing protected is on the air:
    /// what ended, for the controller; `None` while it waits, or when
    /// nothing waits.
    fn write_key(&mut self, _seal: Seal, port: &mut P) -> Option<KeyEnd>;

    /// The link's transmit key changed: what the form holds unpublished,
    /// written under the old one, goes home first.
    fn keyed<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        port: &mut P,
        network: &mut N,
        events: &mut E,
    );

    /// End the link of `peer`: what the form holds of it goes home.
    fn unlink_form<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        peer: Peer<PEERS>,
        port: &mut P,
        network: &mut N,
        events: &mut E,
    );

    /// The rights back, each queue's right closed as it is, and the data
    /// stopped, when it is stopping, its gate shut and no chain open; else
    /// nothing changes. It does not wait for the air: what is on it is
    /// lost to the data, told to `events`.
    fn stopped(
        &mut self,
        _seal: Seal,
        port: &mut P,
        events: &mut impl EventSink<DataEvent>,
    ) -> Option<DataRights<'id, P, Self::Rights>>;

    /// One receive round over the port, the form's links naming a frame's
    /// peer.
    fn receive_round<N: Network<P::Memory, P::Lent>, R, E, C: Told<'id>>(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest;

    /// Take the next number of `peer`'s link's own space.
    fn own_number(&mut self, _seal: Seal, peer: Peer<PEERS>) -> Option<SequenceNumber>;

    /// Name `tid` of `peer`'s link: its intake waits from now.
    ///
    /// # Errors
    ///
    /// The link has no sequence space per TID; nothing changed.
    fn name_tid(
        &mut self,
        _seal: Seal,
        peer: Peer<PEERS>,
        tid: WmmUserPriority,
    ) -> Result<(), NoSpace>;

    /// Tell each draining TID whose port's places hold nothing of it its
    /// number ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, _seal: Seal, told: &mut C);
}

/// The engine type of a handle's methods.
macro_rules! engine {
    () => {
        Engine<'id, P, F, T, PEERS, POOL, GROUPS, AGREEMENTS, SLOTS, WINDOW>
    };
}

/// A station's engine type.
macro_rules! station {
    () => {
        Engine<'id, P, Arenas, T, 1, POOL, GROUPS, AGREEMENTS, SLOTS, WINDOW>
    };
}

/// An access point's engine type.
macro_rules! access_point {
    () => {
        Engine<'id, P, Singles, T, PEERS, POOL, GROUPS, AGREEMENTS, SLOTS, WINDOW>
    };
}

impl<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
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

    /// The engine of stopped data, taking at most `budget` MSDUs a section
    /// (at least one), its receive half under `policy`: the composition's
    /// policy values. Built in its place, a `const` item or a placed
    /// initializer.
    pub const fn new(budget: u8, policy: ReceivePolicy) -> Self {
        Self {
            budget: if budget == 0 { 1 } else { budget },
            policy,
            links: 0,
            data: Data::Stopped,
            entries: [const { Entry::Free }; PEERS],
            queues: TxQueues::new(),
            _fits: Self::GEOMETRY,
        }
    }

    /// The data's place: what it is now, and the transitions it offers.
    pub fn data(&mut self) -> DataPlace<'_, Self> {
        match self.data {
            Data::Stopped => DataPlace::Stopped(StoppedData(self)),
            Data::Flowing(_) => DataPlace::Flowing(FlowingData(self)),
            Data::Stopping(_) => DataPlace::Stopping(StoppingData(self)),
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
    fn linked_mut(&mut self, peer: Peer<PEERS>) -> Option<&mut Linked<EntryOf<'id, P, F, T>>> {
        match peer.slot(&mut self.entries) {
            Entry::Linked(linked) => Some(linked),
            Entry::Free => None,
        }
    }

    /// The running data's parts, while the data runs or stops.
    const fn running_mut(
        &mut self,
    ) -> Option<&mut Running<'id, F, P, T, PEERS, GROUPS, AGREEMENTS, SLOTS, WINDOW>> {
        match &mut self.data {
            Data::Flowing(running) | Data::Stopping(running) => Some(running),
            Data::Stopped => None,
        }
    }

    /// Whether the places admit the intake: a key's write that waits for
    /// the air and the gate's closing stop it.
    fn admits_intake(&self) -> bool {
        match &self.data {
            Data::Flowing(running) => {
                running.keys.write_is() == KeyWriteIs::Quiet && running.gate.is() != GateIs::Closing
            }
            Data::Stopped | Data::Stopping(_) => false,
        }
    }

    /// The receive refusals, the stopping data's included, for the crate's
    /// search.
    #[cfg(test)]
    pub(crate) fn rx_refusals(&self) -> RxRefusals {
        match &self.data {
            Data::Flowing(running) | Data::Stopping(running) => running.receive.refusals(),
            Data::Stopped => RxRefusals::default(),
        }
    }

    /// The received units the engine holds: waiting for the network, and
    /// retained by the reorder, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_held(&mut self) -> (usize, usize) {
        match &mut self.data {
            Data::Flowing(running) | Data::Stopping(running) => (
                running.receive.waiting(),
                running.agreements.view().retained(),
            ),
            Data::Stopped => (0, 0),
        }
    }

    /// The MSDUs the queues hold.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.queues.count()
    }

    /// Begin the gate's closing, when it is open: nothing new goes from
    /// now.
    fn close_gate<N, R, E, C>(&mut self, turn: &mut Turn<'_, P, N, R, E, C>) {
        let Some(running) = self.running_mut() else {
            return;
        };
        if let GateNow::Open(open) = running.gate.now() {
            open.begin_close(turn.port, turn.now);
        }
    }

    /// The gate's closing polled through the port's sink: the closed gate,
    /// once what was on the air ended.
    fn poll_gate<N, R, E, C: Told<'id>>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Option<GateClosed<'id>> {
        let running = self.running_mut()?;
        let GateNow::Closing(closing) = running.gate.now() else {
            return None;
        };
        closing
            .poll(turn.port, turn.now, &mut Tbtt::of(&mut *turn.told))
            .ok()
            .map(|(_shut, closed)| closed)
    }
}

/// How a key's write ended, as the controller is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyEnd {
    /// The key is installed: protected data goes under it.
    Installed,
    /// The installed key is removed, or a change that waited dropped (the
    /// data's stop): the slot is empty.
    Removed,
}

impl<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> engine!()
where
    Self: Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// The network has MSDUs.
    pub fn offered<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.intake(turn)
    }

    /// The pump's turn: a round a section owed, or a deadline.
    pub fn round<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.advance_places(turn);
        self.intake(turn)
    }

    /// The port's transmit facts: each chain's end, then
    /// the places' waits, then the intake.
    pub fn transmitted<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.ended(Seal(()), facts, tbtt, turn);
        self.advance_places(turn);
        self.intake(turn)
    }

    /// The ring has units: one receive round.
    pub fn received<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let rest = self.receive_round(Seal(()), turn);
        // A wait the round ended (the air quiet for a key) advances.
        self.advance_places(turn);
        rest
    }

    /// The network gave lent units back: one receive round, which takes
    /// them first.
    pub fn returned<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let rest = self.receive_round(Seal(()), turn);
        // A wait the round ended (the air quiet for a key) advances.
        self.advance_places(turn);
        rest
    }

    /// A receive wake's instant: the pressure episode's bound or the ring's
    /// continuation. One receive round.
    pub fn due<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let rest = self.receive_round(Seal(()), turn);
        // A wait the round ended (the air quiet for a key) advances.
        self.advance_places(turn);
        rest
    }

    /// The rights back, when the data is stopping, the gate shut and
    /// nothing the port's.
    fn finish(
        &mut self,
        port: &mut P,
        events: &mut impl EventSink<DataEvent>,
    ) -> DataStop<DataRights<'id, P, F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>>> {
        // The engine's own places are quiet: the stop's round sent back
        // every unit that waited for the network, and a stopping round takes
        // none. The units the network holds are the installation machine's
        // to wait for (`UnitsHome`).
        // `stopped` does not wait for the air: what is on it goes to the
        // radio's stop with its queue's right.
        match self.stopped(Seal(()), port, events) {
            Some(rights) => DataStop::Stopped(rights),
            None => DataStop::Going,
        }
    }

    /// End `peer`'s link: its queued MSDUs go home, its entry is free.
    fn unlink<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        network: &mut N,
        events: &mut E,
    ) {
        while let Some(msdu) = self.queues.pop_peer(peer) {
            report(events, || DataEvent::DataLost(DataLoss::LeftBehind));
            network.home(msdu.memory);
        }
        // Its accounts start anew at its next link (`link`): what is still
        // on the air charges them after this.
        self.unlink_form(Seal(()), peer, port, network, events);
        *peer.slot(&mut self.entries) = Entry::Free;
    }

    /// Link the free `peer`: its entry holds `link`.
    fn link<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        peer: Peer<PEERS>,
        link: EntryOf<'id, P, F, T>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.links = self.links.wrapping_add(1);
        *peer.slot(&mut self.entries) = Entry::Linked(Linked {
            link,
            carrying: Carrying::Carrying,
            hold: Hold::Nothing,
            owed: [None; 8],
        });
        // The peer's accounts start anew: what was on the air when its last
        // link ended charged them after the unlink.
        self.queues.reset_peer(peer);
        self.intake(turn)
    }

    /// What the network offers, into the queues while the pool has room;
    /// what has no link goes back at once. Whether it moved anything.
    ///
    /// Longest run: `POOL` takes a turn. Every take, queued or refused,
    /// counts against `drawn`, which the turn's passes share: a refused
    /// MSDU takes no place, and the network may offer again at once what
    /// it was handed home. What it still offers at the bound stays with it,
    /// and the turn answers `Rest::Round` (`intake`).
    fn drain<N: Network<P::Memory, P::Lent>, R, E: EventSink<DataEvent>, C>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
        drawn: &mut usize,
    ) -> bool {
        let mut moved = false;
        while *drawn < POOL && self.queues.has_room() {
            let Some(memory) = turn.network.take() else {
                break;
            };
            *drawn = drawn.saturating_add(1);
            moved = true;
            match self.route(Seal(()), turn.network, &memory) {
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

    /// The places' waits: the gate's closing polled, the key that waits
    /// written once the air is quiet, what ended told; a stopping data's
    /// next step begun.
    fn advance_places<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) {
        if let Some(closed) = self.poll_gate(turn) {
            turn.told.gate_closed(closed);
        }
        if let Some(end) = self.write_key(Seal(()), turn.port) {
            // What the arenas hold unpublished was written under the old
            // key: it goes home, its numbers back.
            self.keyed(Seal(()), turn.port, turn.network, turn.events);
            turn.told.key_ended(end);
            self.queues.unblock();
        }
        if let Data::Stopping(_) = self.data {
            self.advance_stop(turn);
        }
    }

    /// The stopping data's next step: the installed key's removal waits for
    /// the air, then the open gate closes.
    fn advance_stop<N, R, E, C>(&mut self, turn: &mut Turn<'_, P, N, R, E, C>) {
        let Some(running) = self.running_mut() else {
            return;
        };
        if running.keys.write_is() == KeyWriteIs::Quiet {
            self.close_gate(turn);
        }
    }

    /// The intake: drain, fill, publish, again while it moved something,
    /// within one budget. A round is owed when the budget ran out with more
    /// to take, or the turn took its `POOL` from the network.
    ///
    /// Longest run: budget + `POOL` + 2 passes. A pass goes on only when it
    /// moved something: a take from the network (at most `POOL` a turn,
    /// `drain`), an MSDU into the form (at most the budget a turn, `fill`),
    /// or a publication (at most one a turn: a published arena is on the
    /// air until its end, which no pass brings); one more pass finds
    /// nothing.
    fn intake<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.tell_drained(Seal(()), turn.told);
        let mut taken = 0;
        let mut drawn = 0;
        loop {
            let drained = self.drain(turn, &mut drawn);
            let filled = self.fill(Seal(()), turn, &mut taken);
            let published = self.publish(Seal(()), turn);
            if !drained && filled == 0 && published.is_none() {
                break;
            }
        }
        if (taken >= self.budget && self.next_queue(Seal(())).is_some()) || drawn >= POOL {
            Rest::Round
        } else {
            Rest::Wake(None)
        }
    }
}
/// What the data is now: a view of the engine's own place, lent for the
/// step.
pub enum DataPlace<'a, E> {
    /// The installation machine holds the rights: the data flows when it
    /// hands them over.
    Stopped(StoppedData<'a, E>),
    /// The data flows: its peers and its gate.
    Flowing(FlowingData<'a, E>),
    /// The data's stop runs: what is still the port's ends first.
    Stopping(StoppingData<'a, E>),
}

/// The stopped data's handle.
pub struct StoppedData<'a, E>(&'a mut E);

/// The flowing data's handle.
pub struct FlowingData<'a, E>(&'a mut E);

/// The stopping data's handle.
pub struct StoppingData<'a, E>(&'a mut E);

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
pub struct RxReply<'a, E> {
    engine: &'a mut E,
    body: [u8; ADDBA_ACTION_BODY_LEN],
    place: ReplyPlace,
}

impl<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> RxReply<'_, engine!()>
{
    /// The Action body to send.
    pub const fn body(&self) -> &[u8; ADDBA_ACTION_BODY_LEN] {
        &self.body
    }

    /// The reply went: it is owed no more.
    pub fn sent(self) {
        if let Data::Flowing(running) | Data::Stopping(running) = &mut self.engine.data {
            running.agreements.view().sent(self.place);
        }
    }
}

/// What the gate's place is now.
pub enum GatePlace<'a, E> {
    /// The controller holds it, closed.
    Shut(ShutGate<'a, E>),
    /// The engine holds it open.
    Open(OpenGate<'a, E>),
    /// Its closing runs in the port; it ends in [`Told::gate_closed`].
    Closing(ClosingGate<'a, E>),
}

/// A shut gate's handle.
pub struct ShutGate<'a, E>(&'a mut E);

/// An open gate's handle.
pub struct OpenGate<'a, E>(&'a mut E);

/// A closing gate's handle: it offers no transition.
pub struct ClosingGate<'a, E>(PhantomData<&'a mut E>);

/// What the station's key place is now.
pub enum KeyPlace<'a, E> {
    /// No write waits: a key may be installed.
    Idle(IdleKey<'a, E>),
    /// A key's write waits for the air; it ends in [`Told::key_ended`].
    Changing(ChangingKey<'a, E>),
}

/// The idle key place's handle.
pub struct IdleKey<'a, E>(&'a mut E);

/// A changing key's handle: it offers no transition.
pub struct ChangingKey<'a, E>(PhantomData<&'a mut E>);

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// The receive refusals counted so far, by reason.
    pub fn refusals(&self) -> RxRefusals {
        match &self.0.data {
            Data::Flowing(running) | Data::Stopping(running) => running.receive.refusals(),
            Data::Stopped => RxRefusals::default(),
        }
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

    /// The gate's place.
    pub fn gate(&mut self) -> GatePlace<'_, engine!()> {
        let engine = &mut *self.0;
        let is = engine
            .running_mut()
            .map_or(GateIs::Shut, |running| running.gate.is());
        match is {
            GateIs::Open => GatePlace::Open(OpenGate(engine)),
            GateIs::Closing => GatePlace::Closing(ClosingGate(PhantomData)),
            GateIs::Shut => GatePlace::Shut(ShutGate(engine)),
        }
    }

    /// Stop the data, as the installation machine asks: every link ends,
    /// its queued and unpublished data goes home, the receive agreements
    /// end, the installed key is removed once the air is quiet, then an
    /// open gate closes. The rights come back once nothing is the port's;
    /// until
    /// then the answer is [`DataStop::Going`], and the machine asks again
    /// ([`StoppingData::poll`]).
    pub fn stop<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> DataStop<DataRights<'id, P, F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>>> {
        let engine = self.0;
        for peer in Peer::<PEERS>::every() {
            if let Entry::Linked(_) = peer.entry(&engine.entries) {
                engine.unlink(peer, turn.port, turn.network, turn.events);
            }
        }
        engine.data = match core::mem::replace(&mut engine.data, Data::Stopped) {
            // The data's parts move into the stopping variant: a copy of
            // the running data, once a stop.
            Data::Flowing(running) => Data::Stopping(running),
            other => other,
        };
        // A key's change that waits is dropped; the installed key's removal
        // waits for the air instead.
        if let Some(running) = engine.running_mut() {
            running.keys.stop();
        }
        // What waited for the network, what the reorder retains and what the
        // ring holds go back. A stopping round leaves nothing waiting; what
        // the ring stages after it goes back in the round of the machine's
        // next poll.
        let _: Rest = engine.receive_round(Seal(()), turn);
        engine.advance_places(turn);
        // With no link, what the network still offers goes back, up to
        // `POOL` takes; what it offers past them stays its own.
        let mut drawn = 0;
        engine.drain(turn, &mut drawn);
        engine.finish(turn.port, turn.events)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> StoppingData<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// The machine asks the data's stop again: the gate's closing is
    /// polled, and the rights come back once nothing is the port's.
    pub fn poll<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> DataStop<DataRights<'id, P, F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>>> {
        let engine = self.0;
        engine.advance_places(turn);
        // The ring's next units go back unread; the machine polls again
        // until the rights come home.
        let _: Rest = engine.receive_round(Seal(()), turn);
        engine.finish(turn.port, turn.events)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> LinkedPeer<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// End the link: its queued data goes home.
    pub fn unlink<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let Self { engine, peer } = self;
        engine.unlink(peer, turn.port, turn.network, turn.events);
        // The link's receive agreements end: what the reorder retains goes
        // back, and their ends begin.
        let received = engine.receive_round(Seal(()), turn);
        engine.advance_places(turn);
        earliest(received, engine.intake(turn))
    }

    /// Change the linked entry, then run a receive round (a hold or its
    /// release changes what the units that wait may do: a held link's are
    /// refused at the head, and the head's bound stays armed) and the
    /// intake. The handle borrows the engine, so the peer is linked while
    /// the handle lives.
    fn change<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
        change: impl FnOnce(&mut Linked<EntryOf<'id, P, F, T>>),
    ) -> Rest {
        if let Some(linked) = self.engine.linked_mut(self.peer) {
            change(linked);
        }
        self.engine.queues.unblock();
        let received = self.engine.receive_round(Seal(()), turn);
        self.engine.advance_places(turn);
        earliest(received, self.engine.intake(turn))
    }

    /// Hold the link's data.
    pub fn hold<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.change(turn, |linked| linked.carrying = Carrying::Held)
    }

    /// Let it go again.
    pub fn release<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        self.change(turn, |linked| linked.carrying = Carrying::Carrying)
    }

    /// Take the next number of the link's own space, for a frame of the
    /// controller that carries it (management, EAPOL, a non-QoS BSS's data).
    /// `None` never for a linked peer's handle, which borrows the engine.
    pub fn own_number(&mut self) -> Option<SequenceNumber> {
        self.engine.own_number(Seal(()), self.peer)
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

    /// The BlockAckReq owed for `tid`, to its window's head.
    pub fn bar_owed(&mut self, tid: WmmUserPriority) -> Option<SequenceNumber> {
        self.engine
            .linked_mut(self.peer)
            .and_then(|linked| *tid.select(&linked.owed))
    }

    /// The BlockAckReq owed for `tid` went: it is owed no more.
    pub fn bar_sent(&mut self, tid: WmmUserPriority) {
        if let Some(linked) = self.engine.linked_mut(self.peer) {
            *tid.select_mut(&mut linked.owed) = None;
        }
    }

    /// The reply the receive agreements owe the peer (an ADDBA Response
    /// or a DELBA body), when they owe one: the controller sends it, then
    /// says so ([`RxReply::sent`]).
    pub fn rx_reply(&mut self) -> Option<RxReply<'_, engine!()>> {
        let (Data::Flowing(running) | Data::Stopping(running)) = &mut self.engine.data else {
            return None;
        };
        let reply = running.agreements.view().next_reply()?;
        Some(RxReply {
            engine: &mut *self.engine,
            body: reply.body,
            place: reply.place,
        })
    }

    /// The link's state, for the crate's search.
    #[cfg(test)]
    pub(crate) fn is_held(&mut self) -> bool {
        self.engine
            .linked_mut(self.peer)
            .is_some_and(|linked| linked.carrying == Carrying::Held)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> UnnamedTids<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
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
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Result<Rest, NoSpace> {
        let Self { engine, peer } = self;
        engine.name_tid(Seal(()), peer, tid)?;
        Ok(engine.intake(turn))
    }
}
impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> DrainingTid<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The controller releases the name before its number was told: the
    /// TID's intake goes on.
    pub fn release<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }
}
impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> NamedTid<'a, engine!(), PEERS>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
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
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }
}

/// A name's hold ends: the TID's intake goes on.
fn unhold<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    N: Network<P::Memory, P::Lent>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
>(
    engine: &mut engine!(),
    peer: Peer<PEERS>,
    turn: &mut Turn<'_, P, N, R, E, C>,
) -> Rest
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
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
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> ShutGate<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// Open the closed gate the controller lends: chains go.
    pub fn open<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        gate: GateClosed<'id>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let engine = self.0;
        if let Some(running) = engine.running_mut()
            && let GateNow::Shut(shut) = running.gate.now()
        {
            shut.open(turn.port, gate);
        }
        engine.intake(turn)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> OpenGate<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// Close the gate: nothing new goes, and the port closes it once its
    /// air is quiet; the closed gate then goes to the controller
    /// ([`Told::gate_closed`]).
    pub fn close<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let engine = self.0;
        engine.close_gate(turn);
        engine.intake(turn)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> StoppedData<'a, engine!()>
where
    engine!(): Sections<
            'id,
            P,
            PEERS,
            Rights = F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
            Key = T,
            Role = F::Role,
        >,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// The data flows: the installation machine hands its rights over.
    pub fn flows(
        self,
        rights: F::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>,
        idle: ByCategory<P::QueueIdle>,
    ) -> FlowingData<'a, engine!()> {
        let engine = self.0;
        engine.start(Seal(()), rights, idle);
        FlowingData(engine)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> FreePeer<'a, station!(), 1>
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the access point: the plane takes the link's data state, the
    /// entry the port's link and the numbers. Its data goes while the gate
    /// is open.
    pub fn link<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        link: StationLink<P::Link<StationRole>>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let Self { engine, peer } = self;
        let StationLink {
            data,
            port,
            numbers,
        } = link;
        if let Data::Flowing(running) = &mut engine.data {
            // The link's data state into the plane's variant: a copy, once
            // an association.
            running.form.plane.link(data);
        }
        engine.link(peer, StationEntry { port, numbers }, turn)
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> FreePeer<'a, access_point!(), PEERS>
where
    P: DataPlanePort<'id, Layout = AccessPointLayout<PEERS, SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::Denial: Copy,
{
    /// Link the client.
    pub fn link<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        link: ClientLink<P::Link<AccessPointRole>>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let Self { engine, peer } = self;
        engine.link(peer, link, turn)
    }
}

/// The station's key: its link's pairwise key, changed once the air is
/// quiet.
impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> LinkedPeer<'a, station!(), 1>
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The key's place.
    pub fn key(&mut self) -> KeyPlace<'_, station!()> {
        let engine = &mut *self.engine;
        match engine.running_mut() {
            Some(running) if running.keys.write_is() == KeyWriteIs::Waits => {
                KeyPlace::Changing(ChangingKey(PhantomData))
            }
            _ => KeyPlace::Idle(IdleKey(engine)),
        }
    }
}

impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> IdleKey<'a, station!()>
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Install `change` as the link's key: the intake stands, and once
    /// nothing protected is on the air the installed key is removed, when
    /// there is one, and `change` installed at once; then what the arenas
    /// hold unpublished goes home and the key is the link's
    /// ([`Told::key_ended`]).
    pub fn change<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        change: KeyChange<T>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let engine = self.0;
        // The handle is an idle place's: the change waits for the air, and
        // is written at once when it is quiet.
        if let Some(running) = engine.running_mut() {
            running.keys.write = KeyWrite::Change(change);
        }
        engine.advance_places(turn);
        engine.intake(turn)
    }
}

/// A station's named TID begins its transmit agreement: the arenas' form
/// alone aggregates.
impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> NamedTid<'a, station!(), 1>
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID's transmit agreement is operational with a window of
    /// `size`, 1 to 64. Its head is the number told: the ADDBA Request's
    /// Starting Sequence Number, which the peer counts from (IEEE Std
    /// 802.11-2020, 10.25.2). The name's hold ends.
    pub fn tx_agreement<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        self,
        size: u16,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let Self {
            engine,
            peer,
            tid,
            number,
        } = self;
        if let Data::Flowing(running) = &mut engine.data {
            running
                .form
                .plane
                .agreement(tid, Some(TxWindow { head: number, size }));
        }
        unhold(engine, peer, turn)
    }
}

/// The station's transmit agreements: the arenas' form alone aggregates.
impl<
    'a,
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> LinkedPeer<'a, station!(), 1>
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The TID's transmit agreement ended.
    pub fn tx_agreement_ended<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let engine = &mut *self.engine;
        if let Data::Flowing(running) = &mut engine.data {
            running.form.plane.agreement(tid, None);
        }
        engine.queues.unblock();
        engine.intake(turn)
    }
}

impl<
    'id,
    P: DataPlanePort<'id>,
    T,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> station!()
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
{
    /// The port's A-MPDU limits at the rate the aggregate rate selection
    /// gives now: the arenas' fill follows them.
    pub fn aggregate_rate(&mut self, rate: &crate::plane::AggregateRate) {
        if let Data::Flowing(running) | Data::Stopping(running) = &mut self.data {
            running.form.plane.aggregate_rate(Some(*rate));
        }
    }
}

/// A station: its access point's link in the plane.
impl<
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> Sections<'id, P, 1> for station!()
where
    P: DataPlanePort<'id, Layout = StationLayout<SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Rights = <Arenas as Form>::Rights<'id, 1, SLOTS, GROUPS, AGREEMENTS>;
    type Role = StationRole;
    type Key = T;

    fn start(&mut self, _seal: Seal, rights: Self::Rights, idle: ByCategory<P::QueueIdle>) {
        let (
            RadioRights { chains, queues },
            InterfaceRights {
                pairwise: [pairwise],
                groups,
                agreements,
                receive: rule,
            },
        ) = rights;
        // The plane is built with the arenas into the flowing variant: a
        // copy, once the data's start.
        self.data = Data::Flowing(Running {
            form: StationRunning {
                plane: DataPlane::new(chains, queues, idle),
            },
            gate: TransmitGate::shut(),
            keys: StationKey::new(pairwise),
            groups,
            agreements: RxBlockAckStorage::new(agreements, self.policy.gap),
            receive: Receive::new(self.policy.late),
            rule,
        });
    }

    fn route<N: Network<P::Memory, P::Lent>>(
        &self,
        _seal: Seal,
        network: &N,
        memory: &P::Memory,
    ) -> Result<QueueId<1>, IntakeRefusal> {
        let (Data::Flowing(running), [Entry::Linked(_)]) = (&self.data, &self.entries) else {
            return Err(IntakeRefusal::NoLink);
        };
        running
            .form
            .plane
            .tid(network.priority(memory))
            .map(QueueId::of_tid)
            .ok_or(IntakeRefusal::NoAdmittedAccessCategory)
    }

    fn fill<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
        taken: &mut u8,
    ) -> u8 {
        if !self.admits_intake() {
            return 0;
        }
        let Self {
            data: Data::Flowing(running),
            entries:
                [
                    Entry::Linked(Linked {
                        link,
                        carrying: Carrying::Carrying,
                        hold,
                        ..
                    }),
                ],
            queues,
            budget,
            policy: _,
            links: _,
            _fits: _,
        } = self
        else {
            return 0;
        };
        let Running {
            form: StationRunning { plane, .. },
            keys,
            ..
        } = running;
        // The link's transmit key exists while the port's key is
        // installed; a key's write that waits stops the intake.
        let mut key = keys.transmit();
        let hold = hold.tid().map(QueueId::of_tid);
        let mut moved: u8 = 0;
        while *taken < *budget {
            let queue = match plane.standby_tid() {
                // The standby's TID goes on, or nothing does.
                Some(tid) => {
                    let queue = QueueId::of_tid(tid);
                    if !queues.ready(queue) || Some(queue) == hold {
                        break;
                    }
                    queue
                }
                None => match queues.select(hold) {
                    Some(queue) => queue,
                    None => break,
                },
            };
            let Some(msdu) = queues.pop(queue) else {
                break;
            };
            *taken = taken.saturating_add(1);
            match plane.intake(
                turn.port,
                &link.port,
                msdu,
                &mut link.numbers,
                key.as_deref_mut(),
                turn.now,
            ) {
                Intake::Taken(_) => moved = moved.saturating_add(1),
                Intake::Wait(msdu, why) => {
                    if let Err(msdu) = queues.push_front(queue, msdu) {
                        report(turn.events, || DataEvent::DataLost(DataLoss::Overflow));
                        turn.network.home(msdu.memory);
                    }
                    match why {
                        // Only this TID waits for its window.
                        Waits::Window => queues.block(queue),
                        Waits::Arena | Waits::Standby => break,
                    }
                }
                Intake::Refused { memory, reason } => {
                    moved = moved.saturating_add(1);
                    report(turn.events, || DataEvent::MsduRefused(reason));
                    turn.network.home(memory);
                }
            }
        }
        moved
    }

    fn publish<N, R: Rates<'id, P::Caps>, E, C>(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Option<PpduPlan> {
        let Self {
            data:
                Data::Flowing(Running {
                    form: StationRunning { plane, .. },
                    gate,
                    keys,
                    ..
                }),
            entries:
                [
                    Entry::Linked(Linked {
                        carrying: Carrying::Carrying,
                        ..
                    }),
                ],
            ..
        } = self
        else {
            return None;
        };
        // Nothing goes while a key's write waits for the air.
        if keys.write_is() == KeyWriteIs::Waits {
            return None;
        }
        let gate = gate.open_gate()?;
        let rates = &mut *turn.rates;
        plane.publication(
            turn.port,
            gate,
            turn.now,
            &mut PeerRates {
                rates,
                peer: ACCESS_POINT,
            },
        )
    }

    fn next_queue(&self, _seal: Seal) -> Option<QueueId<1>> {
        // A named TID's queue waits for its name's end.
        let hold = match &self.entries {
            [Entry::Linked(linked)] => linked.hold.tid().map(QueueId::of_tid),
            [Entry::Free] => None,
        };
        match &self.data {
            Data::Flowing(_) => self.queues.select(hold),
            _ => None,
        }
    }

    fn ended<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) {
        let Self {
            data: Data::Flowing(running) | Data::Stopping(running),
            entries,
            queues,
            ..
        } = self
        else {
            // Stopped data has nothing of the port's.
            return;
        };
        let Running {
            form: StationRunning { plane, .. },
            gate,
            keys,
            ..
        } = running;
        // Nothing goes while a key's write waits for the air.
        let gate = if keys.write_is() == KeyWriteIs::Waits {
            None
        } else {
            gate.open_gate()
        };
        let network = &mut *turn.network;
        let settled = plane.completed(
            turn.port,
            facts,
            gate,
            turn.now,
            &mut PeerRates {
                rates: &mut *turn.rates,
                peer: ACCESS_POINT,
            },
            |memory| network.home(memory),
            turn.events,
        );
        if let Some(settled) = settled {
            if let Some(lesson) = settled.lesson {
                turn.rates.learn(ACCESS_POINT, lesson, turn.now);
            }
            queues.charge(QueueId::of_tid(settled.tid), settled.cost);
            if let (Some((tid, head)), [Entry::Linked(linked)]) = (settled.bar, entries) {
                *tid.select_mut(&mut linked.owed) = Some(head);
            }
            queues.unblock();
        }
        turn.port
            .serve(facts, tbtt, turn.now, &mut Tbtt::of(&mut *turn.told));
    }

    fn write_key(&mut self, _seal: Seal, port: &mut P) -> Option<KeyEnd> {
        let (Data::Flowing(running) | Data::Stopping(running)) = &mut self.data else {
            return None;
        };
        // A key is written only while nothing protected is on the air: the
        // frames written under the installed key ended first.
        if running.form.plane.on_air() {
            return None;
        }
        running.keys.write(port)
    }

    fn keyed<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        port: &mut P,
        network: &mut N,
        events: &mut E,
    ) {
        // What the arenas hold unpublished was written under the old key:
        // it goes home; the arena on the air settles at its end.
        let (Data::Flowing(running) | Data::Stopping(running)) = &mut self.data else {
            return;
        };
        let plane = &mut running.form.plane;
        let withdrawn = plane.withdraw_unpublished(port, |memory| network.home(memory), events);
        let [Entry::Linked(linked)] = &mut self.entries else {
            return;
        };
        for tid in WmmUserPriority::ALL {
            let went = tid.select(&withdrawn);
            // A number never transmitted named nothing to anyone: the
            // TID's counter goes back to the oldest of them, when they are
            // its last draws. A named TID's places hold nothing of it, so
            // nothing sets it back below its told number.
            if let Some(next) = went.rewind_to(linked.link.numbers.next(tid)) {
                linked.link.numbers.rewind(tid, next);
                plane.rewound(tid, next);
            }
            // A number that was transmitted was seen: a BlockAckReq to the
            // window's new head is owed.
            if went.transmitted
                && let Some(head) = plane.rehead(tid)
            {
                *tid.select_mut(&mut linked.owed) = Some(head);
            }
        }
    }

    fn unlink_form<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        _peer: Peer<1>,
        port: &mut P,
        network: &mut N,
        events: &mut E,
    ) {
        // The arena on the air settles at its end, its frames released.
        if let Data::Flowing(running) | Data::Stopping(running) = &mut self.data {
            running
                .form
                .plane
                .stop(port, |memory| network.home(memory), events);
        }
    }

    fn stopped(
        &mut self,
        _seal: Seal,
        port: &mut P,
        events: &mut impl EventSink<DataEvent>,
    ) -> Option<DataRights<'id, P, Self::Rights>> {
        let Data::Stopping(Running {
            form: StationRunning { plane, .. },
            gate,
            keys,
            agreements,
            ..
        }) = &mut self.data
        else {
            return None;
        };
        // The gate shut, the key removed and nothing it waits for, no chain
        // open, and no frame the reorder retains: the stop's round took
        // them back.
        let ready = gate.is() == GateIs::Shut
            && keys.write_is() == KeyWriteIs::Quiet
            && keys.place.is() == KeyIs::Empty
            && plane.givable().is_ok()
            && agreements.view().retained() == 0;
        if !ready {
            return None;
        }
        // The running data moves out of its variant: a copy, once the
        // data's stop.
        let Data::Stopping(running) = core::mem::replace(&mut self.data, Data::Stopped) else {
            // Checked stopping above: this does not happen.
            return None;
        };
        let Running {
            form: StationRunning { plane },
            gate,
            keys,
            groups,
            agreements,
            receive,
            rule,
        } = running;
        // Checked empty above: the slot comes back.
        let pairwise = match keys.place.into_slot() {
            Ok(slot) => slot,
            Err(place) => {
                // Checked empty above: this does not happen. Should it, the
                // data stays stopping with every part.
                self.data = Data::Stopping(Running {
                    form: StationRunning { plane },
                    gate,
                    keys: StationKey {
                        place,
                        write: keys.write,
                    },
                    groups,
                    agreements,
                    receive,
                    rule,
                });
                return None;
            }
        };
        match plane.into_rights(port, events) {
            Ok((chains, queues, rights)) => {
                // A running agreement ends through the port; the frames the
                // reorder retained are none, checked above.
                let (agreements, _retained) = agreements.into_slots(port);
                Some((
                    (
                        RadioRights { chains, queues },
                        InterfaceRights {
                            pairwise: [pairwise],
                            groups,
                            agreements,
                            receive: rule,
                        },
                    ),
                    rights,
                ))
            }
            Err(plane) => {
                // Checked givable above: this does not happen. Should it,
                // the data stays stopping with every part.
                self.data = Data::Stopping(Running {
                    form: StationRunning { plane },
                    gate,
                    keys: StationKey::new(pairwise),
                    groups,
                    agreements,
                    receive,
                    rule,
                });
                None
            }
        }
    }

    fn receive_round<N: Network<P::Memory, P::Lent>, R, E, C: Told<'id>>(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let (flow, running) = match &mut self.data {
            Data::Flowing(running) => (Flow::Flowing, running),
            Data::Stopping(running) => (Flow::Stopping, running),
            Data::Stopped => return Rest::Wake(None),
        };
        let Running {
            form: StationRunning { plane, .. },
            receive,
            agreements,
            ..
        } = running;
        // The access point's frames to the station or to a group, while it
        // is linked.
        let link = plane.current().map(|link| {
            (
                link.header.bssid(),
                link.header.source(),
                link.header.protection(),
                link.header.peer_qos(),
            )
        });
        let carrying = match &self.entries {
            [Entry::Linked(linked)] => Some(linked.carrying),
            [Entry::Free] => None,
        };
        // A QoS link admits receive agreements; without a link, or a BSSID
        // that is no individual address, the agreements end.
        let bssid = link.and_then(|(bssid, ..)| Bssid::new(IndividualAddress::new(bssid)?));
        let reorder = Reorder {
            agreements,
            local: link.map_or([0; 6], |(_, own, ..)| own.octets()),
            bssid,
            admitted: match link {
                Some((.., PeerQos::Qos)) => RxAgreements::Admitted,
                _ => RxAgreements::Declined,
            },
            link: carrying.and(bssid).map(|_| self.links),
        };
        receive.round(
            turn.port,
            turn.network,
            turn.told,
            turn.now,
            Links {
                flow,
                peer_of: |header: &RxHeader| {
                    let (bssid, own, protection, _) = link?;
                    let to_us =
                        header.receiver == own || IndividualAddress::new(header.receiver).is_none();
                    (header.transmitter == bssid && to_us).then_some(RxPeer {
                        peer: ACCESS_POINT,
                        protection,
                        carrying: carrying?,
                    })
                },
                reorder: Reordering::Station(reorder),
            },
        )
    }

    fn own_number(&mut self, _seal: Seal, _peer: Peer<1>) -> Option<SequenceNumber> {
        match &mut self.entries {
            [Entry::Linked(linked)] => linked.link.numbers.take(LinkSpace::Station),
            [Entry::Free] => None,
        }
    }

    fn name_tid(
        &mut self,
        _seal: Seal,
        _peer: Peer<1>,
        tid: WmmUserPriority,
    ) -> Result<(), NoSpace> {
        match &mut self.entries {
            [Entry::Linked(linked)] if linked.link.numbers.qos() => {
                linked.hold = Hold::Draining(tid);
                Ok(())
            }
            _ => Err(NoSpace),
        }
    }

    fn tell_drained<C: Told<'id>>(&mut self, _seal: Seal, told: &mut C) {
        let (Data::Flowing(running), [Entry::Linked(linked)]) = (&self.data, &mut self.entries)
        else {
            return;
        };
        let Hold::Draining(tid) = linked.hold else {
            return;
        };
        if running.form.plane.oldest_held(tid).is_some() {
            return;
        }
        let number = linked.link.numbers.next(tid);
        linked.hold = Hold::Named(tid, number);
        told.tid_named(ACCESS_POINT, tid, number);
    }
}

/// An access point: its clients' data as single MPDUs, a lane's at a
/// time, by their memory's handle.
impl<
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> Sections<'id, P, PEERS> for access_point!()
where
    P: DataPlanePort<'id, Layout = AccessPointLayout<PEERS, SLOTS, GROUPS, AGREEMENTS>>,
    P::Ack: Copy,
    P::Denial: Copy,
{
    type Rights = <Singles as Form>::Rights<'id, PEERS, SLOTS, GROUPS, AGREEMENTS>;
    type Role = AccessPointRole;
    type Key = T;

    fn start(&mut self, _seal: Seal, rights: Self::Rights, idle: ByCategory<P::QueueIdle>) {
        let (
            RadioRights { chains, queues },
            InterfaceRights {
                pairwise,
                groups,
                agreements,
                receive: rule,
            },
        ) = rights;
        self.data = Data::Flowing(Running {
            form: ApRunning {
                lanes: QueuePlaces::new(queues, idle),
                chains,
            },
            gate: TransmitGate::shut(),
            // The access point's clients' keys are its controller's: the
            // engine holds their places idle until step 16 installs them
            // through it.
            keys: ApKeys(pairwise),
            groups,
            agreements: RxBlockAckStorage::new(agreements, self.policy.gap),
            receive: Receive::new(self.policy.late),
            rule,
        });
    }

    fn route<N: Network<P::Memory, P::Lent>>(
        &self,
        _seal: Seal,
        network: &N,
        memory: &P::Memory,
    ) -> Result<QueueId<PEERS>, IntakeRefusal> {
        let Data::Flowing(_) = self.data else {
            return Err(IntakeRefusal::NoLink);
        };
        let frame = network.frame(memory, network.length(memory));
        let (header, _) = MsduHeader::parse(frame).map_err(|_| IntakeRefusal::ShortFrame)?;
        let found = Peer::<PEERS>::every().find_map(|peer| match peer.entry(&self.entries) {
            Entry::Linked(linked) if Eui48::new(linked.link.client) == header.destination => {
                Some((peer, linked.link.qos))
            }
            _ => None,
        });
        let Some((peer, qos)) = found else {
            return Err(IntakeRefusal::NoLink);
        };
        let tid = match qos {
            PeerQos::Qos => network.priority(memory),
            PeerQos::NonQos => WmmUserPriority::UP0,
        };
        Ok(QueueId::new(peer, tid))
    }

    fn fill<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
        taken: &mut u8,
    ) -> u8 {
        let mut moved: u8 = 0;
        let budget = self.budget;
        // Longest run: `budget` takes and `QueueId::<PEERS>::COUNT` blocks.
        // Each turn takes an MSDU, counted against the budget, or blocks a
        // queue, counted here, so the loop ends within `budget + PEERS × 8`
        // turns whatever the queues' masks say; `select`'s order is kept.
        let mut blocks: usize = 0;
        while *taken < budget && blocks < QueueId::<PEERS>::COUNT {
            let Self {
                data,
                entries,
                queues,
                ..
            } = self;
            let Data::Flowing(Running {
                form: ApRunning { lanes, .. },
                gate,
                ..
            }) = data
            else {
                break;
            };
            let Some(gate) = gate.open_gate() else {
                break;
            };
            let Some(queue) = queues.select(None) else {
                break;
            };
            let tid = queue.tid();
            // The queue's lane and its link, asked once: a free lane's proof
            // goes to the send.
            let (QueueNow::Free(free), Entry::Linked(linked)) = (
                lanes.at_mut(tid.access_category()).state(),
                queue.peer().slot(entries),
            ) else {
                // This queue waits for its hardware queue, or for its link.
                queues.block(queue);
                blocks = blocks.saturating_add(1);
                continue;
            };
            if linked.carrying != Carrying::Carrying || linked.hold.tid() == Some(tid) {
                // Its link carries nothing of it now.
                queues.block(queue);
                blocks = blocks.saturating_add(1);
                continue;
            }
            let Some(msdu) = queues.pop(queue) else {
                break;
            };
            *taken = taken.saturating_add(1);
            moved = moved.saturating_add(1);
            Self::send(free, gate, linked, queues, queue, msdu, turn);
        }
        moved
    }

    fn publish<N, R: Rates<'id, P::Caps>, E, C>(
        &mut self,
        _seal: Seal,
        _turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Option<PpduPlan> {
        // A single goes as it is written: no arena is published.
        None
    }

    fn next_queue(&self, _seal: Seal) -> Option<QueueId<PEERS>> {
        let Data::Flowing(running) = &self.data else {
            return None;
        };
        self.queues.select(None).filter(|queue| {
            running.form.lanes.at(queue.tid().access_category()).now() == QueueIs::Free
        })
    }

    fn ended<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        &mut self,
        _seal: Seal,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) {
        let Self {
            data: Data::Flowing(running) | Data::Stopping(running),
            queues,
            ..
        } = self
        else {
            // Stopped data has nothing of the port's.
            return;
        };
        // Each lane's single, its end pulled: its memory home at its
        // settlement and its queue free again.
        for lane in running.form.lanes.each_mut() {
            let QueueNow::One(one) = lane.state() else {
                continue;
            };
            let Ok((ended, end)) = one.ended(turn.port, facts, turn.now) else {
                continue;
            };
            let outcome = end.outcome;
            let network = &mut *turn.network;
            let Ok((_free, flight)) = ended.settle(
                turn.port,
                &mut |memory| network.home(memory),
                // What the lane kept of its single, read for its cost and
                // its rate's lesson: three words, copied.
                |flight| *flight,
            ) else {
                // The queue did not let the single go: the port raised its
                // indication, the single stays on the air with its memory,
                // and the stop takes it as it is.
                continue;
            };
            let delivered = matches!(outcome, TxOutcome::Ended(SingleEnd::Delivered { .. }));
            if !delivered {
                report(turn.events, || {
                    DataEvent::DataLost(crate::plane::single_loss(&outcome))
                });
            }
            queues.charge(
                flight.queue,
                single_cost(&flight.plan, flight.psdu, &outcome),
            );
            turn.rates.learn(
                flight.queue.peer(),
                RateLesson::<P::Ack, (), P::Denial>::Single(outcome),
                turn.now,
            );
            queues.unblock();
        }
        turn.port
            .serve(facts, tbtt, turn.now, &mut Tbtt::of(&mut *turn.told));
    }

    fn write_key(&mut self, _seal: Seal, _port: &mut P) -> Option<KeyEnd> {
        // The access point's data writes no key in this half.
        None
    }

    fn keyed<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        _port: &mut P,
        _network: &mut N,
        _events: &mut E,
    ) {
        // The access point's data writes no key in this half.
    }

    fn unlink_form<N: Network<P::Memory, P::Lent>, E: EventSink<DataEvent>>(
        &mut self,
        _seal: Seal,
        _peer: Peer<PEERS>,
        _port: &mut P,
        _network: &mut N,
        _events: &mut E,
    ) {
        // A client's single in flight holds its memory until its end: it
        // comes home at its settlement.
    }

    fn stopped(
        &mut self,
        _seal: Seal,
        port: &mut P,
        events: &mut impl EventSink<DataEvent>,
    ) -> Option<DataRights<'id, P, Self::Rights>> {
        let Data::Stopping(Running {
            form: ApRunning { .. },
            gate,
            agreements,
            ..
        }) = &mut self.data
        else {
            return None;
        };
        // The gate shut, and no frame the reorder retains: an access
        // point's banks stay free.
        if gate.is() != GateIs::Shut || agreements.view().retained() != 0 {
            return None;
        }
        // The running data moves out of its variant: a copy, once the
        // data's stop.
        let Data::Stopping(running) = core::mem::replace(&mut self.data, Data::Stopped) else {
            // Checked stopping above: this does not happen.
            return None;
        };
        let Running {
            form: ApRunning { lanes, chains },
            gate: _,
            keys: ApKeys(pairwise),
            groups,
            agreements,
            receive: _,
            rule,
        } = running;
        let (queues, closing) = lanes.close(port, |_flight| {
            // A client's single still on the air: its outcome is not known,
            // and its memory stays in the port's chain.
            report(events, || DataEvent::DataLost(DataLoss::Indeterminate));
        });
        let (agreements, _retained) = agreements.into_slots(port);
        Some((
            (
                RadioRights { chains, queues },
                InterfaceRights {
                    pairwise,
                    groups,
                    agreements,
                    receive: rule,
                },
            ),
            closing,
        ))
    }

    fn receive_round<N: Network<P::Memory, P::Lent>, R, E, C: Told<'id>>(
        &mut self,
        _seal: Seal,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) -> Rest {
        let (flow, running) = match &mut self.data {
            Data::Flowing(running) => (Flow::Flowing, running),
            Data::Stopping(running) => (Flow::Stopping, running),
            Data::Stopped => return Rest::Wake(None),
        };
        let entries = &self.entries;
        // A client's frames to the access point.
        running.receive.round(
            turn.port,
            turn.network,
            turn.told,
            turn.now,
            Links {
                flow,
                peer_of: |header: &RxHeader| {
                    Peer::<PEERS>::every().find_map(|peer| match peer.entry(entries) {
                        Entry::Linked(linked)
                            if header.transmitter == Eui48::new(linked.link.client)
                                && header.receiver == Eui48::new(linked.link.access_point) =>
                        {
                            Some(RxPeer {
                                peer,
                                protection: LinkProtection::Open,
                                carrying: linked.carrying,
                            })
                        }
                        _ => None,
                    })
                },
                reorder: Reordering::<'_, 'id, P::Caps, AGREEMENTS, WINDOW>::AccessPoint,
            },
        )
    }

    fn own_number(&mut self, _seal: Seal, peer: Peer<PEERS>) -> Option<SequenceNumber> {
        match peer.slot(&mut self.entries) {
            Entry::Linked(linked) => linked.link.numbers.take(LinkSpace::Station),
            Entry::Free => None,
        }
    }

    fn name_tid(
        &mut self,
        _seal: Seal,
        peer: Peer<PEERS>,
        tid: WmmUserPriority,
    ) -> Result<(), NoSpace> {
        match peer.slot(&mut self.entries) {
            Entry::Linked(linked) if linked.link.numbers.qos() => {
                linked.hold = Hold::Draining(tid);
                Ok(())
            }
            _ => Err(NoSpace),
        }
    }

    fn tell_drained<C: Told<'id>>(&mut self, _seal: Seal, told: &mut C) {
        let Data::Flowing(running) = &self.data else {
            return;
        };
        for peer in Peer::<PEERS>::every() {
            let entry = peer.slot(&mut self.entries);
            let Entry::Linked(linked) = entry else {
                continue;
            };
            let Hold::Draining(tid) = linked.hold else {
                continue;
            };
            let queue = QueueId::new(peer, tid);
            let held = running
                .form
                .lanes
                .each()
                .any(|lane| lane.one().is_some_and(|flight| flight.queue == queue));
            if held {
                continue;
            }
            let number = linked.link.numbers.next(tid);
            linked.hold = Hold::Named(tid, number);
            told.tid_named(peer, tid, number);
        }
    }
}
impl<
    'id,
    P: DataPlanePort<'id>,
    T: TxKey,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> access_point!()
where
    P: DataPlanePort<'id, Layout = AccessPointLayout<PEERS, SLOTS, GROUPS, AGREEMENTS>>,
{
    /// Write `msdu` of `queue` by copy into its queue's data place and
    /// publish it; its memory goes home at the write. An MSDU that cannot
    /// go now (no rate) waits at its queue's head, the queue blocked until
    /// an end; one that can never go is refused. No number is drawn for an
    /// MSDU that does not go. The caller found the lane free, the gate open
    /// and the link carrying.
    /// Send `msdu` of `queue` to its client, `linked`, on the free lane
    /// `free`: by its memory's handle, in the lane's chain of one.
    fn send<
        N: Network<P::Memory, P::Lent>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
    >(
        free: FreeQueue<'_, 'id, P, InFlight<'id, P::Caps, PEERS>>,
        gate: &GateOpen<'id>,
        linked: &mut Linked<ClientLink<P::Link<AccessPointRole>>>,
        queues: &mut TxQueues<P::Memory, POOL, PEERS>,
        queue: QueueId<PEERS>,
        msdu: OutboundMsdu<P::Memory>,
        turn: &mut Turn<'_, P, N, R, E, C>,
    ) {
        let Linked { link, .. } = linked;
        let tid = queue.tid();
        let refuse = |turn: &mut Turn<'_, P, N, R, E, C>, memory, reason| {
            report(turn.events, || DataEvent::MsduRefused(reason));
            turn.network.home(memory);
        };
        let Some(plan) = turn.rates.single(queue.peer(), tid) else {
            // It waits at its queue's head until an end unblocks it.
            if let Err(msdu) = queues.push_front(queue, msdu) {
                report(turn.events, || DataEvent::DataLost(DataLoss::Overflow));
                turn.network.home(msdu.memory);
            }
            queues.block(queue);
            return;
        };
        let frame = turn.network.frame(&msdu.memory, msdu.length);
        let Ok((msdu_header, payload)) = MsduHeader::parse(frame) else {
            return refuse(turn, msdu.memory, IntakeRefusal::ShortFrame);
        };
        let encapsulation = plan_data_encapsulation(
            DataInterfaceRole::AccessPoint,
            Eui48::new(link.access_point),
            Eui48::new(link.access_point),
            msdu_header,
            tid,
            link.qos,
            QosAckPolicy::Normal,
        );
        let header_len = usize::from(encapsulation.header_len);
        let length = header_len
            .checked_add(LLC_SNAP_HEADER_LEN)
            .and_then(|front| front.checked_add(payload.len()))
            .and_then(MpduLength::<P::Caps>::new);
        let Some(length) = length else {
            return refuse(turn, msdu.memory, IntakeRefusal::TooLong);
        };
        let counter = link.numbers.counter(tid);
        let header = MacHeader::decode(&encapsulation.header)
            .map(|mac| mac.with_sequence_control(counter.peek().sequence_control()));
        let front_len = header_len.saturating_add(LLC_SNAP_HEADER_LEN);
        // The header the encapsulation wrote and LLC/SNAP lie in the
        // headroom, in front of the body.
        let (Some(header), Some(front)) = (header, HeaderLen::new(front_len)) else {
            return refuse(turn, msdu.memory, IntakeRefusal::TooLong);
        };
        // The single's flight takes the lane; the lane's queue goes to the
        // port with the frame in its chain of one.
        let psdu =
            u32::try_from(length.get()).map_or(u32::MAX, |mpdu| mpdu.saturating_add(FCS_LEN));
        let _number = counter.take();
        let llc_snap = encapsulation.llc_snap;
        let flight = InFlight { queue, plan, psdu };
        // The frame goes by its memory's handle in the queue's chain of one:
        // its MAC header and LLC/SNAP are written into the headroom flush
        // against its body.
        free.send(
            turn.port,
            OneFrame {
                link: &link.port,
                tid: tid.tid(),
                body: msdu.memory,
                header: |headroom: &mut [u8; HEADROOM]| {
                    let start = HEADROOM.saturating_sub(front_len);
                    let octets = header.octets().chain(llc_snap);
                    for (out, octet) in headroom.iter_mut().skip(start).zip(octets) {
                        *out = octet;
                    }
                    front
                },
            },
            OnePpdu::Acked(plan),
            gate,
            turn.now,
            flight,
        );
    }
}

/// What a search reads of a form's running part and of a link.
#[cfg(test)]
pub trait Keyed {
    fn key(&self) -> std::string::String;
}

#[cfg(test)]
impl<'id, P: TransmitPort<'id>, const SLOTS: usize> Keyed for StationRunning<'id, P, SLOTS> {
    fn key(&self) -> std::string::String {
        self.plane.key()
    }
}

#[cfg(test)]
impl<'id, P: TransmitPort<'id>, const PEERS: usize, const SLOTS: usize> Keyed
    for ApRunning<'id, P, PEERS, SLOTS>
{
    fn key(&self) -> std::string::String {
        self.lanes
            .each()
            .map(|lane| match lane.one() {
                None => std::string::String::from("free;"),
                Some(flight) => {
                    std::format!("air{:?}|{};", flight.queue, flight.psdu)
                }
            })
            .collect()
    }
}

#[cfg(test)]
impl<L: core::fmt::Debug> Keyed for StationEntry<L> {
    fn key(&self) -> std::string::String {
        std::format!("{:?}|{:?}", self.port, self.numbers.state_key())
    }
}

#[cfg(test)]
impl<L: core::fmt::Debug> Keyed for ClientLink<L> {
    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}",
            self.client,
            self.access_point,
            self.qos,
            self.port,
            self.numbers.state_key()
        )
    }
}

#[cfg(test)]
impl<
    'id,
    P: DataPlanePort<'id>,
    F: Form,
    T,
    const PEERS: usize,
    const POOL: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const SLOTS: usize,
    const WINDOW: usize,
> engine!()
where
    F::Running<'id, P, PEERS, SLOTS>: Keyed,
    EntryOf<'id, P, F, T>: Keyed,
    P::Memory: core::fmt::Debug,
{
    /// The engine's whole state, read from its private fields, for the
    /// search that merges equal states.
    pub(crate) fn key(&self) -> std::string::String {
        use core::fmt::Write;
        let running = |name: &str,
                       running: &Running<
            'id,
            F,
            P,
            T,
            PEERS,
            GROUPS,
            AGREEMENTS,
            SLOTS,
            WINDOW,
        >| {
            std::format!(
                "{name}|{}|{:?} {}|{}",
                running.receive.key(running.agreements.deadline()),
                running.gate.is(),
                running.keys.describe(),
                running.form.key()
            )
        };
        let mut key = std::format!(
            "{}|{}|",
            self.budget,
            match &self.data {
                Data::Stopped => std::string::String::from("stopped"),
                Data::Flowing(flowing) => running("flowing", flowing),
                Data::Stopping(stopping) => running("stopping", stopping),
            }
        );
        for entry in &self.entries {
            let _ = match entry {
                Entry::Free => write!(key, "free;"),
                Entry::Linked(linked) => write!(
                    key,
                    "{}|{:?}|{:?}|{:?};",
                    linked.link.key(),
                    linked.carrying,
                    linked.hold,
                    linked.owed
                ),
            };
        }
        let _ = write!(key, "{}", self.queues.key());
        key
    }
}

mod receive;
pub use receive::{AMSDU_MSDUS, CopyPermit, EthernetSpan, LendPermit, Room, RxRefusal, RxRefusals};
use receive::{Flow, Links, Receive, Reorder, Reordering, RxPeer};

#[cfg(test)]
mod tests;
