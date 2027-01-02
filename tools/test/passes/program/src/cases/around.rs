//! What lies on both sides of the engine in every case, whichever port it is over: the clients and
//! their frames, the network, and a controller that hears nothing.
//!
//! Each program of the passes includes this file, and says in its parent module what its port lends:
//! `Room` and `Lent`, the `MSDU` of its buffers, and how many `CLIENTS` and `PEERS` its engine has places for.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::num::NonZeroU16;
use core::task::Context;

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, BackoffSource, RxMetadata, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{Peer, Told};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, CopiesFrames, First, Gives, GivesPlaces, Grant, GrantWay, LendsUnit, More,
    OnItsOwnHart, Receives, Room, Sends, TakesGrant,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use super::{CLIENTS, MSDU, PEERS, PortLent, PortRoom};

pub(crate) const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// Somebody behind the access point's network.
pub(crate) const BEHIND: [u8; 6] = [2, 0, 0, 0, 0, 2];
/// LLC/SNAP and the EtherType of every frame here.
pub(crate) const TYPE: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0xb5];
pub(crate) const PAYLOAD: usize = 1400;
/// The frames of an aggregate.
pub(crate) const TOGETHER: u16 = 32;
/// So long that the model takes all of them in an aggregate; what a payload's octets cost is the network's.
pub(crate) const SHORT: usize = 100;

pub(crate) const fn client_address(client: u8) -> [u8; 6] {
    [2, 0, 0, 0, 1, client]
}

pub(crate) fn address(octets: [u8; 6]) -> IndividualAddress {
    match IndividualAddress::new(Eui48::new(octets)) {
        Some(address) => address,
        None => panic!("an individual address"),
    }
}

/// A frame of `client`'s to `to`, numbered `sequence`.
pub(crate) fn from_client(client: u8, to: [u8; 6], sequence: u16, payload: usize) -> Vec<u8> {
    let mut frame = Vec::with_capacity(34 + payload);
    // QoS Data to the distribution system.
    frame.extend([0x88, 0x01, 0, 0]);
    for address in [OWN, client_address(client), to] {
        frame.extend(address);
    }
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0, 0]);
    frame.extend(TYPE);
    frame.resize(34 + payload, 5);
    frame
}

/// The first client's request for an agreement of TID 0 from the number 1 on.
pub(crate) fn addba_of_first() -> Vec<u8> {
    let mut frame = Vec::from([0xd0, 0x00, 0, 0]);
    for address in [OWN, client_address(0), OWN] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    let Some(first) = SequenceNumber::new(1) else {
        panic!("a sequence number");
    };
    frame.extend(encode_addba_request(
        DialogToken::new(5),
        Tid::constant::<0>(),
        BlockAckWindow::constant::<32>(),
        BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
        first,
    ));
    frame
}

/// What the network does with a frame it hears.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Does {
    Reads,
    /// It goes to the client it is for.
    Relays,
    /// The unit stays here until the case lets the oldest go.
    Keeps,
}

/// Whether the network takes what comes.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Takes {
    Now,
    /// It is behind, and has no room.
    Nothing,
    /// It has room again and says so, once.
    Again,
}

/// The network behind the access point.
pub(crate) struct Network {
    pub(crate) does: Does,
    /// The engine's name of each client.
    pub(crate) peers: [Option<Peer<PEERS>>; CLIENTS],
    /// For whom something waits that the engine was not told of yet.
    pub(crate) raised: QueueSet<PEERS>,
    /// Frames of its own wait for the second client, of so many octets.
    pub(crate) own: u16,
    pub(crate) octets: usize,
    /// Those that it forwards, in their order.
    pub(crate) held: VecDeque<(Peer<PEERS>, LentData<PortLent, PEERS>)>,
    pub(crate) answers: VecDeque<Answer<PortRoom, PEERS, MSDU>>,
    pub(crate) heard: u32,
    pub(crate) takes: Takes,
    /// The units that it keeps.
    pub(crate) kept: VecDeque<LentData<PortLent, PEERS>>,
}

impl Network {
    pub(crate) fn new(does: Does, octets: usize) -> Self {
        Self {
            does,
            peers: [None; CLIENTS],
            raised: QueueSet::EMPTY,
            own: 0,
            octets,
            held: VecDeque::new(),
            answers: VecDeque::new(),
            heard: 0,
            takes: Takes::Now,
            kept: VecDeque::new(),
        }
    }

    pub(crate) fn raises(&mut self, client: usize) -> Peer<PEERS> {
        let Some(Some(peer)) = self.peers.get(client).copied() else {
            panic!("the client is linked");
        };
        self.raised.insert(QueueId::new(peer, WmmUserPriority::UP0));
        peer
    }
}

impl Receives<PortLent, PEERS> for Network {
    fn round_begins(&mut self) {
        if self.takes == Takes::Again {
            self.takes = Takes::Now;
        }
    }
    type Cell<'n>
        = &'n mut Self
    where
        Self: 'n;
    type Places<'n>
        = Copies<'n>
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        match self.takes {
            Takes::Now | Takes::Again => Room::Some,
            Takes::Nothing => Room::NoneYet,
        }
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<&mut Self, Copies<'_>> {
        match (self.takes, first) {
            (Takes::Now | Takes::Again, First::Cell) => Gives::Cell(self),
            (_, First::Cell | First::Places) => match self.places(peer, most) {
                GivesPlaces::Places(places) => Gives::Places(places),
                GivesPlaces::NoneYet => Gives::NoneYet,
            },
        }
    }
    fn places(&mut self, _: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Copies<'_>> {
        match self.takes {
            Takes::Now | Takes::Again => GivesPlaces::Places(Copies(self, most.get().min(4))),
            Takes::Nothing => GivesPlaces::NoneYet,
        }
    }
}

impl LendsUnit<PortLent, PEERS> for &mut Network {
    fn lend(self, data: LentData<PortLent, PEERS>) {
        self.heard += 1;
        if self.does == Does::Keeps {
            self.kept.push_back(data);
        } else if self.does == Does::Relays {
            let Some(destination) = data.msdus().next().map(|msdu| msdu.destination) else {
                panic!("one MSDU a unit");
            };
            let client = destination.octets()[5];
            let peer = self.raises(usize::from(client));
            self.held.push_back((peer, data));
        }
    }
}

/// So many places of the network's. Its copy into one is the bridge's, which is not here.
pub(crate) struct Copies<'n>(&'n mut Network, u16);

impl CopiesFrames for Copies<'_> {
    fn count(&self) -> u16 {
        self.1
    }
    fn copy(&mut self, _: MsduParts<'_>) {
        self.0.heard += 1;
    }
}

impl Sends<PortRoom, PEERS, MSDU> for Network {
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, _: Duration) {
        let client = usize::from(station.octets()[5]);
        if let Some(place) = self.peers.get_mut(client) {
            *place = Some(peer);
        }
    }
    fn left(&mut self, _: Peer<PEERS>) {}
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        for queue in core::mem::replace(&mut self.raised, QueueSet::EMPTY).each() {
            into.insert(queue);
        }
    }
    type Way<'n>
        = &'n mut Self
    where
        Self: 'n;

    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        GrantWay::Free(self)
    }
    fn answer(&mut self) -> Option<Answer<PortRoom, PEERS, MSDU>> {
        self.answers.pop_front()
    }
}

impl TakesGrant<PortRoom, PEERS, MSDU> for &mut Network {
    fn grant(self, mut grant: Grant<PortRoom, PEERS, MSDU>) {
        let of = grant.peer();
        let mine = self.held.iter().position(|(peer, _)| *peer == of);
        let answer = match mine.and_then(|at| self.held.remove(at)) {
            Some((_, data)) => {
                let Some(msdu) = data.msdus().next() else {
                    panic!("one MSDU a unit");
                };
                let Ok(length) = Length::new(msdu.payload.len()) else {
                    panic!("the payload fits");
                };
                let frame = grant.frame();
                frame[..6].copy_from_slice(&msdu.destination.octets());
                frame[6..12].copy_from_slice(&OWN);
                frame[12..14].copy_from_slice(&msdu.ether_type.octets());
                frame[14..14 + msdu.payload.len()].copy_from_slice(msdu.payload);
                let more = self.held.iter().any(|(peer, _)| *peer == of);
                grant.written(length, if more { More::of(1) } else { More::NONE })
            }
            None if self.own != 0 => {
                self.own -= 1;
                let frame = grant.frame();
                frame[..6].copy_from_slice(&client_address(1));
                frame[6..12].copy_from_slice(&BEHIND);
                frame[12..14].copy_from_slice(&TYPE[6..]);
                frame[14..14 + self.octets].fill(7);
                let Ok(length) = Length::new(self.octets) else {
                    panic!("the payload fits");
                };
                // As many as wait, as the product's network says it.
                grant.written(length, More::of(u8::try_from(self.own).unwrap_or(u8::MAX)))
            }
            None => grant.unused(),
        };
        self.answers.push_back(answer);
    }
}

impl NetworkWake for Network {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        NetworkReady {
            sends: if self.raised.is_empty() && self.answers.is_empty() {
                Signal::Quiet
            } else {
                Signal::Raised
            },
            receives: if self.takes == Takes::Again {
                Signal::Raised
            } else {
                Signal::Quiet
            },
        }
    }
}

pub(crate) struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

pub(crate) type Desk = UnitDesk<(), 1>;

/// A controller that hears nothing here.
pub(crate) struct Controller(pub(crate) Desk);

impl<'id, L: AsRef<[u8]>, M: RxMetadata> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.0
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.0
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        self.0.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.0.back(stranger.read());
    }
}
