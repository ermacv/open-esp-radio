//! The engine over the model port: its cases, its sizes and the search of
//! every order of its sections (`search`). The tests reach the engine
//! through its views, as a controller does.

use super::*;
use crate::AggregateRetry;
use crate::events::AloneEnd;
use crate::heard::{Class, Heard, Shares, Stranger, UnitDesk, UnitTicket};
use crate::lent::{LentData, Msdus};
use crate::model::{Clients, FixedDraws, Queues, Running, running};
use crate::network::{
    CopiesFrames, First, Gives, GivesPlaces, GrantWay, LendsUnit, Room, TakesGrant,
};
use crate::plane::ClientLink;
use crate::plane::HtLimits;
use crate::plane::{IntakeRefusal, PeerLink};
use crate::record::Frame;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::num::NonZeroU16;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_portable_values_bounded::Length;
use oer_portable_values_power::Dbm;
use oer_portable_values_power::Snr;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChainLength, EdcaParameterSet, FrameSet, PairwiseAt, Protection, RetryStage, SoundingReport,
    SupportedEdca,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    HardwareIs, InterfaceProtection, TxPort, VifRole,
};
use oer_protocols_ieee80211_contracts_lower_mac::{LinkMetric, RateSupport, Width};
use oer_protocols_ieee80211_contracts_lower_mac::{ReceivePort, RetryPlan, TxTypes};
use oer_protocols_ieee80211_core_upper_mac::fragmentation::LEAST_CONTEXTS;
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::{
    BlockAckTally, MpduOutcome, NegotiatedLegacyRates, RatePeer,
};
use oer_protocols_ieee80211_testing_model::Programmed;
use oer_protocols_ieee80211_testing_model::StationModel;
use oer_protocols_ieee80211_testing_model::{AccessPointModel, Part};
use oer_protocols_ieee80211_testing_model::{
    Air, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES,
    ModelBlock, ModelCaps, ModelLent, ModelPort, ModelRoom, Went,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckAction, parse_block_ack_action, parse_compressed_block_ack_request,
};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PhyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;
use std::collections::VecDeque;
use std::{vec, vec::Vec};

mod air;
mod beacons;
mod both;
mod client_keys;
mod clients;
mod clients_commanded;
mod commanded;
mod ends;
mod first_data;
mod gathers;
pub(super) mod grants;
mod group;
mod lists;
mod moves;
mod next;
mod one_stops;
mod quiet;
mod rates;
pub(super) mod receive;
mod renewal;
mod search;
mod search_beacons;
mod search_bits;
mod search_both;
mod search_clients;
mod search_commanded;
mod search_group;
mod search_keys;
mod search_moves;
mod search_renewal;
mod search_rx;
mod search_seals;
mod search_sleep;
mod search_window;
mod search_windows;
mod silence;
mod sleep;
mod sleeper;
mod written;

/// The pressure episode's bound the tests' engines take: the deleted
/// actor's 10 ms.
pub(super) const LATE: Duration = Duration::from_millis(10);

/// The access point's MSDU lifetime in the tests, of best effort alone:
/// no test reaches it but those of the lifetime.
pub(super) const AP_LIFETIME: Duration = Duration::from_millis(200);

/// How long an MSDU in fragments may take.
pub(super) const REASSEMBLY: Duration = Duration::from_millis(1);

/// The receive policy the tests' engines take: the episode's bound, and a
/// reorder gap of 100 ms.
pub(super) const POLICY: ReceivePolicy = ReceivePolicy {
    late: LATE,
    first: Duration::from_millis(60),
    gap: NonZeroDuration::constant::<100_000>(),
    reassembly: REASSEMBLY,
};

/// An interface of `bss` whose peers may each have every bank.
pub(super) fn interface(bss: BssData<ModelCaps>) -> InterfacePolicy<ModelCaps, ()> {
    InterfacePolicy {
        bss,
        rts: RtsThreshold::Off,
        agreements: BankShare::new(MODEL_AGREEMENTS as u8),
        rates: (),
    }
}

pub(super) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
pub(super) const ACCESS_POINT_ADDRESS: [u8; 6] = [2, 0, 0, 0, 0, 2];
pub(super) const CLIENT_A: [u8; 6] = [2, 0, 0, 0, 0, 0x0a];
pub(super) const CLIENT_B: [u8; 6] = [2, 0, 0, 0, 0, 0x0b];
pub(super) const DESTINATION: [u8; 6] = [2, 0, 0, 0, 0, 0x10];
pub(super) const PAYLOAD: usize = 100;
pub(super) const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

/// The tests' receive window: below the model port's eight staging places
/// (`WINDOW < STAGING`).
pub(super) const MODEL_WINDOW: usize = MODEL_PLACES - 1;

/// A station's engine over the model port, at most `LENT` buffers out at once.
pub(super) type StationEngine<'r, 'id, const LENT: usize> =
    StationEngineOn<'r, 'id, LENT, MODEL_PLACES, MODEL_WINDOW>;

/// A station's engine over a model port of `P` staging places, its receive
/// window `W`: the search's small port takes the model's numbers.
pub(super) type StationEngineOn<'r, 'id, const LENT: usize, const P: usize, const W: usize> =
    EngineOfStation<
        'r,
        'id,
        ModelPort<'id, StationModel, P, Frame, TxList<1>>,
        Fixed,
        LENT,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        MSDU,
        MODEL_TX_BYTES,
        MODEL_TX_BUFFERS,
        P,
        W,
    >;

/// An access point's engine of `CLIENTS` clients over the model port, of `PEERS` peers with
/// the group.
pub(super) type ApEngine<'r, 'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize> =
    EngineOfAccessPoint<
        'r,
        'id,
        ModelPort<'id, AccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>,
        Fixed,
        PEERS,
        CLIENTS,
        LENT,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        MSDU,
        MODEL_TX_BYTES,
        MODEL_TX_BUFFERS,
        MODEL_PLACES,
        MODEL_WINDOW,
    >;

/// The octets of a frame behind its Ethernet header at most: what a buffer of the
/// model holds behind the longest front.
pub(crate) const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;

/// The network's end: an offered MSDU is its name, with its Ethernet
/// frame kept beside it, and waits here until a grant of its peer and priority takes it.
/// It keeps what it received, lent or copied, in order; its lend limit and
/// its room for copies. `G` is a grant of its engine.
pub(super) struct Net<G> {
    pub frames: Vec<(u32, WmmUserPriority, Vec<u8>)>,
    /// The units it holds, with the Ethernet frame of each.
    pub lent: Vec<(ModelLent, Msdus)>,
    /// Every Ethernet frame it received, in order: a lent unit's place, or
    /// a copy's bytes.
    pub received: Vec<Got>,
    /// The peer of each.
    pub from: Vec<u8>,
    /// The peers whose network takes nothing now.
    pub shut: Vec<u8>,
    /// The units it may hold at once.
    pub lend_limit: u8,
    /// The frames its storage takes now: a copy takes one, and the test
    /// gives room back as the network would when it consumes a copy.
    pub copy_room: u8,
    /// When it answers a grant.
    pub pace: Pace,
    /// The octets of an MSDU that is offered.
    pub payload: usize,
    /// The names of the MSDUs that wait, each with its peer, in order.
    waiting: VecDeque<(u32, u8)>,
    /// The names of the MSDUs that ended here, in order: written in a buffer, refused
    /// for want of a link, or left as their link ended.
    came_home: Vec<u32>,
    /// Those refused for want of a link.
    pub refused: Vec<u32>,
    /// The peers with a link, and their stations.
    links: Vec<(u8, [u8; 6])>,
    /// What it raised and the engine did not read.
    raised: Vec<(u8, WmmUserPriority)>,
    /// The grants it has not answered, oldest first.
    pub held: VecDeque<G>,
    /// Its answers the engine did not read.
    answers: VecDeque<Answered>,
    /// What the engine took last of the two that an intake takes.
    took: Took,
    /// The peers that were linked since the last intake.
    fresh: Vec<u8>,
}

/// What an intake takes before it grants, in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Took {
    Answer,
    Raised,
}

/// The group's window of the tests' BSS.
pub(super) const GROUP_WINDOW: u8 = 4;

/// When the model network answers a grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pace {
    /// In the engine's turn, as a composition on one task does.
    AtOnce,
    /// When the test says so ([`Net::answer_oldest`]).
    Later,
}

/// An answer, of an engine of however many peers.
type Answered = std::boxed::Box<dyn core::any::Any>;

/// An Ethernet frame the network received.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Got {
    /// A unit lent at its place.
    Lent(Index<PLACES>),
    /// A copy of these bytes.
    Copied(Vec<u8>),
}

impl<G> Net<G> {
    /// The network, with nothing to send.
    pub fn new() -> Self {
        Self {
            frames: Vec::new(),
            lent: Vec::new(),
            received: Vec::new(),
            from: Vec::new(),
            shut: Vec::new(),
            lend_limit: 4,
            copy_room: 4,
            pace: Pace::AtOnce,
            payload: PAYLOAD,
            waiting: VecDeque::new(),
            came_home: Vec::new(),
            refused: Vec::new(),
            links: Vec::new(),
            raised: Vec::new(),
            held: VecDeque::new(),
            answers: VecDeque::new(),
            took: Took::Raised,
            fresh: Vec::new(),
        }
    }

    /// Offer MSDU `id` of `priority` to `destination`.
    pub fn offer(&mut self, id: u32, priority: WmmUserPriority, destination: [u8; 6]) {
        self.offer_of(id, priority, destination, EtherType::IPV4);
    }

    /// Offer MSDU `id` of `priority` and `ether_type` to `destination`: it waits here and
    /// is raised, or has no link and ends.
    pub fn offer_of(
        &mut self,
        id: u32,
        priority: WmmUserPriority,
        destination: [u8; 6],
        ether_type: EtherType,
    ) {
        let mut frame = Vec::new();
        frame.extend_from_slice(&destination);
        frame.extend_from_slice(&STATION);
        frame.extend_from_slice(&ether_type.octets());
        frame.extend((0..self.payload).map(|octet| octet as u8 ^ id as u8));
        self.frames.push((id, priority, frame));
        // A frame to a group is the group's. A station sends everything to its access point,
        // but what a client of ours is sent.
        let to = |address| self.links.iter().find(|(_, station)| *station == address);
        let link = if destination[0] & 1 == 1 {
            to([0xff; 6])
        } else {
            to(destination)
        };
        let link = link.or_else(|| to(ACCESS_POINT_ADDRESS));
        match link {
            Some(&(peer, _)) => {
                self.waiting.push_back((id, peer));
                self.raised.push((peer, priority));
            }
            None => {
                self.refused.push(id);
                self.came_home.push(id);
            }
        }
    }

    /// The names of what waits here, in order.
    pub fn offered(&self) -> Vec<u32> {
        self.waiting.iter().map(|(id, _)| *id).collect()
    }

    /// The names of the MSDUs that ended here, in order.
    pub fn home(&self) -> Vec<u32> {
        self.came_home.clone()
    }

    /// What waits, is raised or is under way, for the search's key.
    pub fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{}|{}",
            self.waiting,
            self.links,
            self.raised,
            self.held.len(),
            self.answers.len()
        )
    }

    /// The link of `peer` changes.
    fn changes(&self, peer: u8) {
        assert!(
            !self.fresh.contains(&peer),
            "an intake runs behind a link before its peer changes again"
        );
    }

    fn priority_of(&self, id: u32) -> WmmUserPriority {
        let found = self.frames.iter().rev().find(|(of, _, _)| *of == id);
        found.expect("an offered MSDU").1
    }
}

impl<const PEERS: usize> Net<Grant<ModelRoom, PEERS, MSDU>> {
    /// Answer the oldest grant with its buffer unused: the oldest MSDU of its peer and
    /// priorities ended here.
    pub fn decline_oldest(&mut self) {
        let Some(grant) = self.held.pop_front() else {
            return;
        };
        let (peer, priorities) = (grant.peer().to_u8(), grant.priorities());
        let ended = self
            .waiting
            .iter()
            .position(|(id, of)| *of == peer && priorities.has(self.priority_of(*id)))
            .and_then(|at| self.waiting.remove(at));
        self.came_home.extend(ended.map(|(id, _)| id));
        self.answers.push_back(std::boxed::Box::new(grant.unused()));
    }

    /// Answer the oldest grant: the oldest MSDU of its peer and priorities is written in
    /// its buffer, or it goes back unused.
    pub fn answer_oldest(&mut self) {
        let Some(mut grant) = self.held.pop_front() else {
            return;
        };
        let (peer, priorities) = (grant.peer().to_u8(), grant.priorities());
        let of_it = |net: &Self| {
            let mut waiting = net.waiting.iter();
            waiting.position(|(id, of)| *of == peer && priorities.has(net.priority_of(*id)))
        };
        let answer = match of_it(self) {
            None => grant.unused(),
            Some(at) => {
                let (id, _) = self.waiting.remove(at).expect("it waits");
                let found = self.frames.iter().rev().find(|(of, _, _)| *of == id);
                let frame = &found.expect("an offered MSDU").2;
                let room = grant.frame();
                assert_eq!(room.len(), 14 + MSDU, "a whole frame's");
                room[..frame.len()].copy_from_slice(frame);
                let payload = Length::new(frame.len() - 14).expect("the frame fits");
                self.came_home.push(id);
                let waits = self.waiting.iter();
                let waits =
                    waits.filter(|(id, of)| *of == peer && priorities.has(self.priority_of(*id)));
                let more = More::of(u8::try_from(waits.count()).unwrap_or(u8::MAX));
                grant.written(payload, more)
            }
        };
        self.answers.push_back(std::boxed::Box::new(answer));
    }
}

impl<const PEERS: usize> Sends<ModelRoom, PEERS, MSDU> for Net<Grant<ModelRoom, PEERS, MSDU>> {
    /// Its queue grows.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        // Only the address that one test gives to an access point and to a client is of either.
        let naps = match station.octets() {
            ACCESS_POINT_ADDRESS => sleeps,
            [0xff, ..] => Duration::ZERO,
            _ => CLIENT_NAP,
        };
        assert_eq!(sleeps, naps, "the link says how long its peer may sleep");
        self.changes(peer.to_u8());
        self.fresh.push(peer.to_u8());
        self.links.push((peer.to_u8(), station.octets()));
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        let peer = peer.to_u8();
        self.changes(peer);
        let links = self.links.len();
        self.links.retain(|(of, _)| *of != peer);
        assert_eq!(self.links.len() + 1, links, "a link ends once");
        let (gone, stay): (Vec<_>, Vec<_>) = self.waiting.iter().partition(|(_, of)| *of == peer);
        self.came_home.extend(gone.iter().map(|(id, _)| id));
        self.waiting = stay.into();
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        self.took = Took::Raised;
        self.fresh.clear();
        let mut raised = QueueSet::EMPTY;
        for (peer, priority) in self.raised.drain(..) {
            raised.insert(QueueId::new(Peer::new(peer).unwrap(), priority));
        }
        raised
    }

    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<&mut Self> {
        GrantWay::Free(self)
    }

    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        let answer = self.answers.pop_front()?;
        self.took = Took::Answer;
        let answer = answer.downcast().expect("an answer of this engine's");
        Some(*answer)
    }
}

impl<const PEERS: usize> TakesGrant<ModelRoom, PEERS, MSDU>
    for &mut Net<Grant<ModelRoom, PEERS, MSDU>>
{
    fn grant(self, grant: Grant<ModelRoom, PEERS, MSDU>) {
        assert_eq!(
            self.took,
            Took::Raised,
            "an intake asks what was raised behind the answers it took, and then grants"
        );
        self.held.push_back(grant);
        if self.pace == Pace::AtOnce {
            self.answer_oldest();
        }
    }
}

impl<G, const PEERS: usize> Receives<ModelLent, PEERS> for Net<G> {
    fn round_begins(&mut self) {}

    type Cell<'n>
        = &'n mut Self
    where
        Self: 'n;
    type Places<'n>
        = Copies<'n, G>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> Room {
        match self.has(peer) {
            (0, 0) => Room::NoneYet,
            _ => Room::Some,
        }
    }

    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<&mut Self, Copies<'_, G>> {
        match (first, self.has(peer)) {
            (_, (0, 0)) => Gives::NoneYet,
            (First::Cell, (1.., _)) | (First::Places, (_, 0)) => Gives::Cell(self),
            (First::Cell, (0, _)) | (First::Places, _) => {
                Gives::Places(Copies::of(self, peer.to_u8(), most))
            }
        }
    }

    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Copies<'_, G>> {
        match self.has(peer) {
            (_, 0) => GivesPlaces::NoneYet,
            _ => GivesPlaces::Places(Copies::of(self, peer.to_u8(), most)),
        }
    }
}

impl<G> Net<G> {
    /// The cells and the places that `peer` finds.
    fn has<const PEERS: usize>(&self, peer: Peer<PEERS>) -> (u8, u8) {
        if self.shut.contains(&peer.to_u8()) {
            return (0, 0);
        }
        let held = u8::try_from(self.lent.len()).unwrap_or(u8::MAX);
        (self.lend_limit.saturating_sub(held), self.copy_room)
    }
}

impl<G, const PEERS: usize> LendsUnit<ModelLent, PEERS> for &mut Net<G> {
    fn lend(self, data: LentData<ModelLent, PEERS>) {
        self.from.push(data.peer().to_u8());
        let (unit, msdus) = data.into_parts();
        self.received.push(Got::Lent(unit.place()));
        self.lent.push((unit, msdus));
    }
}

/// Places of the network's for frames of one peer.
pub(super) struct Copies<'n, G> {
    net: &'n mut Net<G>,
    peer: u8,
    count: u16,
}

impl<'n, G> Copies<'n, G> {
    fn of(net: &'n mut Net<G>, peer: u8, most: NonZeroU16) -> Self {
        let count = most.get().min(net.copy_room.into());
        Self { net, peer, count }
    }
}

impl<G> CopiesFrames for Copies<'_, G> {
    fn count(&self) -> u16 {
        self.count
    }

    fn copy(&mut self, msdu: MsduParts<'_>) {
        self.net.from.push(self.peer);
        self.net.copy_room -= 1;
        self.net.received.push(Got::Copied(whole(msdu)));
    }
}

/// `msdu` as an Ethernet frame.
fn whole(msdu: MsduParts<'_>) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend(msdu.destination.octets());
    frame.extend(msdu.source.octets());
    frame.extend(msdu.ether_type.value().to_be_bytes());
    frame.extend_from_slice(msdu.payload);
    frame
}

/// The MSDU name an MPDU carries: its payload's first octet, the name's
/// low octet, the second the name's xor one (see [`Net::offer`]).
fn named(mpdu: &[u8]) -> Option<u32> {
    let payload = mpdu.get(mpdu.len().checked_sub(PAYLOAD)?..)?;
    let (first, second) = (*payload.first()?, *payload.get(1)?);
    (second == first ^ 1).then_some(u32::from(first))
}

/// The MPDU the port holds for MSDU `id`, on any category's list.
pub(super) fn mpdu_of<'id, L: Queues, const P: usize>(
    around: &Around<'id, L, P>,
    id: u32,
) -> Option<Vec<u8>> {
    WmmAccessCategory::ALL
        .iter()
        .flat_map(|category| around.port.mpdus(*category))
        .find(|mpdu| named(mpdu) == Some(id))
}

/// The names of the MSDUs the port holds, every category's, in its order.
pub(super) fn laid<'id, L: Queues, const P: usize>(around: &Around<'id, L, P>) -> Vec<u32> {
    WmmAccessCategory::ALL
        .iter()
        .flat_map(|category| around.port.mpdus(*category))
        .filter_map(|mpdu| named(&mpdu))
        .collect()
}

/// What the world shows now, for a failing case's message.
pub(super) fn shown<'id, L: Queues, const P: usize>(
    around: &Around<'id, L, P>,
) -> std::string::String {
    let published: Vec<(Went, Vec<Option<u32>>)> = around
        .port
        .published()
        .iter()
        .map(|went| (went.single, went.frames.iter().map(|f| named(f)).collect()))
        .collect();
    std::format!(
        "published {published:?} home {:?} laid {:?} offered {:?} seen {:?}",
        around.net.came_home,
        laid(around),
        around.net.waiting,
        around.seen.0
    )
}

/// One transmission at `rate`.
pub(super) fn once<R>(rate: R) -> RetryPlan<R> {
    RetryPlan::new(RetryStage {
        rate,
        transmissions: NonZeroU8::MIN,
    })
}

/// The rate of a single in the tests.
pub(super) const SINGLE: PhyRate = PhyRate::Legacy(LegacyRate::Ofdm24M);

/// What the tests' controller makes of the width that it is asked at.
#[derive(Clone, Copy)]
pub(super) enum Heeds {
    /// Its HT rates are as wide.
    Width,
    /// Nothing: a controller that errs.
    Nothing,
}

impl Heeds {
    fn at(self, rate: PhyRate, width: Width) -> PhyRate {
        match (self, rate) {
            (Self::Width, PhyRate::Ht(ht)) => {
                let bandwidth = match width {
                    Width::Mhz20 => PpduBandwidth::Mhz20,
                    Width::Mhz40 => PpduBandwidth::Mhz40,
                };
                PhyRate::Ht(HtRate::new(ht.mcs(), bandwidth, HtGuardInterval::Normal).unwrap())
            }
            _ => rate,
        }
    }
}

/// The rate controller of the tests: one plan and one rate of an aggregate; it counts what it
/// learned.
pub(super) struct Fixed {
    pub plan: RetryPlan<PhyRate>,
    pub aggregate: PhyRate,
    pub heeds: Heeds,
    pub lessons: usize,
    /// What the frames alone taught: their attempts and how they left.
    pub alone: Vec<(u16, MpduOutcome)>,
    /// What it was made with.
    pub made: (RatePeer, LinkMetric),
}

impl RateControl for Fixed {
    type Config = ();

    fn new((): (), peer: &RatePeer, _: &RateSupport, metric: LinkMetric) -> Self {
        Self {
            plan: once(SINGLE),
            aggregate: ht(),
            heeds: Heeds::Width,
            lessons: 0,
            alone: Vec::new(),
            made: (*peer, metric),
        }
    }

    fn alone(&self, width: Width) -> RetryPlan<PhyRate> {
        self.plan.map(|rate| self.heeds.at(*rate, width))
    }

    fn aggregate(&self, width: Width) -> PhyRate {
        self.heeds.at(self.aggregate, width)
    }

    fn report(&self) -> Option<SoundingReport> {
        Some(match self.lessons {
            0 => SoundingReport::LowestIndex,
            _ => SoundingReport::Ofdm6M,
        })
    }

    fn alone_ended(
        &mut self,
        _: Instant,
        attempts: NonZeroU16,
        outcome: MpduOutcome,
        _: Option<Snr>,
    ) {
        self.alone.push((attempts.get(), outcome));
        self.lessons += 1;
    }

    fn aggregate_ended(&mut self, _: Instant, _: BlockAckTally, _: Option<Snr>) {
        self.lessons += 1;
    }
}

/// The rate controllers of an engine's links.
pub(super) trait Controllers {
    /// `tell` of the controller of each link, with its peer's place on its interface.
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed));
}

impl<
    'id,
    P: ReceivePort<'id> + TxTypes,
    I: Commanding,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Controllers for super::Part<'_, 'id, P, I, Fixed, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
{
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed)) {
        for peer in self.plane.links() {
            if let Some(linked) = self.plane.linked_mut(peer) {
                tell(peer.index().get() as u8, &mut linked.kept.rates);
            }
        }
    }
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Controllers,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Controllers for Engine<'_, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
{
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed)) {
        self.parts.each(tell);
    }
}

impl<A: Controllers, L> Controllers for (Occupied<'_, A>, L) {
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed)) {
        self.0.each(tell);
    }
}

impl<A: Controllers, G, L> Controllers for (Occupied<'_, A>, G, L) {
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed)) {
        self.0.each(tell);
    }
}

/// The station's first, then the access point's.
impl<A: Controllers, B: Controllers, G, L, M> Controllers
    for (Occupied<'_, A>, Occupied<'_, B>, G, L, M)
{
    fn each(&mut self, tell: &mut impl FnMut(u8, &mut Fixed)) {
        self.0.each(tell);
        self.1.each(tell);
    }
}

/// How many ends the controllers of the present links learned from.
pub(super) fn lessons(engine: &mut impl Controllers) -> usize {
    let mut lessons = 0;
    engine.each(&mut |_, rates| lessons += rates.lessons);
    lessons
}

/// Every link's singles go by `plan`.
pub(super) fn plans(engine: &mut impl Controllers, plan: RetryPlan<PhyRate>) {
    engine.each(&mut |_, rates| rates.plan = plan);
}

/// What the engine reported, kept by value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Event {
    Lost(DataLoss),
    Settled(crate::events::AggregateSettled),
    Refused(IntakeRefusal),
    Overstated(crate::events::Overstated),
    StartsAhead(u8),
}

/// The events the engine reported, and apart from them how each chain of one frame ended and what
/// became of each that was ready.
#[derive(Default)]
pub(super) struct Seen(
    pub Vec<Event>,
    pub Vec<AloneEnd>,
    pub Vec<crate::events::NextChain>,
);

impl EventSink<DataEvent> for Seen {
    fn event(&mut self, event: DataEvent) {
        self.0.push(match event {
            DataEvent::AloneSettled { end, .. } => {
                self.1.push(end);
                return;
            }
            DataEvent::NextChain(next) => {
                self.2.push(next);
                return;
            }
            DataEvent::DataLost(loss) => Event::Lost(loss),
            DataEvent::AggregateSettled(settled) => Event::Settled(settled),
            DataEvent::MsduRefused(reason) => Event::Refused(reason),
            DataEvent::BlockAckOverstated { what, .. } => Event::Overstated(what),
            DataEvent::BlockAckStartsAhead { frames, .. } => Event::StartsAhead(frames),
        });
    }
}

/// Open the gate of `$data`, a flowing data's handle, by the proof that the
/// radio runs: the pass's rest.
macro_rules! open_gate {
    ($data:expr, $around:expr) => {{
        let live = $around.live.take().expect("the radio runs");
        let ((), rest) = $data.gate(&mut $around.turn(), |gate, port| {
            let GateNow::Shut(shut) = gate else {
                panic!("the gate is shut");
            };
            let _open = shut.open(port, &live);
        });
        $around.live = Some(live);
        rest
    }};
}
pub(super) use open_gate;

/// Begin the closing of the open gate of `$data`, a flowing data's handle:
/// the pass's rest.
macro_rules! close_gate {
    ($data:expr, $around:expr) => {{
        let mut turn = $around.turn();
        let now = turn.now;
        let ((), rest) = $data.gate(&mut turn, |gate, port| {
            let GateNow::Open(open) = gate else {
                panic!("the gate is open");
            };
            let _closing = open.begin_close(port, now);
        });
        rest
    }};
}
pub(super) use close_gate;

/// What the engine told the controller.
pub(super) struct Controller {
    /// The frames read in place: the peer and the bytes.
    pub frames: Vec<(Option<u8>, Vec<u8>)>,
    /// The same frames' peers, each with the interface it was told to; of a peer the test
    /// knows it, by the layout of both.
    pub of: Vec<(Option<u8>, VifRole)>,
    /// What each proved.
    pub classes: Vec<Class>,
    /// How many of them were for both interfaces.
    pub both: usize,
    pub desk: Desk,
    /// The units of the last turn's, which it has yet.
    pub up: Vec<ModelLent>,
    /// The addresses without a link that an access point was told of.
    pub strangers: Vec<[u8; 6]>,
}

/// The tests' access point.
pub(super) fn station_address() -> IndividualAddress {
    IndividualAddress::new(Eui48::new(STATION)).unwrap()
}

pub(super) fn access_point_address() -> IndividualAddress {
    IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap()
}

pub(super) fn access_point_network() -> NamedBss {
    NamedBss::alone(access_point_address()).unwrap()
}

/// It reads a unit as it comes, and lets it go before the engine's next turn: one ticket is enough.
type Desk = UnitDesk<(), 1>;

impl Controller {
    /// It keeps a unit unread for good: no ticket is home, and no place is kept for one.
    pub(super) fn unread(&mut self) {
        let somebody = Eui48::new([6; 6]);
        let ticket = self.desk.take(Class::Proven, somebody, VifRole::Station);
        drop(ticket.expect("its ticket is home"));
    }
}

/// The desk of [`Controller`].
pub(super) fn desk() -> Desk {
    UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())
}

impl<'id, M, const PEERS: usize> Told<'id, ModelLent, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.desk
    }

    fn units_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }

    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.strangers.push(stranger.address().get().octets());
        self.desk.back(stranger.read());
    }

    fn heard(&mut self, unit: Heard<ModelLent, M, UnitTicket<(), 1>, PEERS>) {
        let (peer, role) = match unit.of() {
            FrameOf::Peer(peer) if peer.to_u8() == 0 => (Some(0), VifRole::Station),
            FrameOf::Peer(peer) => (Some(peer.to_u8()), VifRole::AccessPoint),
            FrameOf::Stranger(Readers::One(role)) => (None, role),
            FrameOf::Stranger(Readers::Both) => {
                self.both += 1;
                (None, VifRole::Station)
            }
        };
        self.of.push((peer, role));
        self.frames.push((peer, unit.frame().bytes.to_vec()));
        self.classes.push(unit.class());
        let (unit, read) = unit.into_unit();
        self.up.push(unit);
        self.desk.back(read);
    }
}

/// What the engine wrote itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Own {
    /// An ADDBA Response of this TID.
    Response(u8),
    /// A recipient's DELBA of this TID.
    Delba(u8),
    /// A BlockAckReq of this TID to this number.
    Request(u8, u16),
    /// The ADDBA Request of this TID, of this first number.
    Ask(u8, u16),
}

/// What `mpdu` is of the engine's own, and whom it is for; `None` for data.
pub(super) fn own(mpdu: &[u8]) -> Option<([u8; 6], Own)> {
    let to = mpdu[4..10].try_into().unwrap();
    if let Some(request) = parse_compressed_block_ack_request(mpdu) {
        let start = request.starting_sequence.get();
        return Some((to, Own::Request(request.tid.get(), start)));
    }
    if mpdu[0] != 0xd0 {
        assert_ne!(mpdu[0] & 0x0c, 0x04, "a control frame is the engine's");
        return None;
    }
    let body = &mpdu[if mpdu[1] & 0x40 == 0 { 24 } else { 32 }..];
    let what = match parse_block_ack_action(body).unwrap() {
        BlockAckAction::AddbaResponse { parameters, .. } => Own::Response(parameters.tid().get()),
        BlockAckAction::Delba { tid, .. } => Own::Delba(tid.get()),
        BlockAckAction::AddbaRequest {
            parameters,
            starting_sequence,
            ..
        } => Own::Ask(parameters.tid().get(), starting_sequence.get()),
    };
    Some((to, what))
}

/// The buffers of the model that the network's frames may take.
pub(super) const DATA_BUFFERS: usize = MODEL_TX_BUFFERS - own_blocks::<StationRole>();
/// The same of an access point, which keeps one for its beacon and one for its Probe Response too.
pub(super) const DATA_BUFFERS_OF_AP: usize = MODEL_TX_BUFFERS - own_blocks::<AccessPointRole>();
/// The same beside two interfaces.
pub(super) const DATA_BUFFERS_OF_BOTH: usize = DATA_BUFFERS - own_blocks::<AccessPointRole>();

/// Whether a frame waits for `peer`, as the next beacon would say while it sleeps.
pub(super) fn buffered<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    engine: &Engine<'_, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    port: &P,
    peer: Peer<PEERS>,
) -> BufferedTraffic {
    either(
        engine.parts.reply_waits(peer),
        more_than(&engine.queues, port, peer, 0),
    )
}

/// What the engine wrote itself of what went, taken out of what the port published.
pub(super) fn take_own<L: Queues, const P: usize>(around: &mut Around<'_, L, P>) -> Vec<Vec<u8>> {
    let mut taken = Vec::new();
    around.port.published_mut().retain(|went| {
        let is_own = own(&went.frames[0]).is_some();
        if is_own {
            taken.extend(went.frames.iter().cloned());
        }
        !is_own
    });
    taken
}

/// Let the engine write what it owes and its peers acknowledge it: whom each frame was for and what
/// it was, in their order.
macro_rules! own_frames {
    ($engine:expr, $around:expr) => {{
        let mut went = Vec::new();
        $around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        for _ in 0..4 {
            let _ = $engine.round(&mut $around.turn());
            let _ = $engine.transmitted(&mut $around.turn());
            went.extend($crate::engine::tests::take_own(&mut $around));
        }
        $around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        went
    }};
}
pub(super) use own_frames;

/// The same of the engine's peers and kinds alone.
pub(super) fn named_own(frames: &[Vec<u8>]) -> Vec<([u8; 6], Own)> {
    frames.iter().map(|mpdu| own(mpdu).unwrap()).collect()
}

/// HT MCS 7 on 20 MHz.
pub(super) fn ht() -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            HtMcs::new(7).unwrap(),
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap(),
    )
}

/// 6 and 24 Mb/s.
fn legacy_rates() -> NegotiatedLegacyRates {
    NegotiatedLegacyRates::from_rate_elements(&[12, 48], &[]).unwrap()
}

/// What a link's controller is made of: a peer of the format of [`ht`].
pub(super) fn link_rates() -> LinkRates {
    LinkRates {
        peer: RatePeer {
            legacy_rates: legacy_rates(),
            format: PeerFormat::NonHt,
        },
        metric: LinkMetric::new(Dbm::new(-50), Dbm::new(-95)),
    }
}

/// What an HT peer that restricts nothing asks of its aggregates.
fn ht_limits() -> HtLimits {
    HtLimits {
        spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::NoRestriction,
        max_length: oer_protocols_ieee80211_wire::ampdu::PsduOctets::new(65_535),
    }
}

/// Write a station's open QoS link with `attempts` an aggregate member may
/// miss and a lifetime of `lifetime` into its places.
pub(super) fn station_link(attempts: u8, lifetime: Duration) -> StationLink<ModelCaps> {
    StationLink {
        bss: BssData {
            edca: lives(lifetime),
            ..BssData::unknown()
        },
        link: NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_access_point(
                    OwnAddress::new(IndividualAddress::new(Eui48::new(STATION)).unwrap()),
                    Bssid::new(IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap())
                        .unwrap(),
                    PeerQos::Qos,
                ),
                retry: Some(AggregateRetry { attempts }),
                ht: Some(ht_limits()),
                windows: [None; 8],
                management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            first: SequenceNumber::ZERO,
        },
        rates: link_rates(),
    }
}

/// The standard's contention with best effort's MSDUs living `lifetime`,
/// and every other category's the standard's default, so that a lifetime
/// taken of another category shows.
pub(super) fn lives(lifetime: Duration) -> SupportedEdca<ModelCaps> {
    SupportedEdca::new(EdcaParameterSet::new(
        oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::WMM_DEFAULT,
        oer_protocols_ieee80211_contracts_lower_mac::ByCategory {
            best_effort: lifetime,
            background: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
            video: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
            voice: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
        },
    ))
    .expect("the standard's contention fits the model")
}

/// How long a client of these tests may sleep.
const CLIENT_NAP: Duration = Duration::from_millis(1_024);

/// An access point's open link to `client`.
pub(super) fn client_link(client: [u8; 6]) -> ClientLink {
    ClientLink {
        link: PeerLink {
            ends: DataLinkEnds::to_client(
                IndividualAddress::new(Eui48::new(client)).unwrap(),
                IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap(),
                PeerQos::Qos,
            ),
            retry: Some(AggregateRetry { attempts: 3 }),
            ht: Some(ht_limits()),
            windows: [None; 8],
            management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
            sleeps: CLIENT_NAP,
        },
        rates: link_rates(),
    }
}

/// What a section is lent, held apart from the engine.
pub(super) struct Around<'id, L: Queues, const P: usize = MODEL_PLACES> {
    pub port: ModelPort<'id, L, P, Frame, L::Queue>,
    pub net: Net<L::Grant>,
    pub seen: Seen,
    pub told: Controller,
    /// The radio's run, while it runs.
    pub live: Option<oer_protocols_ieee80211_contracts_lower_mac::Running<'id>>,
    pub draws: FixedDraws,
    pub micros: u64,
}

/// A section's turn over the port `P` and the tests' ends.
type TurnOver<'t, 'id, P, G> = Turn<'t, P, (Net<G>, Seen, Controller, FixedDraws)>;

impl<'id, L: Queues, const P: usize> Around<'id, L, P> {
    /// The proof that the radio runs.
    pub const fn live(&self) -> &oer_protocols_ieee80211_contracts_lower_mac::Running<'id> {
        self.live.as_ref().expect("the radio runs")
    }

    pub fn new(
        mut port: ModelPort<'id, L, P, Frame, L::Queue>,
        live: oer_protocols_ieee80211_contracts_lower_mac::Running<'id>,
        net: Net<L::Grant>,
    ) -> Self {
        // A chain stays on the air until the test answers it.
        for category in WmmAccessCategory::ALL {
            port.set_air(category, Air::Hold);
        }
        Self {
            port,
            net,
            seen: Seen::default(),
            draws: FixedDraws,
            live: Some(live),
            told: Controller {
                classes: Vec::new(),
                both: 0,
                desk: desk(),
                up: Vec::new(),
                frames: Vec::new(),
                of: Vec::new(),
                strangers: Vec::new(),
            },
            micros: 1,
        }
    }

    /// Let `micros` pass.
    pub fn pass(&mut self, micros: u64) {
        self.micros += micros;
    }

    /// One section's turn, a microsecond after the last.
    pub fn turn(&mut self) -> TurnOver<'_, 'id, ModelPort<'id, L, P, Frame, L::Queue>, L::Grant> {
        self.micros += 1;
        self.told.up.clear();
        Turn {
            port: &mut self.port,
            network: &mut self.net,
            events: &mut self.seen,
            told: &mut self.told,
            draws: &mut self.draws,
            now: Instant::from_micros(self.micros),
        }
    }
}

/// The station's part of its engine.
pub(super) type StationPart<'r, 'id, const P: usize = MODEL_PLACES, const W: usize = MODEL_WINDOW> =
    super::Part<
        'r,
        'id,
        ModelPort<'id, StationModel, P, Frame, TxList<1>>,
        StationRole,
        Fixed,
        1,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        P,
        W,
    >;

/// The access point's part of its engine.
pub(super) type ApPart<'r, 'id, const CLIENTS: usize, const PEERS: usize> = super::Part<
    'r,
    'id,
    ModelPort<'id, AccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>,
    AccessPointRole,
    Fixed,
    CLIENTS,
    0,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    MODEL_WINDOW,
>;

/// The interface of `$data`, a station's or an access point's, has a receive rule with `$protection`, as
/// its controller gives it before any link. The rule names no BSS.
macro_rules! rule_is {
    ($data:expr, $of:ident, $protection:expr, $around:expr) => {{
        let rule = crate::engine::tests::rules::$of();
        match $data.rule() {
            crate::engine::ReceiveRule::Off(off) => off.set(&rule, $protection, &mut $around.port),
            crate::engine::ReceiveRule::Set(mut set) => {
                set.change(&rule, $protection, &mut $around.port);
            }
        }
    }};
}
pub(super) use rule_is;

/// The rules of [`rule_is`].
pub(super) mod rules {
    use super::ModelCaps;
    use oer_protocols_ieee80211_contracts_lower_mac::{
        AccessPointReceive, ReceiveRule, StationReceive, SupportedFilter,
    };

    pub fn station() -> StationReceive<ModelCaps> {
        StationReceive::OtherBssManagement
    }

    /// Of a station that joins the tests' access point.
    pub fn joins() -> StationReceive<ModelCaps> {
        StationReceive::Bss {
            network: super::access_point_network(),
            filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER)
                .expect("the model receives its members"),
        }
    }

    pub fn access_point() -> AccessPointReceive<ModelCaps> {
        let rules = ReceiveRule::BSS_MEMBER.union(ReceiveRule::Keyless.set());
        let filter = SupportedFilter::new(rules);
        AccessPointReceive {
            filter: filter.expect("the model receives its members"),
        }
    }
}

/// The protection of an interface whose links go under keys.
pub(super) const CCMP: InterfaceProtection = InterfaceProtection::Ccmp128(Spp::NotNegotiated);

/// The data of `$engine` stops, before its radio does.
macro_rules! stop_data {
    ($engine:expr, $turn:expr) => {
        match $engine.data() {
            EngineData::Flowing(flowing) => flowing.stop($turn),
            EngineData::Stopped(_) | EngineData::Rested(_) => panic!("the data flows"),
        }
    };
}
pub(super) use stop_data;

/// The station's engine's flowing data, which the test expects.
pub(super) fn station_flowing<'e, 'r, 'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &'e mut StationEngineOn<'r, 'id, LENT, P, W>,
) -> FlowingData<'e, StationEngineOn<'r, 'id, LENT, P, W>, StationPart<'r, 'id, P, W>> {
    engine.interface().expect("the data flows")
}

/// An access point's engine's flowing data, which the test expects.
pub(super) fn ap_flowing<'e, 'r, 'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    engine: &'e mut ApEngine<'r, 'id, CLIENTS, PEERS, LENT>,
) -> FlowingData<'e, ApEngine<'r, 'id, CLIENTS, PEERS, LENT>, ApPart<'r, 'id, CLIENTS, PEERS>>
where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    engine.access_point().expect("the data flows")
}

/// Act on the station's linked access point.
pub(super) fn linked<'r, 'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut StationEngineOn<'r, 'id, LENT, P, W>,
    act: impl FnOnce(
        &mut LinkedPeer<'_, StationEngineOn<'r, 'id, LENT, P, W>, StationPart<'r, 'id, P, W>>,
    ),
) {
    let mut data = station_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the peer is linked");
    };
    act(&mut linked);
}

/// Name `tid` of a link whose places hold nothing of it, and begin its
/// transmit agreement of `size` on the number told.
pub(super) fn agree<'r, 'id, const LENT: usize>(
    peer: &mut LinkedPeer<'_, StationEngine<'r, 'id, LENT>, StationPart<'r, 'id>>,
    tid: WmmUserPriority,
    size: u16,
    around: &mut Around<'id, StationModel>,
) {
    let NamePlace::Unnamed(unnamed) = peer.naming() else {
        panic!("no TID is named");
    };
    let _ = unnamed.name(tid, &mut around.turn()).unwrap();
    let NamePlace::Named(named) = peer.naming() else {
        panic!("the TID's places hold nothing of it: its number is told at once");
    };
    let _ = named.tx_agreement(granted(size), &mut around.turn());
}

/// A station's engine flowing, its gate open, linked, aggregating at HT
/// MCS 7.
fn station<'e, 'id, const LENT: usize, const P: usize, const W: usize>(
    run: Running<'id, StationModel, P>,
    slot: &'e mut Ground<RoomOf<StationEngineOn<'e, 'id, LENT, P, W>>>,
    budget: u8,
    attempts: u8,
    lifetime: Duration,
) -> (
    &'e mut StationEngineOn<'e, 'id, LENT, P, W>,
    Around<'id, StationModel, P>,
) {
    let (engine, around, _) = station_with_radio(run, slot, budget, attempts, lifetime);
    (engine, around)
}

/// [`station`], with the running radio and its stop's right.
fn station_with_radio<'e, 'id, const LENT: usize, const P: usize, const W: usize>(
    run: Running<'id, StationModel, P>,
    slot: &'e mut Ground<RoomOf<StationEngineOn<'e, 'id, LENT, P, W>>>,
    budget: u8,
    attempts: u8,
    lifetime: Duration,
) -> (
    &'e mut StationEngineOn<'e, 'id, LENT, P, W>,
    Around<'id, StationModel, P>,
    oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
) {
    let Running {
        port,
        data: rights,
        gate,
        live,
        right,
    } = run;
    let mut around = Around::new(port, live, Net::new());
    let (room, contexts) = slot.parts();
    let engine = held(StationEngineOn::place(
        room,
        (
            OneShare,
            Lending {
                section: budget,
                left_free: LENT as u8,
            },
        ),
        POLICY,
        (station_address(), interface(BssData::unknown())),
        rights,
        gate,
        contexts,
    ));
    let EngineData::Rested(data) = engine.data() else {
        panic!("a new engine's data is stopped");
    };
    let mut all = data.flows(around.live());
    let mut flowing = all.interface();
    let _ = open_gate!(flowing, around);
    rule_is!(flowing, station, InterfaceProtection::Open, around);
    let PeerPlace::Free(free) = flowing.access_point() else {
        panic!("the peer is free");
    };
    let _ = free.link(
        station_link(attempts, lifetime),
        Carrying::Carrying,
        &mut around.turn(),
    );
    (engine, around, right)
}

/// Where an engine of the tests lies, in the test's own memory: its room, and the MSDUs in fragments beside it.
pub(super) struct Ground<T> {
    room: MaybeUninit<T>,
    contexts: [FragmentContext; LEAST_CONTEXTS],
}

impl<T> Ground<T> {
    pub(super) const fn new() -> Self {
        Self {
            room: MaybeUninit::uninit(),
            contexts: [const { FragmentContext::new() }; _],
        }
    }

    /// Both, lent apart.
    pub(super) const fn parts(
        &mut self,
    ) -> (&mut MaybeUninit<T>, &mut [FragmentContext; LEAST_CONTEXTS]) {
        (&mut self.room, &mut self.contexts)
    }
}

/// The window of `size` MPDUs that a peer grants.
fn granted(size: u16) -> BlockAckWindow {
    BlockAckWindow::new(size).unwrap()
}

/// The station's MSDU lifetime in the tests: the longest a supported EDCA
/// set holds (500 TU), which no test reaches but those of the lifetime.
const HOUR: Duration = EdcaParameterSet::DEFAULT_MSDU_LIFETIME;

/// The access point's pairwise key of material `byte`, with its transmit
/// key of packet numbers from one.
fn new_key(byte: u8) -> KeyRoom {
    key_of(ACCESS_POINT_ADDRESS, byte)
}

/// The same of `peer`, in a place of its own.
fn key_of(peer: [u8; 6], byte: u8) -> KeyRoom {
    let key = NewKey {
        peer: IndividualAddress::new(Eui48::new(peer)).unwrap(),
        key: oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[byte; 16]),
    };
    Occupied::fill(leaked(), key)
}

/// What `handle` holds, for as long as its place is lent: the handle itself is let go with the
/// test's process. That an engine let go drops its tables is a test of its own.
fn held<'r, T>(handle: Occupied<'r, T>) -> &'r mut T {
    let handle: &'r mut Occupied<'r, T> = std::boxed::Box::leak(std::boxed::Box::new(handle));
    handle
}

/// An empty place for good, as a static of a composition.
fn leaked<T>() -> &'static mut MaybeUninit<T> {
    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()))
}

/// Ask the key of `byte` installed for the station's linked access point.
fn install_key<'id, const LENT: usize>(
    engine: &mut StationEngine<'_, 'id, LENT>,
    around: &mut Around<'id, StationModel>,
    byte: u8,
) -> Rest {
    let mut data = station_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
    };
    let KeyPlace::Empty(empty) = linked.key() else {
        panic!("no key is installed and no write waits");
    };
    empty.install(new_key(byte), &mut around.turn()).0
}

/// Ask the linked access point's key removed.
fn remove_key<'id, const LENT: usize>(
    engine: &mut StationEngine<'_, 'id, LENT>,
    around: &mut Around<'id, StationModel>,
) -> Rest {
    let mut data = station_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
    };
    let KeyPlace::Installed(installed) = linked.key() else {
        panic!("a key is installed and no write waits");
    };
    installed.remove(&mut around.turn())
}

/// Whether the station holds a transmit key: its port key is installed, and
/// no write waits.
fn transmit_key<const LENT: usize>(engine: &StationEngine<'_, '_, LENT>) -> bool {
    match &engine.data {
        Data::Flowing => engine.parts.0.keys.place(Index::residue(0)).is() == KeyIs::Installed,
        Data::Stopped | Data::Rested => false,
    }
}

/// Whether a key's write waits for the air, as the key's view says.
fn key_waits<'id, const LENT: usize>(engine: &mut StationEngine<'_, 'id, LENT>) -> bool {
    let mut data = station_flowing(engine);
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
    };
    matches!(linked.key(), KeyPlace::Writing(_))
}

/// Mutant 5 of the model: a key's write runs the intake. The change waits
/// for the arena on the air; what the network offered meanwhile waits in
/// its queue, and goes once the key is written.
#[test]
fn a_key_change_waits_for_the_air_and_its_write_runs_the_intake() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        let _ = install_key(&mut *engine, &mut around, 1);
        assert!(key_waits(&mut *engine), "the arena is on the air");
        around.net.offer(2, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(
            around.port.published().len(),
            1,
            "nothing goes while the key's write waits"
        );
        assert_eq!(around.net.offered().len(), 1);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(around.port.published().len(), 2);
        assert_eq!(around.net.offered().len(), 0);
        assert!(transmit_key(engine), "the key is the link's");
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// A key's write waits for every category's chain. What was laid behind a
/// chain that ended does not go meanwhile: it would keep the air busy, and
/// the write waiting.
#[test]
fn nothing_laid_goes_while_a_keys_write_waits_for_another_categorys_chain() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        around.net.offer(2, WmmUserPriority::UP5, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(laid(&around).len(), 3, "3 waits behind 1");
        let _ = remove_key(&mut *engine, &mut around);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(key_waits(&mut *engine), "2 is on the air");
        assert_eq!(around.port.published().len(), 2, "3 stays");
        around.port.set_air(WmmAccessCategory::Video, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// The writes of the pairwise keys and of an access point's group key that the port took since the
/// radio started, in order.
pub(super) fn key_ends<L: Queues>(around: &Around<'_, L>) -> Vec<KeyWritten> {
    let written = |installed| match installed {
        true => KeyWritten::Installed,
        false => KeyWritten::Removed,
    };
    let record = around.port.record().iter();
    record
        .filter_map(|programmed| match *programmed {
            Programmed::Pairwise(_, _, key) => Some(written(key.is_some())),
            Programmed::Group(VifRole::AccessPoint, _, key) => Some(written(key.is_some())),
            _ => None,
        })
        .collect()
}

/// The places of the pairwise ones.
pub(super) fn key_places<L: Queues>(around: &Around<'_, L>) -> Vec<u8> {
    let record = around.port.record().iter();
    record
        .filter_map(|programmed| match *programmed {
            Programmed::Pairwise(_, at, _) => {
                let mut every = Index::<8>::every();
                every
                    .find(|index| PairwiseAt::at(*index) == at)
                    .map(Index::to_u8)
            }
            _ => None,
        })
        .collect()
}

/// The station's pairwise key writes the port took, in order: whether each
/// left a key installed.
fn key_writes(around: &Around<'_, StationModel>) -> Vec<bool> {
    around
        .port
        .record()
        .iter()
        .filter_map(|programmed| match *programmed {
            Programmed::Pairwise(VifRole::Station, _, key) => Some(key.is_some()),
            _ => None,
        })
        .collect()
}

/// The engine's order of a key's write: a removal while a chain written
/// under the installed key is on the air waits for its end, and no key is
/// written under it; the next key goes into the empty place. Without the
/// wait the model counts the write.
#[test]
fn a_removal_waits_while_a_protected_chain_is_on_the_air_and_a_key_follows_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        assert_eq!(key_writes(&around), [true], "the air was quiet");
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        let _ = remove_key(&mut *engine, &mut around);
        let _ = engine.round(&mut around.turn());
        assert_eq!(
            around.port.counts().keys_under_air,
            0,
            "no key is written under the protected chain"
        );
        assert!(key_waits(&mut *engine), "the protected chain is on the air");
        assert_eq!(key_writes(&around), [true]);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_writes(&around), [true, false]);
        let _ = install_key(&mut *engine, &mut around, 2);
        assert_eq!(key_writes(&around), [true, false, true]);
        assert_eq!(
            key_ends(&around),
            [
                KeyWritten::Installed,
                KeyWritten::Removed,
                KeyWritten::Installed
            ]
        );
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// Mutant 6 of the model: no MSDU is taken under a key about to go. The
/// key's write waits for the chain on the air, which settles at its end;
/// the frame laid beside it under the old key is withdrawn, its number
/// back, and the intake goes on under the new key.
#[test]
fn a_key_change_waits_for_the_air_and_the_intake_goes_on_under_the_new_key() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        // 1 on the air alone (no agreement: one MPDU at a time); 2 laid
        // beside it under the old key.
        assert_eq!(around.port.published().len(), 1);
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        let _ = install_key(&mut *engine, &mut around, 1);
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        // The key's write waits for the air; nothing is taken.
        assert!(key_waits(&mut *engine));
        assert_eq!(around.net.offered().len(), 1);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        // 1 delivered, the key written, 2 withdrawn as written under the old
        // key, 3 goes under the new one with the number 2 gave back.
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        assert_eq!(around.net.home(), [1, 2, 3], "{}", shown(&around));
        assert_eq!(around.port.published().len(), 2);
        assert_eq!(around.net.offered().len(), 0);
        assert_eq!(first_sequence(&around, 1), 1);
    });
}

/// The sequence number of the first frame of the `index`th publication.
fn first_sequence<L: Queues>(around: &Around<'_, L>, index: usize) -> u16 {
    let front = &around.port.published()[index].frames[0];
    SequenceNumber::from_sequence_control(
        oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([front[22], front[23]]),
    )
    .get()
}

/// A frame that was transmitted and waited for its retry goes home at a
/// key's end: its number was seen, so a BlockAckReq to the window's new
/// head is owed.
#[test]
fn a_key_change_owes_a_block_ack_request_for_a_transmitted_frame_it_sent_home() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 2, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        let _ = install_key(&mut *engine, &mut around, 1);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        // Both missed and were kept for a retry; the key's end sent them
        // home.
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(around.net.home(), [1, 2]);
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(0, 2))]
        );
    });
}

/// A key change withdraws the transmitted frames kept for their retry and
/// the frame laid beside them under the old key, whose number goes back,
/// and owes a BlockAckReq to the window's new head: the peer's window
/// moves past what went and waits at the next number drawn, which the next
/// MSDU takes under the new key. Once the BlockAckReq went, it is owed no
/// more.
#[test]
fn a_key_change_owes_a_block_ack_request_to_the_next_number_and_it_ends_once_sent() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 4, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        // 1 and 2 (numbers 0 and 1) on the air, 3 (number 2) laid beside
        // them under the old key.
        assert_eq!(around.port.published().len(), 1);
        assert_eq!(around.net.offered().len(), 0);
        assert!(mpdu_of(&around, 3).is_some(), "3 was laid");
        let _ = install_key(&mut *engine, &mut around, 1);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(
            around.seen.0[1..],
            [
                Event::Lost(DataLoss::LeftBehind),
                Event::Lost(DataLoss::LeftBehind),
                Event::Lost(DataLoss::LeftBehind)
            ],
            "the kept frames and the one laid under the old key were withdrawn"
        );
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(0, 2))]
        );
        around.port.set_air(BEST_EFFORT, Air::Ack);
        assert!(own_frames!(engine, around).is_empty(), "once");
        // 4 goes under the new key with the number 3 gave back.
        around.net.offer(4, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 2, "{}", shown(&around));
        assert_eq!(first_sequence(&around, 1), 2);
    });
}

/// A section whose budget ran out owes no round for a named TID's queue:
/// nothing takes from it until its name ends.
#[test]
fn a_named_tids_queue_owes_no_round() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 1, 2, HOUR);
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        });
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        around.net.offer(2, WmmUserPriority::UP5, DESTINATION);
        // 2 took the budget; 1 waits for the name's end.
        assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.offered().len(), 1);
    });
}

/// While a chain is on the air on best effort, the next chain's frames are
/// laid beside it, one publication, past the end of the window too, the intake owing nothing;
/// voice goes on its own hardware queue. The chain's end publishes what was laid meanwhile, in the
/// turn of the settlement.
#[test]
fn a_category_s_next_chain_is_laid_beside_the_air_and_goes_in_the_turn_of_its_settlement() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 3, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        // 1 and 2 (numbers 0 and 1) on the air; 3 and 4 are laid beside them, 4 (number 3) past
        // the window of three.
        for id in 3..=4 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        around.net.offer(5, WmmUserPriority::UP6, DESTINATION);
        assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.offered().len(), 0, "{}", shown(&around));
        assert!(mpdu_of(&around, 3).is_some(), "3 was laid beside the air");
        assert!(mpdu_of(&around, 4).is_some(), "and 4 past the window");
        assert_eq!(around.port.published().len(), 2, "voice went at once");
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        let published = around.port.published();
        assert_eq!(published.len(), 3, "{}", shown(&around));
        assert_eq!(published[0].frames.len(), 2);
        assert_eq!(
            published[2].frames.len(),
            2,
            "3 and 4 went together in the settlement's turn"
        );
        assert_eq!(around.net.offered().len(), 0);
    });
}

/// A named TID's MSDU is not laid while the TID's frames are on the air:
/// it waits for the name's end.
#[test]
fn a_named_tids_msdu_is_not_laid_behind_its_chain() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
        }
        // 1 on the air, 2 laid beside it; UP0 is named.
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        });
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.offered().len(), 1);
        assert!(mpdu_of(&around, 3).is_none(), "3 was not written");
    });
}

/// A frame kept for its retry heads its list, and a new frame joins its
/// aggregate behind it; the aggregate's settlement reports the rate it
/// went at.
#[test]
fn a_frame_kept_for_its_retry_goes_first_and_a_new_one_joins_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        for id in 2..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        // 2 and 3 on the air; 4 waits for their end.
        around.net.offer(4, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around
            .port
            .acknowledge(FrameSet::prefix(ChainLength::constant::<1>()));
        let _ = engine.transmitted(&mut around.turn());
        let published = around.port.published();
        assert_eq!(published.len(), 3);
        assert_eq!(published[1].frames.len(), 2);
        // 3, missed, goes again before 4.
        let retry = &published[2].frames;
        assert_eq!(retry.len(), 2, "{}", shown(&around));
        assert_eq!(named(&retry[0]), Some(3));
        assert_ne!(retry[0][1] & 0x08, 0, "a retry");
        assert_eq!(retry[1][1] & 0x08, 0, "4's first transmission");
        assert!(around.seen.0.iter().any(|event| matches!(
            event,
            Event::Settled(settled) if settled.members == 2 && settled.rate == Some(ht())
        )));
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty());
    });
}

/// An aggregate of a link that ended keeps nothing for a retry: what it
/// missed goes home.
#[test]
fn an_aggregate_of_an_ended_link_sends_what_it_missed_home() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published()[0].frames.len(), 2);
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        let mut home = around.net.home().clone();
        home.sort_unstable();
        assert_eq!(home, [1, 2]);
        assert_eq!(around.port.published().len(), 1);
    });
}

/// What was told of the MSDUs `ids`, whose link ended as their chain was on the air and which `air` then ended, of whose
/// frames the first `heard` were acknowledged: the losses, the settlement of a chain, and the end of a frame alone.
fn told_of_an_ended_link(
    msdus: u32,
    (air, heard): (Air, FrameSet),
) -> (
    Vec<DataLoss>,
    Vec<crate::events::AggregateSettled>,
    Vec<AloneEnd>,
) {
    let mut told = None;
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=msdus {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        assert!(around.seen.0.is_empty(), "the chain is on the air yet");
        let before = lessons(engine);
        around.port.set_air(BEST_EFFORT, air);
        if air == Air::Ack {
            around.port.acknowledge(heard);
        }
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(lessons(engine), before, "an ended link teaches nothing");
        let losses = around.seen.0.iter().filter_map(|event| match event {
            Event::Lost(loss) => Some(*loss),
            _ => None,
        });
        let settled = around.seen.0.iter().filter_map(|event| match event {
            Event::Settled(settled) => Some(*settled),
            _ => None,
        });
        told = Some((losses.collect(), settled.collect(), around.seen.1.clone()));
    });
    told.expect("it ran")
}

/// Each MSDU of a chain whose link ended has one end: the peer acknowledged it, or it is lost, by its reason.
#[test]
fn each_msdu_of_a_chain_whose_link_ended_is_told_of_once() {
    use DataLoss::{Indeterminate, LeftBehind};
    let first = FrameSet::prefix(ChainLength::constant::<1>());
    let all = FrameSet::prefix(ChainLength::constant::<3>());
    for (air, heard, acknowledged, losses) in [
        (Air::Ack, all, 3, vec![]),
        (Air::Ack, first, 1, vec![LeftBehind; 2]),
        (Air::NoAck, first, 0, vec![LeftBehind; 3]),
        (Air::Collides, first, 0, vec![LeftBehind; 3]),
        (Air::RefusesKey, first, 0, vec![Indeterminate; 3]),
    ] {
        let (lost, settled, alone) = told_of_an_ended_link(3, (air, heard));
        let [settled] = settled[..] else {
            panic!("one chain settled by {air:?}: {settled:?}");
        };
        assert_eq!(lost, losses, "{air:?}");
        let dropped = u8::try_from(losses.len()).unwrap();
        assert_eq!(
            (
                settled.members,
                settled.acknowledged,
                settled.dropped,
                settled.retried
            ),
            (3, acknowledged, dropped, 0),
            "{air:?}"
        );
        assert_eq!(settled.answered, air == Air::Ack);
        assert!(alone.is_empty());
    }
}

/// A frame that went alone as its link ended, too.
#[test]
fn an_msdu_alone_whose_link_ended_is_told_of_once() {
    let all = FrameSet::prefix(ChainLength::constant::<1>());
    for (air, end, losses) in [
        (Air::Ack, AloneEnd::Acknowledged, vec![]),
        (Air::NoAck, AloneEnd::Unanswered, vec![DataLoss::LeftBehind]),
        (
            Air::RefusesKey,
            AloneEnd::Unknown,
            vec![DataLoss::Indeterminate],
        ),
    ] {
        let (lost, settled, alone) = told_of_an_ended_link(1, (air, all));
        assert_eq!((lost, alone), (losses, vec![end]), "{air:?}");
        assert!(settled.is_empty());
    }
}

/// A missed aggregate's retry holds only its missed frames, and its answer
/// settles them, not the frames acknowledged before.
#[test]
fn an_aggregates_retry_settles_its_missed_frames_alone() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published()[0].frames.len(), 3);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around
            .port
            .acknowledge(FrameSet::prefix(ChainLength::constant::<1>()));
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(laid(&around), [2, 3]);
        assert_eq!(around.port.published()[1].frames.len(), 2, "2 and 3 again");
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty());
        assert!(around.seen.0.iter().any(|event| matches!(
            event,
            Event::Settled(settled) if settled.members == 2 && settled.acknowledged == 2
        )));
        assert_eq!(around.port.published().len(), 2);
    });
}

/// A missed aggregate's retry spends the attempts of its missed frames
/// alone: missed again, both have no attempt left and go home.
#[test]
fn an_aggregates_retry_spends_the_attempts_of_its_missed_frames() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around
            .port
            .acknowledge(FrameSet::prefix(ChainLength::constant::<1>()));
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(around.port.published()[1].frames.len(), 2, "2 and 3 again");
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around.port.acknowledge(FrameSet::from_bits(0));
        let _ = engine.transmitted(&mut around.turn());
        let mut home = around.net.home().clone();
        home.sort_unstable();
        assert_eq!(home, [1, 2, 3]);
        assert_eq!(take_own(&mut around).len(), 1);
        assert_eq!(around.port.published().len(), 2, "no third attempt");
    });
}

/// An aggregate that loses its slot to another queue spends an attempt of each of its frames, goes
/// again behind a wider window and unsent, so without the Retry bit, and is given up at its
/// agreement's attempts (IEEE Std 802.11-2024, 10.23.2.12.1 and 10.23.2.2).
#[test]
fn an_aggregate_that_loses_its_slot_spends_an_attempt_of_each_frame() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        for _ in 0..2 {
            around.port.set_air(BEST_EFFORT, Air::Collides);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Hold);
        }
        let [first, second, request] = around.port.published() else {
            panic!("two attempts, then the word of the window that moved")
        };
        assert_eq!((first.frames.len(), second.frames.len()), (2, 2));
        assert_eq!(request.frames.len(), 1);
        assert_eq!(request.frames[0][0], 0x84, "a BlockAckReq");
        let mut fronts = first.frames.iter().chain(&second.frames);
        assert!(fronts.all(|front| front[1] & 0x08 == 0));
        assert!(first.backoff < second.backoff);
        let lost = |event: &&Event| **event == Event::Lost(DataLoss::RetryLimit);
        assert_eq!(around.seen.0.iter().filter(lost).count(), 2);
    });
}

/// An aggregate of a link that ended keeps nothing for the next link: what
/// it missed goes home, and the new link sends none of it.
#[test]
fn an_aggregate_of_an_ended_link_keeps_nothing_for_the_next_link() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("the access point is free");
            };
            let _ = free.link(
                station_link(2, HOUR),
                Carrying::Carrying,
                &mut around.turn(),
            );
        }
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        let mut home = around.net.home().clone();
        home.sort_unstable();
        assert_eq!(home, [1, 2]);
        assert_eq!(around.port.published().len(), 1);
    });
}

/// A category whose next publication is laid waits for its chain's end
/// and takes none of the budget: another category's MSDU takes it.
#[test]
fn a_waiting_category_takes_no_budget_and_another_category_goes() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 1, 2, HOUR);
        // No agreement: a publication takes a single.
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
        }
        // 1 on the air, 2 laid beside it: best effort's next publication
        // is laid, and 4 waits for the chain's end.
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        around.net.offer(3, WmmUserPriority::UP6, DESTINATION);
        around.net.offer(4, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(mpdu_of(&around, 3).is_some(), "voice went");
        assert!(mpdu_of(&around, 4).is_none(), "4 waits");
        assert_eq!(around.net.offered().len(), 1);
    });
}

/// A link without QoS has no TID's space to name: the naming is refused and
/// nothing changes.
#[test]
fn a_link_without_qos_names_no_tid() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        let mut link = station_link(2, HOUR);
        link.link.data.ends = DataLinkEnds::to_access_point(
            OwnAddress::new(IndividualAddress::new(Eui48::new(STATION)).unwrap()),
            Bssid::new(IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap()).unwrap(),
            PeerQos::NonQos,
        );
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.access_point() else {
                panic!("the access point is free");
            };
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            assert!(matches!(
                unnamed.name(WmmUserPriority::UP0, &mut around.turn()),
                Err(NoSpace)
            ));
            assert!(matches!(peer.naming(), NamePlace::Unnamed(_)));
        });
    });
}

/// A section takes its budget and owes a round while another category's
/// MSDUs wait to be taken.
#[test]
fn a_section_takes_its_budget_and_owes_a_round_while_more_wait() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 1, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        around.net.offer(2, WmmUserPriority::UP6, DESTINATION);
        around.net.offer(3, WmmUserPriority::UP5, DESTINATION);
        assert_eq!(engine.offered(&mut around.turn()), Rest::Round);
        assert_eq!(around.net.offered().len(), 2);
        assert_eq!(engine.round(&mut around.turn()), Rest::Round);
        assert_eq!(around.net.offered().len(), 1);
        assert_eq!(engine.round(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.offered().len(), 0);
        assert_eq!(around.port.published().len(), 3);
    });
}

/// A removal asked in a running link waits for the frame written under the
/// key to end, as a change does: then the key is removed, the slot told
/// empty, and the link holds no transmit key.
#[test]
fn a_removal_waits_for_the_air_then_removes_the_key_and_tells_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        let _ = engine.round(&mut around.turn());
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = remove_key(&mut *engine, &mut around);
        assert!(key_waits(&mut *engine), "the removal waits for the air");
        assert_eq!(key_writes(&around), [true]);
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_writes(&around), [true, false], "the key is removed");
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        assert!(!transmit_key(engine), "no transmit key after the removal");
    });
}

/// While a removal waits for the air, the intake stops: an MSDU offered
/// then waits in its queue, written under no key, until the removal is
/// written.
#[test]
fn an_msdu_offered_while_a_removal_waits_is_not_written() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        let _ = engine.round(&mut around.turn());
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = remove_key(&mut *engine, &mut around);
        around.net.offer(2, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(!laid(&around).contains(&2), "the MSDU is not written");
        assert_eq!(around.net.offered().len(), 1, "it waits in its queue");
    });
}

/// While the gate closes, the intake stops: an MSDU offered then waits in
/// its queue.
#[test]
fn an_msdu_offered_while_the_gate_closes_is_not_written() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = close_gate!(station_flowing(&mut *engine), around);
        around.net.offer(2, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(!laid(&around).contains(&2), "the MSDU is not written");
        assert_eq!(around.net.offered().len(), 1, "it waits in its queue");
    });
}

/// A link that ends while its key waits to be installed takes the key with
/// it: nothing is installed once the air is quiet, the place that it came
/// in is back, and the next link finds the key's empty.
#[test]
fn a_link_that_ends_drops_the_key_that_waited_for_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = install_key(&mut *engine, &mut around, 1);
        assert!(key_waits(&mut *engine), "the chain is on the air");
        let mut flowing = station_flowing(&mut *engine);
        let PeerPlace::Linked(linked) = flowing.access_point() else {
            panic!("the access point is linked");
        };
        let _ = linked.unlink(&mut around.turn());
        let PeerPlace::Free(free) = flowing.access_point() else {
            panic!("the access point is free");
        };
        let _ = free.link(
            station_link(2, HOUR),
            Carrying::Carrying,
            &mut around.turn(),
        );
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_writes(&around), [] as [bool; 0]);
        assert!(
            engine.key_room(Peer::new(0).unwrap()).is_some(),
            "its place is back"
        );
        assert!(!transmit_key(engine));
        assert!(!key_waits(&mut *engine));
    });
}

/// The place that a key crossed in is given once: as the key is written, also after the data's stop.
/// One that nobody asked for comes back as the next key is brought, and none is lost.
#[test]
fn the_place_of_a_key_comes_back_once() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let peer = Peer::new(0).unwrap();
        assert!(engine.key_room(peer).is_none());
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = install_key(&mut *engine, &mut around, 1);
        assert!(engine.key_room(peer).is_none(), "the key waits in it");
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(engine.key_room(peer).is_some());
        assert!(engine.key_room(peer).is_none());
        for (byte, comes) in [(2, false), (3, true)] {
            linked(&mut *engine, |peer| {
                let KeyPlace::Installed(installed) = peer.key() else {
                    panic!("the key is installed");
                };
                let (_, earlier) = installed.renew(new_key(byte), &mut around.turn());
                assert_eq!(earlier.is_some(), comes);
            });
        }
        let _ = stop_data!(engine, &mut around.turn());
        assert!(engine.key_room(peer).is_some(), "the last one's");
    });
}

/// A stop while a key's removal waits for the air writes nothing and tells
/// no key's end (it is the end of the run's keys), and an end read after it
/// writes nothing either.
#[test]
fn a_stop_during_a_removal_writes_nothing_and_tells_no_end() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        let _ = engine.round(&mut around.turn());
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        // The removal waits for the arena on the air.
        let _ = remove_key(&mut *engine, &mut around);
        let _ = stop_data!(engine, &mut around.turn());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(key_writes(&around), [true]);
    });
}

/// Mutant 17 of the model: a stop does not leave a key's write waiting.
/// The change that waits for the air is the stopped link's: it is dropped
/// and no end is told; the gate, open at the stop, is shut at the rest.
#[test]
fn a_stop_during_a_key_change_drops_it_and_the_rest_shuts_the_gate() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, mut right) = station_with_radio(run, &mut slot, 4, 2, HOUR);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = install_key(&mut *engine, &mut around, 1);
        let _ = stop_data!(engine, &mut around.turn());
        // The change was the stopped link's: it is not installed, and
        // nothing is told.
        assert_eq!(key_ends(&around), [] as [KeyWritten; 0]);
        assert_eq!(
            engine.gate.is(),
            GateIs::Open,
            "the gate rests at the radio's stop"
        );
        let seen = &mut around.seen;
        let _live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, seen);
            },
        );
        assert_eq!(key_ends(&around), [] as [KeyWritten; 0]);
        assert_eq!(key_writes(&around), [] as [bool; 0]);
        assert_eq!(engine.gate.is(), GateIs::Shut);
    });
}

#[test]
fn a_station_without_an_agreement_sends_one_mpdu_at_a_time_and_delivers_in_order() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        // One MPDU on the air, the next laid beside it; the third waits for
        // its end.
        assert_eq!(around.port.published().len(), 1);
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        assert_eq!(around.net.offered().len(), 1);
        for _ in 0..3 {
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
        }
        assert_eq!(around.net.home(), [1, 2, 3]);
        assert_eq!(lessons(engine), 3);
        assert!(
            around
                .port
                .published()
                .iter()
                .all(|went| went.frames.len() == 1)
        );
    });
}

#[test]
fn a_station_under_an_agreement_aggregates_within_its_window() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 2, &mut around);
        });
        for id in 1..=4 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        for _ in 0..5 {
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
        }
        assert!(
            around
                .port
                .published()
                .iter()
                .all(|went| went.frames.len() <= 2)
        );
        assert_eq!(around.net.home(), [1, 2, 3, 4]);
    });
}

#[test]
fn a_station_without_a_link_refuses_what_the_network_offers_at_once() {
    running::<StationModel, _>(|run| {
        let Running {
            port,
            data: rights,
            gate,
            live,
            ..
        } = run;
        let mut slot = Ground::new();
        let (room, contexts) = slot.parts();
        let engine = held(StationEngine::<'_, '_, 8>::place(
            room,
            (
                OneShare,
                Lending {
                    section: 4,
                    left_free: 4,
                },
            ),
            POLICY,
            (station_address(), interface(BssData::unknown())),
            rights,
            gate,
            contexts,
        ));
        let mut around = Around::new(port, live, Net::new());
        let EngineData::Rested(data) = engine.data() else {
            panic!("stopped");
        };
        let _ = data.flows(around.live());
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.home(), [1]);
        assert_eq!(around.net.refused, [1], "the network has no link for it");
        assert!(around.seen.0.is_empty());
    });
}

#[test]
fn a_held_link_keeps_its_data_until_released() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(around.port.published().is_empty());
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        assert_eq!(around.port.published().len(), 1);
    });
}

/// The deleted actor's test of this name: a TID's named number (an ADDBA
/// Request's Starting Sequence Number) holds the TID's data until its
/// agreement begins, on that number, and the first data MPDU after carries
/// it.
#[test]
fn the_addba_starting_sequence_is_the_first_data_mpdu_numbered_after_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        });
        // Nothing of UP0 was in the port: its number is told at once.
        assert_eq!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT),
            Some((WmmUserPriority::UP0, SequenceNumber::ZERO))
        );
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(around.port.published().is_empty());
        linked(&mut *engine, |peer| {
            let NamePlace::Named(named) = peer.naming() else {
                panic!("UP0's number was told");
            };
            assert_eq!(named.number(), SequenceNumber::ZERO);
            let _ = named.tx_agreement(granted(2), &mut around.turn());
        });
        assert_eq!(around.port.published().len(), 1);
        // The first data MPDU after the name carries the named number.
        let front = mpdu_of(&around, 1).unwrap();
        let control = oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
            front[22], front[23],
        ]);
        assert_eq!(SequenceNumber::from_sequence_control(control).get(), 0);
    });
}

/// A named TID is told its number once its access category's list is
/// empty and its hardware queue free: the frame laid beside the air before
/// the name goes first, and what waited in the queue goes under the
/// agreement begun on the told number.
#[test]
fn a_named_tid_is_told_its_number_once_its_frames_in_the_book_have_gone() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        // 1 (number 0) on the air, 2 (number 1) laid beside it.
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        linked(&mut *engine, |peer| {
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        });
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none(),
            "UP0's 1 is on the air"
        );
        linked(&mut *engine, |peer| {
            assert!(matches!(peer.naming(), NamePlace::Draining(_)));
        });
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none(),
            "UP0's 2 went at 1's end"
        );
        assert_eq!(around.port.published().len(), 2);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(
            engine.parts.0.number_of(PeerOf::ACCESS_POINT),
            Some((WmmUserPriority::UP0, SequenceNumber::new(2).unwrap()))
        );
        assert_eq!(around.port.published().len(), 2, "3 waits");
        linked(&mut *engine, |peer| {
            let NamePlace::Named(named) = peer.naming() else {
                panic!("UP0's number was told");
            };
            let _ = named.tx_agreement(granted(2), &mut around.turn());
        });
        assert_eq!(around.port.published().len(), 3, "{}", shown(&around));
        assert_eq!(first_sequence(&around, 2), 2, "3 carries the told number");
    });
}

/// A voice MSDU goes at once on its own hardware queue beside a best
/// effort backlog.
#[test]
fn a_voice_msdu_goes_at_once_beside_a_best_effort_backlog() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        // 1 on the air, 2 laid beside it, 3 waits for its end.
        around.net.offer(4, WmmUserPriority::UP6, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let second = &around.port.published()[1].frames[0];
        assert_eq!(second[24] & 0x07, 6, "the voice MSDU went second");
        assert_eq!(around.net.offered().len(), 1);
    });
}

/// A TID whose window is out whole has its next frame laid behind it; the other TID of its category
/// waits for that one publication and no longer.
#[test]
fn a_tid_with_its_window_out_lets_the_other_tid_of_its_category_go_behind_one_publication() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 1, &mut around);
        });
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        around.net.offer(4, WmmUserPriority::UP3, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        // 1 is UP0's window of one; 2 lies behind it.
        assert_eq!(laid(&around), [1, 2]);
        for _ in 0..4 {
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
        }
        assert_eq!(around.net.home(), [1, 2, 4, 3]);
    });
}

/// Two shares are two of the longest chain, the engine's own and one that is being written: 66 of 32.
#[test]
fn a_port_with_a_buffer_too_few_has_no_two_shares() {
    let chain = ChainLength::constant::<32>();
    assert_eq!(shares_refusal::<TwoShares>(chain, 1, 66), None);
    assert!(shares_refusal::<TwoShares>(chain, 1, 65).is_some());
    assert_eq!(shares_refusal::<OneShare>(chain, 1, 33), None);
}

/// Beside a chain on the air the next one is gathered while no higher category asks. One that asks,
/// its own publication laid already, keeps a whole one of the buffers free.
#[test]
fn a_higher_category_that_asks_keeps_a_whole_publication_free() {
    /// Of the capabilities' longest chain no two fit: the second share is there for the asking alone.
    fn beside(voice: core::ops::Range<u32>) -> usize {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around) = station(run, &mut slot, 64, 2, HOUR);
            linked(&mut *engine, |peer| {
                agree(peer, WmmUserPriority::UP0, 8, &mut around);
            });
            for id in 100..108 {
                around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
            }
            let _ = engine.offered(&mut around.turn());
            for id in voice {
                around.net.offer(id, WmmUserPriority::UP6, DESTINATION);
            }
            for id in 108..116 {
                around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
            }
            let _ = engine.offered(&mut around.turn());
            let data = laid(&around).into_iter().filter(|id| *id >= 100);
            data.count()
        })
    }
    assert_eq!(
        beside(0..0),
        16,
        "nobody higher asks: the next chain is whole"
    );
    // One of voice is on the air and one is laid, and the third asks.
    assert_eq!(beside(1..4), 8, "voice asks");
}

/// The deleted actor's `a_link_that_goes_returns_every_queued_msdu_once`:
/// a link that ends while its MSDUs wait (behind a window, behind the air)
/// sends each home exactly once.
#[test]
fn a_link_that_ends_sends_every_waiting_msdu_home_once() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 1, &mut around);
        });
        for id in 1..=4 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        // The queued ones went home at the unlink; the one on the air at
        // its end.
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        let mut home = around.net.home().clone();
        home.sort_unstable();
        assert_eq!(home, [1, 2, 3, 4]);
        assert_eq!(around.net.offered().len(), 0);
    });
}

/// A halt with an arena on the air: the stop answers at once, what waited
/// and what the standby held go up, the frame on the air is reported
/// lost with its fate unknown once and comes up inside the radio's stop;
/// every place rests, and the second run over
/// the next opening is as the first.
#[test]
fn a_halt_with_a_chain_on_the_air_reports_it_unknown_once_at_the_radio_s_stop() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, mut right) = station_with_radio(run, &mut slot, 4, 2, HOUR);
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = stop_data!(engine, &mut around.turn());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
        // What waited is the network's to end; what was laid beside the chain
        // went at once, left behind; the frame on the air stays the port's
        // until the radio's stop.
        assert_eq!(around.net.home(), [1, 2, 3]);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        let seen = &mut around.seen;
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, seen);
            },
        );
        around.live = Some(live);
        assert_eq!(
            around.seen.0[1..],
            [Event::Lost(DataLoss::Indeterminate)],
            "the radio's stop ended the chain: its frame is lost unknown once"
        );
        assert!(laid(&around).is_empty(), "the book rests empty");
        assert_eq!(engine.gate.is(), GateIs::Shut);
        let EngineData::Rested(data) = engine.data() else {
            panic!("the data is stopped");
        };
        // The second run is as the first: the same places, the gate opened
        // again, a new link, and a frame that goes and comes home.
        let mut all = data.flows(around.live());
        let mut flowing = all.interface();
        let _ = open_gate!(flowing, around);
        rule_is!(flowing, station, InterfaceProtection::Open, around);
        let PeerPlace::Free(free) = flowing.access_point() else {
            panic!("the peer rests free");
        };
        let _ = free.link(
            station_link(2, HOUR),
            Carrying::Carrying,
            &mut around.turn(),
        );
        around.net.offer(4, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(around.net.home(), [1, 2, 3, 4], "4 was laid");
        assert!(laid(&around).is_empty(), "4 went");
        assert_eq!(around.seen.0.len(), 2, "nothing lost in the second run");
    });
}

/// The station's halt: the data's stop, then the radio's stop with every
/// place's rest, and its start again.
fn halt<'id>(
    engine: &mut StationEngine<'_, 'id, 8>,
    around: &mut Around<'id, StationModel>,
    right: &mut oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
) {
    let _ = stop_data!(engine, &mut around.turn());
    let seen = &mut around.seen;
    let live = crate::model::cycle(
        &mut around.port,
        around.live.take().unwrap(),
        right,
        |port, stopped| {
            let EngineData::Stopped(data) = engine.data() else {
                panic!("the data is stopped");
            };
            data.rest(stopped, port, seen);
        },
    );
    around.live = Some(live);
}

/// The second run begins as the first: the data flows, the gate opens by
/// the new run's half, and the access point is linked again.
fn flow_again<'id>(engine: &mut StationEngine<'_, 'id, 8>, around: &mut Around<'id, StationModel>) {
    let EngineData::Rested(data) = engine.data() else {
        panic!("the data is stopped");
    };
    let mut all = data.flows(around.live());
    let mut flowing = all.interface();
    let _ = open_gate!(flowing, around);
    rule_is!(flowing, station, InterfaceProtection::Open, around);
    let PeerPlace::Free(free) = flowing.access_point() else {
        panic!("the peer rests free");
    };
    let _ = free.link(
        station_link(2, HOUR),
        Carrying::Carrying,
        &mut around.turn(),
    );
}

/// A halt with the port's key installed: the stop leaves
/// the port's key installed, the radio's reset clears it, and the rest
/// writes the place empty without a write. The second run installs its key
/// into the empty place as the first did: one write, no removal.
#[test]
fn a_halt_with_a_key_installed_rests_its_place_empty_and_the_second_run_installs_as_the_first() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, mut right) = station_with_radio(run, &mut slot, 4, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        let _ = engine.round(&mut around.turn());
        assert!(transmit_key(engine));
        assert_eq!(key_writes(&around), [true]);
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        halt(&mut *engine, &mut around, &mut right);
        assert_eq!(
            engine.parts.0.keys.place(Index::residue(0)).is(),
            KeyIs::Empty,
            "the place rests empty"
        );
        assert_eq!(
            key_writes(&around),
            [] as [bool; 0],
            "nothing is written since the radio's stop"
        );
        flow_again(&mut *engine, &mut around);
        let _ = install_key(&mut *engine, &mut around, 2);
        let _ = engine.round(&mut around.turn());
        assert!(transmit_key(engine));
        assert_eq!(key_writes(&around), [true], "installed, no removal");
    });
}

/// An access point's engine of `PEERS` flowing, its gate open, with two
/// clients linked.
fn access_point<'e, 'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    run: Running<'id, AccessPointModel<CLIENTS>>,
    slot: &'e mut Ground<RoomOf<ApEngine<'e, 'id, CLIENTS, PEERS, LENT>>>,
    budget: u8,
) -> (
    &'e mut ApEngine<'e, 'id, CLIENTS, PEERS, LENT>,
    Around<'id, AccessPointModel<CLIENTS>>,
)
where
    AccessPointModel<CLIENTS>:
        Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>> + Clients<CLIENTS>,
{
    let (engine, around, _) = access_point_with_radio(run, slot, budget);
    (engine, around)
}

/// [`access_point`], with the running radio and its stop's right.
fn access_point_with_radio<'e, 'id, const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    run: Running<'id, AccessPointModel<CLIENTS>>,
    slot: &'e mut Ground<RoomOf<ApEngine<'e, 'id, CLIENTS, PEERS, LENT>>>,
    budget: u8,
) -> (
    &'e mut ApEngine<'e, 'id, CLIENTS, PEERS, LENT>,
    Around<'id, AccessPointModel<CLIENTS>>,
    oer_protocols_ieee80211_contracts_lower_mac::StopRight<'id>,
)
where
    AccessPointModel<CLIENTS>:
        Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>> + Clients<CLIENTS>,
{
    let Running {
        port,
        data: rights,
        gate,
        live,
        right,
    } = run;
    let mut around = Around::new(port, live, Net::new());
    let (room, contexts) = slot.parts();
    let engine = held(ApEngine::place(
        room,
        (
            OneShare,
            Lending {
                section: budget,
                left_free: LENT as u8,
            },
        ),
        POLICY,
        (
            access_point_address(),
            interface(BssData {
                edca: lives(AP_LIFETIME),
                ..BssData::unknown()
            }),
        ),
        AccessPointModel::<CLIENTS>::rights(rights),
        gate,
        contexts,
    ));
    let EngineData::Rested(data) = engine.data() else {
        panic!("a new engine's data is stopped");
    };
    let mut all = data.flows(around.live());
    let mut flowing = all.interface();
    let _ = open_gate!(flowing, around);
    rule_is!(flowing, access_point, InterfaceProtection::Open, around);
    for (peer, client) in [(0, CLIENT_A), (1, CLIENT_B)] {
        let PeerPlace::Free(free) = flowing.client(Client::new(peer).unwrap()) else {
            panic!("the peer is free");
        };
        let _ = free.link(client_link(client), Carrying::Carrying, &mut around.turn());
    }
    (engine, around, right)
}

/// What a pass costs grows with the clients that are linked and not with the places for them: with
/// two of nine linked no section goes over the table, whatever comes and goes.
#[test]
fn no_pass_goes_over_the_places_of_the_clients() {
    let steps = || crate::names::tests::STEPS.with(core::cell::Cell::get);
    running::<AccessPointModel<9>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 9, 10, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        let before = steps();
        for id in 0..8 {
            let to = if id % 2 == 0 { CLIENT_A } else { CLIENT_B };
            around.net.offer(id, WmmUserPriority::UP0, to);
            let _ = engine.offered(&mut around.turn());
            around.port.land(
                &receive::uplink(0x0108, if id % 2 == 0 { CLIENT_B } else { CLIENT_A }),
                receive::meta(),
            );
            let _ = engine.received(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
            let _ = engine.round(&mut around.turn());
            let _ = engine.due(&mut around.turn());
            let _ = engine.deadline();
        }
        assert!(laid(&around).is_empty(), "all of it went");
        assert_eq!(steps(), before, "a walk over the whole table");
    });
}

#[test]
fn an_access_points_msdu_is_laid_and_its_memory_comes_home_at_once() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        // Laid in the port's buffer: its memory came home at once.
        assert_eq!(around.net.home(), [7]);
        let front = mpdu_of(&around, 7).unwrap().to_vec();
        // A QoS data frame from the DS: Address 1 the client, 2 the access
        // point, 3 the source; then LLC/SNAP and the body.
        assert_eq!(front.len(), 26 + 8 + PAYLOAD);
        assert_eq!(front[0], 0x88);
        assert_eq!(front[1] & 0x03, 0x02);
        assert_eq!(front[4..10], CLIENT_B);
        assert_eq!(front[10..16], ACCESS_POINT_ADDRESS);
        assert_eq!(front[16..22], STATION);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty(), "it went");
        assert_eq!(lessons(engine), 1);
        assert!(
            !around
                .seen
                .0
                .iter()
                .any(|event| matches!(event, Event::Lost(_))),
            "a delivered single loses nothing"
        );
    });
}

/// An access point's single that never reaches the air (it is
/// denied) stays, its plan's transmission unspent, until its access
/// category's MSDU lifetime of the engine's EDCA set runs out: then the
/// next end that does not deliver it drops it expired.
#[test]
fn an_access_points_single_that_never_reaches_the_air_lives_its_edca_lifetime() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        // Ten milliseconds short of its lifetime: kept, and sent again.
        around.pass(AP_LIFETIME.as_micros() - 10_000);
        around.port.set_air(BEST_EFFORT, Air::Deny);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(laid(&around).len(), 1, "kept");
        assert!(
            !around
                .seen
                .0
                .iter()
                .any(|event| matches!(event, Event::Lost(_))),
            "nothing lost before its lifetime"
        );
        assert_eq!(around.port.published().len(), 2, "sent again");
        around.pass(1_000_000);
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty());
        assert!(around.seen.0.contains(&Event::Lost(DataLoss::Expired)));
    });
}

/// A single whose RTS nobody answers has its plan's attempts and no more, though it was never sent
/// itself: it goes without the Retry bit, each time behind a wider window, and is given up (IEEE Std
/// 802.11-2024, 10.23.2.12.1).
#[test]
fn a_single_whose_rts_nobody_answers_is_given_up_at_its_plans_end() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        plans(
            engine,
            RetryPlan::new(RetryStage {
                transmissions: NonZeroU8::new(3).unwrap(),
                ..*once(SINGLE).first()
            }),
        );
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        for _ in 0..3 {
            around.port.set_air(BEST_EFFORT, Air::NoCts);
            let _ = engine.transmitted(&mut around.turn());
        }
        let published = around.port.published();
        assert_eq!(published.len(), 3);
        assert!(published.iter().all(|went| went.frames[0][1] & 0x08 == 0));
        let backoffs = published.iter().map(|went| went.backoff.get());
        assert!(backoffs.is_sorted_by(|before, after| before < after));
        assert!(laid(&around).is_empty());
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
    });
}

/// A frame that loses its slot to another queue has an attempt less each time and a wider window
/// (IEEE Std 802.11-2024, 10.23.2.12.1 and 10.23.2.2), and is given up at its plan's end. It was
/// not sent, so it goes without the Retry bit until an attempt of its own goes unanswered.
#[test]
fn a_frame_that_loses_its_slot_spends_an_attempt_unsent() {
    let run_of = |airs: [Air; 3]| {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
            let (engine, mut around) = access_point(run, &mut slot, 4);
            lists::transmissions(engine, 3);
            around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
            around.port.set_air(BEST_EFFORT, Air::Hold);
            let _ = engine.offered(&mut around.turn());
            for air in airs {
                around.port.set_air(BEST_EFFORT, air);
                let _ = engine.transmitted(&mut around.turn());
                around.port.set_air(BEST_EFFORT, Air::Hold);
            }
            assert!(laid(&around).is_empty(), "given up behind the third");
            assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
            let published = around.port.published().iter();
            published
                .map(|went| (went.backoff.get(), went.frames[0][1] & 0x08 != 0))
                .collect::<Vec<_>>()
        })
    };
    let collided = run_of([Air::Collides; 3]);
    assert_eq!(collided, [(15, false), (31, false), (63, false)]);
    let unanswered = run_of([Air::Collides, Air::NoAck, Air::Collides]);
    assert_eq!(unanswered, [(15, false), (31, false), (63, true)]);
}

/// On a channel that is never free the port takes a frame back at the end of its lifetime, by its own
/// clock a little before the engine's. The frame stays with what it had left, each publication has a
/// TU at the least, so the queue does not turn without a pause, and it leaves as expired.
#[test]
fn a_frame_on_a_channel_that_is_never_free_expires() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        around.port.set_air(BEST_EFFORT, Air::Waits);
        let _ = engine.offered(&mut around.turn());
        const TU: u64 = 1_024;
        let (began, mut rounds) = (around.micros, 0);
        while !laid(&around).is_empty() {
            rounds += 1;
            assert!(rounds < 8, "it leaves");
            assert_eq!(around.port.published().len(), rounds, "one a round");
            let units = around.port.published().last().unwrap().lifetime;
            let units = u64::from(units.time_units().get());
            assert!(units >= 1);
            around.pass(units * TU - 900);
            around.port.set_air(BEST_EFFORT, Air::TakenBack);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Waits);
        }
        assert!(rounds > 1, "the port was the sooner");
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::Expired)]);
        assert!(around.micros - began <= AP_LIFETIME.as_micros() + TU);
        let published = around.port.published();
        assert_eq!(published.len(), rounds);
        assert!(
            published
                .iter()
                .all(|went| went.frames == published[0].frames)
        );
        assert!(
            published
                .iter()
                .all(|went| went.backoff == published[0].backoff)
        );
    });
}

/// A gate that closes over an aggregate which waits for the air shuts at its settlement. Its frames
/// go again behind the opening as they were: their numbers, no Retry bit, the window where it was,
/// and every attempt still theirs.
#[test]
fn an_aggregate_taken_back_by_a_closing_gate_goes_again_as_it_was() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        around.port.set_air(BEST_EFFORT, Air::Waits);
        let _ = engine.offered(&mut around.turn());
        let _ = close_gate!(station_flowing(&mut *engine), around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut, "nothing is waited for");
        assert_eq!(laid(&around).len(), 2);
        let lost = |event: &Event| matches!(event, Event::Lost(_));
        assert!(!around.seen.0.iter().any(lost), "{:?}", around.seen.0);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        let [first, again] = around.port.published() else {
            panic!("it goes again")
        };
        assert_eq!(first.frames.len(), 2);
        assert_eq!(first.frames, again.frames);
        assert_eq!(first.backoff, again.backoff);
        // Its agreement gives two attempts, and none is spent.
        for left in [2, 0] {
            around.port.set_air(BEST_EFFORT, Air::NoAck);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Hold);
            assert_eq!(laid(&around).len(), left);
        }
    });
}

/// An end with neither a transmission nor a collision leaves the contention window where it was
/// (IEEE Std 802.11-2024, 10.23.2.2).
#[test]
fn a_denied_air_moves_no_contention_window() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        lists::transmissions(engine, 8);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        for air in [Air::NoAck, Air::Deny, Air::Deny, Air::NoAck] {
            around.port.set_air(BEST_EFFORT, air);
            let _ = engine.transmitted(&mut around.turn());
            around.port.set_air(BEST_EFFORT, Air::Hold);
        }
        let published = around.port.published().iter();
        let backoffs: Vec<_> = published.map(|went| went.backoff.get()).collect();
        assert_eq!(backoffs, [15, 31, 31, 31, 63]);
    });
}

/// A transmit agreement ends while what a BlockAck missed waits for its retry: that is withdrawn, and
/// what was never sent goes on alone (IEEE Std 802.11-2024, 11.5.3.4).
#[test]
fn what_waits_for_its_retry_goes_with_its_agreement() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 2, &mut around);
        });
        for id in 1..=2 {
            around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        // The gate closes, so that what misses waits.
        let _ = close_gate!(station_flowing(&mut *engine), around);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(
            laid(&around).len(),
            3,
            "both wait for their retry, 3 behind them"
        );
        around.seen.0.clear();
        linked(&mut *engine, |peer| {
            let _ = peer.tx_agreement_ended(WmmUserPriority::UP0, &mut around.turn());
        });
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind); 2]);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        let last = around.port.published().last().unwrap();
        assert_eq!(last.frames.len(), 1);
        assert_eq!(last.frames[0][1] & 0x08, 0, "3 goes for the first time");
        assert!(
            take_own(&mut around).is_empty(),
            "no window is left to move"
        );
    });
}

/// An access point's head whose plan shrank below the transmissions it
/// spent is withdrawn at its retry limit when it is published, not left
/// at the head until its lifetime: a plan of three, two transmissions
/// unanswered, then a plan of one.
#[test]
fn an_access_points_head_whose_plan_shrank_is_withdrawn_at_its_retry_limit() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let rate = SINGLE;
        plans(
            engine,
            RetryPlan::new(RetryStage {
                rate,
                transmissions: NonZeroU8::new(3).unwrap(),
            }),
        );
        around.port.set_air(BEST_EFFORT, Air::Hold);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        // The first transmission goes unanswered: kept and sent again.
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(around.port.published().len(), 2);
        // The gate closes while the second is on the air; its miss is kept.
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut, "the gate's closing ended");
        assert_eq!(laid(&around).len(), 1, "kept after two");
        // The plan is one transmission now; the gate opens.
        plans(engine, once(rate));
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        assert_eq!(around.port.published().len(), 2, "nothing went again");
        assert!(laid(&around).is_empty());
        assert!(around.seen.0.contains(&Event::Lost(DataLoss::RetryLimit)));
    });
}

/// An access point's unanswered single goes again at the next stage of its
/// plan: its single transmissions pick the stage, one a publication.
#[test]
fn an_access_points_second_transmission_takes_its_plan_s_second_stage() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let fast = SINGLE;
        let slow = PhyRate::Legacy(LegacyRate::Ofdm6M);
        plans(
            engine,
            once(fast)
                .then(RetryStage {
                    rate: slow,
                    transmissions: NonZeroU8::MIN,
                })
                .ok()
                .unwrap(),
        );
        around.port.set_air(BEST_EFFORT, Air::Hold);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        let rates: Vec<PhyRate> = around
            .port
            .published()
            .iter()
            .map(|publication| publication.rate)
            .collect();
        assert_eq!(rates, [fast, slow]);
        // The second stage spent the plan: its miss drops the frame.
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty());
        assert!(around.seen.0.contains(&Event::Lost(DataLoss::RetryLimit)));
    });
}

/// An attempt in which the frame was not on the air, its RTS without an answer or its slot another
/// queue's, says nothing of its rate: the next one goes at the same stage. It counts against the
/// plan all the same (IEEE Std 802.11-2024, 10.23.2.12.1).
#[test]
fn an_attempt_off_the_air_counts_and_keeps_the_stage() {
    let (fast, slow) = (SINGLE, PhyRate::Legacy(LegacyRate::Ofdm6M));
    for (airs, rates) in [
        ([Air::NoCts, Air::NoAck, Air::NoAck], [fast, fast, slow]),
        ([Air::NoAck, Air::Collides, Air::NoAck], [fast, slow, slow]),
        ([Air::Collides, Air::NoCts, Air::Collides], [fast; 3]),
    ] {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
            let (engine, mut around) = access_point(run, &mut slot, 4);
            let second = RetryStage {
                rate: slow,
                transmissions: NonZeroU8::new(2).unwrap(),
            };
            plans(engine, once(fast).then(second).ok().unwrap());
            around.port.set_air(BEST_EFFORT, Air::Hold);
            around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
            let _ = engine.offered(&mut around.turn());
            for air in airs {
                around.port.set_air(BEST_EFFORT, air);
                let _ = engine.transmitted(&mut around.turn());
                around.port.set_air(BEST_EFFORT, Air::Hold);
            }
            let went = around.port.published().iter().map(|went| went.rate);
            assert_eq!(went.collect::<Vec<_>>(), rates, "{airs:?}");
            assert_eq!(around.seen.0, [Event::Lost(DataLoss::RetryLimit)]);
        });
    }
}

/// An access point's head that outlived its MSDU lifetime while nothing
/// was published is withdrawn expired at the next publication, without
/// going again.
#[test]
fn an_access_points_expired_head_is_withdrawn_at_its_publication() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let rate = SINGLE;
        plans(
            engine,
            RetryPlan::new(RetryStage {
                rate,
                transmissions: NonZeroU8::new(3).unwrap(),
            }),
        );
        around.port.set_air(BEST_EFFORT, Air::Hold);
        around.net.offer(7, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        // The gate closes while it is on the air; its miss is kept.
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut, "the gate's closing ended");
        assert_eq!(laid(&around).len(), 1, "kept");
        assert!(
            !around
                .seen
                .0
                .iter()
                .any(|event| matches!(event, Event::Lost(_)))
        );
        // Its lifetime runs out while the gate is shut; the gate opens.
        around.pass(AP_LIFETIME.as_micros());
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        assert_eq!(around.port.published().len(), 1, "nothing went again");
        assert!(laid(&around).is_empty());
        let lost: Vec<&Event> = around
            .seen
            .0
            .iter()
            .filter(|event| matches!(event, Event::Lost(_)))
            .collect();
        assert_eq!(lost, [&Event::Lost(DataLoss::Expired)]);
    });
}

/// An access point's client's named TID is told its number once its single
/// on the air ended, and its next data MPDU carries it.
#[test]
fn an_access_points_named_tid_is_told_its_number_once_its_single_ended() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let client = Client::new(1).unwrap();
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut peer) = data.client(client) else {
                panic!("the client is linked");
            };
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        }
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert!(
            engine.parts.0.number_of(client).is_none(),
            "its single is on the air"
        );
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(
            engine.parts.0.number_of(client),
            Some((WmmUserPriority::UP0, SequenceNumber::new(1).unwrap()))
        );
        assert_eq!(around.net.offered().len(), 1, "2 waits for the name's end");
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut peer) = data.client(client) else {
                panic!("the client is linked");
            };
            let NamePlace::Named(named) = peer.naming() else {
                panic!("its number was told");
            };
            let _ = named.release(&mut around.turn());
        }
        let front = mpdu_of(&around, 2).unwrap();
        let control = oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([
            front[22], front[23],
        ]);
        assert_eq!(SequenceNumber::from_sequence_control(control).get(), 1);
        // The other client's TID is told at once, under its own peer: 2, on
        // the air, is not its frame.
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut peer) = data.client(Client::new(0).unwrap()) else {
                panic!("the client is linked");
            };
            let NamePlace::Unnamed(unnamed) = peer.naming() else {
                panic!("no TID is named");
            };
            let _ = unnamed.name(WmmUserPriority::UP0, &mut around.turn());
        }
        assert_eq!(around.port.chains_on(BEST_EFFORT), 1);
        let named = engine.parts.0.number_of(Client::new(0).unwrap());
        assert_eq!(named, Some((WmmUserPriority::UP0, SequenceNumber::ZERO)));
    });
}

#[test]
fn an_access_points_queue_carries_one_single_and_lays_the_next_beside_it() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_B);
        around.net.offer(3, WmmUserPriority::UP6, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        // Voice and best effort each carry one on the air (voice is served
        // first); the second best effort is laid beside its single.
        assert_eq!(around.net.home(), [3, 1, 2]);
        assert_eq!(around.net.offered().len(), 0);
        assert_eq!(around.port.published().len(), 2);
        assert!(mpdu_of(&around, 2).is_some(), "2 was laid beside the air");
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        // 2 goes on the freed queue in the settlement's turn.
        assert_eq!(around.port.published().len(), 3, "{}", shown(&around));
        assert!(around.seen.0.contains(&Event::Lost(DataLoss::RetryLimit)));
    });
}

/// An access point with a budget of two and three MSDUs waiting, each on
/// a free queue of its own, sends two in one turn and asks another round;
/// the round sends the third.
#[test]
fn an_access_point_sends_its_budget_in_a_turn_and_asks_a_round_for_the_rest() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 2);
        for (id, category) in [
            WmmAccessCategory::Voice,
            WmmAccessCategory::Video,
            BEST_EFFORT,
        ]
        .into_iter()
        .enumerate()
        {
            around.port.set_air(category, Air::Hold);
            let up = match category {
                WmmAccessCategory::Voice => WmmUserPriority::UP6,
                WmmAccessCategory::Video => WmmUserPriority::UP4,
                _ => WmmUserPriority::UP0,
            };
            around
                .net
                .offer(u32::try_from(id).unwrap() + 1, up, CLIENT_B);
        }
        assert_eq!(
            engine.offered(&mut around.turn()),
            Rest::Round,
            "one waits on a free queue"
        );
        assert_eq!(around.net.offered().len(), 1, "two went, its budget");
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.net.offered().len(), 0, "the round sent the third");
        assert!(mpdu_of(&around, 3).is_some(), "on its own queue");
    });
}

#[test]
fn an_access_point_refuses_an_msdu_for_a_station_it_has_no_link_with() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.home(), [1]);
        assert_eq!(around.net.refused, [1], "the network has no link for it");
        assert!(around.seen.0.is_empty());
    });
}

/// An EAPOL frame of the network's is laid for no client, and
/// its reason says so; what comes with it goes on.
#[test]
fn an_access_point_forwards_no_eapol() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for (id, client) in [(1, CLIENT_A), (2, CLIENT_B)] {
            around
                .net
                .offer_of(id, WmmUserPriority::UP0, client, EtherType::EAPOL);
        }
        around.net.offer(3, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(
            around.seen.0,
            [Event::Refused(IntakeRefusal::ForwardedEapol); 2]
        );
        assert_eq!(around.port.rooms_out().get(), 0, "each buffer came back");
        assert_eq!(laid(&around), [3]);
    });
}

/// A client's link is made held, as a protected network's is before its keys:
/// its data waits for the word, and goes with it.
#[test]
fn a_client_linked_held_keeps_its_data_until_released() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let peer = Client::new(0).unwrap();
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(linked) = data.client(peer) else {
                panic!("the client is linked");
            };
            let _ = linked.unlink(&mut around.turn());
            let PeerPlace::Free(free) = data.client(peer) else {
                panic!("the client is free");
            };
            let _ = free.link(client_link(CLIENT_A), Carrying::Held, &mut around.turn());
        }
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert!(around.port.published().is_empty());
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = data.client(peer) else {
                panic!("the client is linked");
            };
            let _ = linked.release(&mut around.turn());
        }
        assert_eq!(around.port.published().len(), 1);
    });
}

/// An access point's halt with a single on the air: the stop answers at
/// once, the queued MSDU goes up, the single is reported lost with its
/// fate unknown once and its body comes up inside the radio's stop; the
/// places rest and the data flows again.
#[test]
fn an_access_points_halt_reports_its_single_unknown_once_at_the_radio_s_stop() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around, mut right) = access_point_with_radio(run, &mut slot, 4);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        around.net.offer(2, WmmUserPriority::UP0, CLIENT_A);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = engine.offered(&mut around.turn());
        let _ = stop_data!(engine, &mut around.turn());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
        assert_eq!(around.net.home(), [1, 2], "both were laid");
        assert!(mpdu_of(&around, 1).is_some(), "1 is on the air");
        assert_eq!(
            around.seen.0,
            [Event::Lost(DataLoss::LeftBehind)],
            "2, laid beside it, is left behind"
        );
        let seen = &mut around.seen;
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, seen);
            },
        );
        around.live = Some(live);
        assert_eq!(
            around.seen.0[1..],
            [Event::Lost(DataLoss::Indeterminate)],
            "the radio's stop ended 1: lost unknown once"
        );
        assert!(laid(&around).is_empty());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        let EngineData::Rested(data) = engine.data() else {
            panic!("the data is stopped");
        };
        let _ = data.flows(around.live());
        assert!(matches!(engine.data(), EngineData::Flowing(_)));
    });
}

/// A single whose queue does not let it go at its settlement: the port
/// raises its indication and gives nothing, the chain stays on its queue,
/// nothing is learned or lost, and the data's stop leaves it to the radio's
/// stop.
#[test]
fn a_single_the_queue_does_not_let_go_stays_on_its_queue_and_the_port_raises_its_indication() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        around
            .port
            .fault(oer_protocols_ieee80211_testing_model::Fault::DetachStuck);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.home(), [1], "its memory came home once laid");
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(around.port.chains_on(BEST_EFFORT), 1, "the chain stays");
        assert_eq!(lessons(engine), 0, "nothing is learned");
        assert!(around.seen.0.is_empty(), "nothing is lost");
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        assert_eq!(
            oer_protocols_ieee80211_contracts_lower_mac::PortWake::poll_facts(
                &mut around.port,
                &mut cx,
                Instant::from_micros(0)
            )
            .needs_stop,
            oer_protocols_ieee80211_contracts_lower_mac::Signal::Raised,
            "the port raised its indication"
        );
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(around.port.chains_on(BEST_EFFORT), 1, "the radio's stop's");
    });
}

/// The host size of the engine's room for an access point's clients: a figure for the
/// report, not a gate.
#[test]
fn the_access_points_engine_size_at_two_and_fifteen_clients() {
    let two = core::mem::size_of::<RoomOf<ApEngine<'static, 'static, 2, 3, 32>>>();
    let fifteen = core::mem::size_of::<RoomOf<ApEngine<'static, 'static, 15, 16, 32>>>();
    let station = core::mem::size_of::<RoomOf<StationEngine<'static, 'static, 32>>>();
    std::println!(
        "engine size: access point at 2 clients {two}, at 15 {fifteen}; station {station}"
    );
    assert!(two < fifteen);
}

/// The host sizes of the values built into a variant, for the audit of
/// copies and frames: the link at an association. The places
/// are written once, where the engine lives; their sizes are a figure for
/// the report.
#[test]
fn the_sizes_of_the_values_built_into_a_variant() {
    use core::mem::size_of;
    type Station = super::Part<
        'static,
        'static,
        ModelPort<'static, StationModel, MODEL_PLACES, Frame, TxList<1>>,
        StationRole,
        Fixed,
        1,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        MODEL_PLACES,
        MODEL_WINDOW,
    >;
    type Ap = super::Part<
        'static,
        'static,
        ModelPort<'static, AccessPointModel<2>, MODEL_PLACES, Frame, TxList<2>>,
        AccessPointRole,
        Fixed,
        2,
        MODEL_GROUPS,
        MODEL_AGREEMENTS,
        MODEL_PLACES,
        MODEL_WINDOW,
    >;
    std::println!(
        "copies: StationLink {}, NewLink {}; places: \
         DataPlane {}, station {}, access point {}, a BSS's facts {}",
        size_of::<StationLink<ModelCaps>>(),
        size_of::<NewLink>(),
        size_of::<DataPlane<'static, ModelCaps, Kept<Fixed>, StationRole, 1>>(),
        size_of::<Station>(),
        size_of::<Ap>(),
        size_of::<super::BssFacts<ModelCaps>>(),
    );
    assert!(
        size_of::<DataPlane<'static, ModelCaps, Kept<Fixed>, StationRole, 1>>()
            <= size_of::<Station>()
    );
}

/// The lifetime: the search leaves it out (its paths last microseconds, the
/// lifetime an hour), so these cases hold it. A station whose members live
/// a millisecond and may miss three aggregates, under an agreement of
/// four, its three MSDUs offered while its link was held and released
/// together: they go as one aggregate. A miss of one frame is its end
/// whatever its age (it went as one MPDU by its retry plan), so the cases
/// keep two frames to retry.
fn aggregating<'e, 'id>(
    run: Running<'id, StationModel>,
    slot: &'e mut Ground<RoomOf<StationEngine<'e, 'id, 8>>>,
    before: impl FnOnce(&mut Around<'id, StationModel>),
) -> (&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>) {
    let (engine, mut around) = station(run, slot, 4, 3, Duration::from_millis(1));
    linked(engine, |peer| {
        agree(peer, WmmUserPriority::UP0, 4, &mut around);
        let _ = peer.hold(&mut around.turn());
    });
    around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
    around.net.offer(2, WmmUserPriority::UP0, DESTINATION);
    around.net.offer(3, WmmUserPriority::UP0, DESTINATION);
    let _ = engine.offered(&mut around.turn());
    before(&mut around);
    linked(engine, |peer| {
        let _ = peer.release(&mut around.turn());
    });
    assert_eq!(around.port.published().len(), 1);
    assert_eq!(around.port.published()[0].frames.len(), 3);
    (engine, around)
}

/// The BlockAck acknowledges the first frame only.
fn first_only<L: Queues>(around: &mut Around<'_, L>) {
    around.port.set_air(BEST_EFFORT, Air::Ack);
    around
        .port
        .acknowledge(FrameSet::prefix(ChainLength::constant::<1>()));
}

fn expired(around: &Around<'_, StationModel>) -> usize {
    around
        .seen
        .0
        .iter()
        .filter(|event| **event == Event::Lost(DataLoss::Expired))
        .count()
}

#[test]
fn a_member_missed_within_its_lifetime_is_kept_and_one_missed_after_it_is_dropped_expired() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = aggregating(run, &mut slot, |_| {});
        // Within their lifetime: the missed members are kept and go again.
        first_only(&mut around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(laid(&around), [2, 3], "{}", shown(&around));
        assert_eq!(around.port.published().len(), 2);
        // Missed again after their lifetime: dropped, expired.
        around.pass(2_000);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert!(laid(&around).is_empty(), "{}", shown(&around));
        assert_eq!(expired(&around), 2, "{}", shown(&around));
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(0, 3))]
        );
        assert_eq!(around.port.published().len(), 2);
    });
}

/// A queued MSDU's lifetime starts when it is laid, not when the network
/// offered it: the time it waited in its queue is not counted.
#[test]
fn a_member_that_waited_in_its_queue_past_its_lifetime_still_has_its_lifetime_once_laid() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        // The three waited in their queue, held, longer than they live.
        let (engine, mut around) = aggregating(run, &mut slot, |around| around.pass(5_000));
        first_only(&mut around);
        let _ = engine.transmitted(&mut around.turn());
        // The missed ones are kept for their retry, not dropped expired.
        assert_eq!(laid(&around), [2, 3], "{}", shown(&around));
        assert_eq!(expired(&around), 0);
        assert_eq!(around.port.published().len(), 2);
    });
}

/// A kept member that outlives its lifetime while the gate closes and stays
/// closed is not dropped then: nothing reads its lifetime while nothing
/// is published. When the gate opens, the publication finds it expired at
/// the head and withdraws it without sending it once more.
#[test]
fn a_kept_member_that_ages_while_the_gate_closes_is_withdrawn_expired_when_it_opens() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = aggregating(run, &mut slot, |_| {});
        // The gate's closing is asked while the aggregate is on the air.
        let _ = close_gate!(station_flowing(&mut *engine), around);
        first_only(&mut around);
        // Its end settles; the closing's poll ends with the air quiet.
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut, "the gate's closing ended");
        assert_eq!(laid(&around), [2, 3], "{}", shown(&around));
        around.pass(5_000);
        let _ = engine.round(&mut around.turn());
        assert_eq!(laid(&around), [2, 3], "{}", shown(&around));
        let _ = open_gate!(station_flowing(&mut *engine), around);
        assert_eq!(take_own(&mut around).len(), 1);
        assert_eq!(around.port.published().len(), 1, "nothing went again");
        assert!(laid(&around).is_empty(), "{}", shown(&around));
        assert_eq!(expired(&around), 2);
    });
}

/// A single that ends while the gate closes is pulled in the transmit
/// section: its queue is back before the closing's barrier, which then
/// ends. The port is told of the opening and of the closing's begin.
#[test]
fn a_single_that_ends_while_the_gate_closes_gives_its_queue_back() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        let opened =
            |around: &Around<'_, AccessPointModel<2>>| around.port.state().parts.has(Part::Gate);
        assert!(opened(&around), "the port was told of the opening");
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        assert_eq!(around.port.counts().closings, 1, "and of the closing");
        // The single ends while the gate closes: its end is pulled in the
        // transmit section, before the barrier.
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        assert_eq!(lessons(engine), 1);
        assert_eq!(engine.gate.is(), GateIs::Shut, "the gate's closing ended");
        assert!(!opened(&around));
        assert_eq!(
            around.port.air(TxContender::Category(BEST_EFFORT)),
            HardwareIs::Free,
            "the single's queue is free"
        );
        let _ = stop_data!(engine, &mut around.turn());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
    });
}

/// Two rests together: a round when either section owes one.
#[test]
fn of_two_rests_a_round_is_kept() {
    let (event, round) = (Rest::Event, Rest::Round);
    assert_eq!(event.and(event), event);
    for either in [event.and(round), round.and(event), round.and(round)] {
        assert_eq!(either, round);
    }
}

/// The longest MPDU that the capabilities of these tests name.
const LONGEST: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets =
    oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2_304>();

/// [`super::engine_refusal`], the largest window by its number.
fn engine_refusal(
    staging: usize,
    window: usize,
    most: u16,
    lent: usize,
    frames: usize,
) -> Option<&'static str> {
    let most = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(most);
    let subframes = ChainLength::constant::<1>();
    super::engine_refusal(
        (staging, staging),
        window,
        most,
        subframes,
        (lent, own_blocks::<StationRole>()),
        (frames, 2_304, LONGEST),
    )
}

#[test]
fn an_engines_window_is_refused_exactly_at_its_bounds() {
    let staging = "a port stages into at most the contract's PLACES";
    let capability = "the receive window is 1 to the capabilities' rx_block_ack_max_window";
    let below = "the receive window is below the port's staging places: WINDOW < STAGING";
    let refusal = |staging, window, max_window| engine_refusal(staging, window, max_window, 1, 2);
    assert_eq!(refusal(PLACES, 16, 64), None);
    assert_eq!(refusal(PLACES + 1, 16, 64), Some(staging));
    assert_eq!(refusal(17, 16, 64), None);
    assert_eq!(refusal(16, 16, 64), Some(below));
    assert_eq!(refusal(2, 1, 1), None);
    assert_eq!(refusal(8, 0, 64), Some(capability));
    assert_eq!(refusal(64, 33, 32), Some(capability));
    assert_eq!(refusal(64, 32, 32), None);
    // A port that runs no agreement.
    assert_eq!(refusal(64, 1, 0), Some(capability));
}

/// The tables of units have a row for each of the port's places: with one fewer two units would
/// have one row, with one more a row would be nobody's.
#[test]
fn an_engine_has_as_many_rows_as_its_port_has_places() {
    let window = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(64);
    let of = |rows| {
        super::engine_refusal(
            (21, rows),
            16,
            window,
            ChainLength::constant::<1>(),
            (1, 1),
            (2, 2_304, LONGEST),
        )
    };
    let rows =
        "the engine has a row for each of the port's staging places: its STAGING is the port's";
    assert_eq!([20, 21, 22].map(of), [Some(rows), None, Some(rows)]);
}

/// A port that says that it sends no subframe has nothing to publish.
#[test]
fn a_port_of_no_subframe_is_refused() {
    let window = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(64);
    let buffers = (2, 2_304, LONGEST);
    let of =
        |subframes| super::engine_refusal((PLACES, PLACES), 16, window, subframes, (1, 1), buffers);
    let refused = Some("a port's A-MPDU has one subframe at least");
    assert_eq!(of(ChainLength::ZERO), refused);
    assert_eq!(of(ChainLength::constant::<1>()), None);
}

#[test]
fn an_engines_buffers_out_are_refused_exactly_at_their_bounds() {
    let refused = Some(
        "the buffers out at once are 1 to the port's FRAMES less one an interface, the engine's own",
    );
    let of = |lent, frames| engine_refusal(PLACES, 16, 64, lent, frames);
    assert_eq!(
        [of(0, 8), of(1, 8), of(7, 8), of(8, 8)],
        [refused, None, None, refused]
    );
    // Of two interfaces.
    let window = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(64);
    let one = ChainLength::constant::<1>();
    let buffers = (8, 2_304, LONGEST);
    let of = |lent| super::engine_refusal((PLACES, PLACES), 16, window, one, (lent, 2), buffers);
    assert_eq!([of(6), of(7)], [None, refused]);
}

/// A role compares its longest frame with what the capabilities name, so a buffer holds as much.
#[test]
fn an_engines_buffers_hold_what_its_ports_capabilities_name() {
    let window = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(64);
    let one = ChainLength::constant::<1>();
    let of = |bytes| {
        let buffers = (2, bytes, LONGEST);
        super::engine_refusal((PLACES, PLACES), 16, window, one, (1, 1), buffers)
    };
    let refused =
        Some("a port's transmit buffer holds the longest MPDU that its capabilities name");
    assert_eq!([2_303, 2_304, 2_305].map(of), [refused, None, None]);
}

/// With every client held a turn grants nothing, whatever waits, and owes no round.
#[test]
fn an_access_points_turn_over_held_clients_grants_nothing_and_ends() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 16>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for peer in [0, 1] {
            let mut flowing = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut linked) = flowing.client(Client::new(peer).unwrap()) else {
                panic!("the client is linked");
            };
            let _ = linked.hold(&mut around.turn());
        }
        around.net.pace = Pace::Later;
        let mut tag = 0;
        for client in [CLIENT_A, CLIENT_B] {
            for tid in WmmUserPriority::ALL {
                tag += 1;
                around.net.offer(tag, tid, client);
            }
        }
        assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.held.len(), 0, "nothing is granted");
        assert_eq!(around.net.offered().len(), 16);
    });
}
