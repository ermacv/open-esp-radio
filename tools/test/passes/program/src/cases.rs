//! The cases: an access point's engine with so many clients linked, a network that is played by
//! hand, and frames of the model's air.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::cell::Cell;
use core::convert::Infallible;
use core::future::{Future, pending};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Waker};

use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow,
    InterfaceProtection, LinkMetric, PhyRate, PortPools, RadioPort, ReceiveRule as Rule,
    RegulatedChannel, RxMeta, RxMetadata, Signal, StartPoll, SupportedChannel, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, Client, CopyPermit, EngineData, EngineOfAccessPoint, FragmentContext,
    InterfacePolicy, LendPermit, NamePlace, Part, Peer, PeerPlace, ReceivePolicy, ReceiveRule,
    Rest, Room, Told, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, Grant, More, OnItsOwnHart, Receives, Sends,
};
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Air, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_TX_BYTES, ModelCaps, ModelLent,
    ModelPort, ModelRoom,
};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, MsduParts, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::power::Dbm;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::{Mint, branded};

use crate::network;

/// The product's access point's.
const CLIENTS: usize = 15;
const PEERS: usize = CLIENTS + 1;
const LENT: usize = 32;
/// A whole aggregate lies in the port at once.
const PLACES: usize = 40;
const WINDOW: usize = PLACES - 1;
/// An aggregate's frames and the engine's own.
const BUFFERS: usize = 48;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
/// An HT rate that aggregates go at.
const HT: HtRate = {
    let Some(mcs) = HtMcs::new(6) else {
        panic!("MCS 6");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    }
};
/// The frames before the count begins, and those that are counted.
pub(crate) const WARM: u16 = 8;
pub(crate) const COUNTED: u16 = 16;

type Model<'id> = ModelPort<'id, AccessPointModel<CLIENTS>, PLACES, Frame, TxList<PEERS>, BUFFERS>;
type Engine<'r, 'id> = EngineOfAccessPoint<
    'r,
    'id,
    Model<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    LENT,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    BUFFERS,
    PLACES,
    WINDOW,
>;
type OfAccessPoint<'r, 'id> =
    Part<'r, 'id, Model<'id>, AccessPoint, OneRate, CLIENTS, 0, MODEL_AGREEMENTS, PLACES, WINDOW>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// Somebody behind the access point's network.
const BEHIND: [u8; 6] = [2, 0, 0, 0, 0, 2];
/// LLC/SNAP and the EtherType of every frame here.
const TYPE: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0xb5];
const PAYLOAD: usize = 1400;
/// The frames of an aggregate.
const TOGETHER: u16 = 32;
/// So long that the model takes all of them in an aggregate; what a payload's octets cost is the network's.
const SHORT: usize = 100;

const fn client_address(client: u8) -> [u8; 6] {
    [2, 0, 0, 0, 1, client]
}

fn address(octets: [u8; 6]) -> IndividualAddress {
    match IndividualAddress::new(Eui48::new(octets)) {
        Some(address) => address,
        None => panic!("an individual address"),
    }
}

/// What the network does with a frame it hears.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Does {
    Reads,
    /// It goes to the client it is for.
    Relays,
}

/// The network behind the access point.
struct Network {
    does: Does,
    /// The engine's name of each client.
    peers: [Option<Peer<PEERS>>; CLIENTS],
    /// For whom something waits that the engine was not told of yet.
    raised: QueueSet<PEERS>,
    /// Frames of its own wait for the second client, of so many octets.
    own: u16,
    octets: usize,
    /// Those that it forwards, in their order.
    held: VecDeque<(Peer<PEERS>, LentData<ModelLent, PEERS>)>,
    answers: VecDeque<Answer<ModelRoom, PEERS, MSDU>>,
    heard: u32,
}

impl Network {
    fn raises(&mut self, client: usize) -> Peer<PEERS> {
        let Some(Some(peer)) = self.peers.get(client).copied() else {
            panic!("the client is linked");
        };
        self.raised.insert(QueueId::new(peer, WmmUserPriority::UP0));
        peer
    }
}

impl Receives<ModelLent, PEERS> for Network {
    fn round_begins(&mut self) {}
    fn room(&self, _: Peer<PEERS>) -> Room {
        Room::new(TOGETHER as u8, 4)
    }
    fn lent(&mut self, _: LendPermit, data: LentData<ModelLent, PEERS>) {
        self.heard += 1;
        if self.does == Does::Relays {
            let Some(destination) = data.msdus().next().map(|msdu| msdu.destination) else {
                panic!("one MSDU a unit");
            };
            let client = destination.octets()[5];
            let peer = self.raises(usize::from(client));
            self.held.push_back((peer, data));
        }
    }
    fn copied(&mut self, _: Peer<PEERS>, _: CopyPermit, _: MsduParts<'_>) {
        panic!("every unit here is lent");
    }
}

impl Sends<ModelRoom, PEERS, MSDU> for Network {
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, _: Duration) {
        let client = usize::from(station.octets()[5]);
        if let Some(place) = self.peers.get_mut(client) {
            *place = Some(peer);
        }
    }
    fn left(&mut self, _: Peer<PEERS>) {}
    fn raised(&mut self) -> QueueSet<PEERS> {
        core::mem::replace(&mut self.raised, QueueSet::EMPTY)
    }
    fn grant(&mut self, mut grant: Grant<ModelRoom, PEERS, MSDU>) {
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
                grant.written(
                    length,
                    if self.own != 0 {
                        More::of(1)
                    } else {
                        More::NONE
                    },
                )
            }
            None => grant.unused(),
        };
        self.answers.push_back(answer);
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        self.answers.pop_front()
    }
}

impl NetworkWake for Network {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        NetworkReady {
            sends: if self.raised == QueueSet::EMPTY && self.answers.is_empty() {
                Signal::Quiet
            } else {
                Signal::Raised
            },
            receives: Signal::Quiet,
        }
    }
}

struct NoDraw;

impl BackoffSource for NoDraw {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

type Desk = UnitDesk<(), 1>;

/// A controller that hears nothing here.
struct Controller(Desk);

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

type Section<'t, 'id> = Turn<'t, Model<'id>, (Network, (), Controller, NoDraw)>;

/// The count begins and ends here: 1 a frame's begin, 2 its end. The evaluator reads the number.
#[inline(never)]
pub(crate) fn mark(of: u32) {
    core::hint::black_box(of);
}

/// A frame of `client`'s to `to`, numbered `sequence`.
fn from_client(client: u8, to: [u8; 6], sequence: u16, payload: usize) -> Vec<u8> {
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
fn addba_of_first() -> Vec<u8> {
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

/// What one frame of a case is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    /// From the first client to the second, through the network.
    Relayed,
    /// The first two clients send to each other: at each frame the one before it is on the air, and
    /// ends behind it.
    Streamed,
    Received,
    Sent,
    /// [`TOGETHER`] frames of the first client's in one aggregate.
    ReceivedTogether,
    /// As many to the second.
    SentTogether,
    /// A pass that finds nothing.
    Nothing,
}

/// The case over an installation of its own, which never ends: nobody waits for it.
fn run(way: Way, linked: u8) {
    let over = Cell::new(false);
    let install = pin!(branded::<PortPools<AccessPointModel<CLIENTS>>, Infallible>(
        async |mint, _grant| {
            on(mint, way, linked);
            over.set(true);
            pending().await
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let _pending = Future::poll(install, &mut cx).is_pending();
    if !over.get() {
        panic!("nothing waits before the case is over");
    }
}

fn on(mint: Mint<'_, PortPools<AccessPointModel<CLIENTS>>>, way: Way, linked: u8) {
    let mut now = Instant::from_micros(1);
    let Ok(channel) = Channel::ghz2_4(1, ChannelWidth::Mhz20) else {
        panic!("channel 1");
    };
    let Ok(permitted) =
        oer_protocols_radio_regulatory::TEST_DOMAIN.permit(RegulatedChannel::from(channel))
    else {
        panic!("the domain permits channel 1");
    };
    let Some(on) = SupportedChannel::<ModelCaps>::new(permitted) else {
        panic!("the model has channel 1");
    };
    let install = mint.into_pools();
    let mut model = Box::new(Model::new(install.key, on));
    let mut cx = Context::from_waker(Waker::noop());
    let starting = model.start(install.stopped, on, now);
    let Ok(StartPoll::Running(running)) = model.poll_start(starting, &mut cx, now) else {
        panic!("the model starts at once");
    };
    let mut room = Box::new(MaybeUninit::uninit());
    let mut fragments = [const { FragmentContext::new() }; 3];
    let mut engine: oer_portable_memory_placement::Occupied<'_, Engine<'_, '_>> = Engine::place(
        &mut room,
        (
            oer_protocols_ieee80211_core_datapath::engine::OneShare,
            oer_protocols_ieee80211_core_datapath::engine::Lending {
                section: TOGETHER as u8,
                left_free: 4,
            },
        ),
        ReceivePolicy {
            late: Duration::from_millis(10),
            first: Duration::from_millis(60),
            gap: NonZeroDuration::constant::<100_000>(),
            reassembly: Duration::from_millis(500),
        },
        (
            address(OWN),
            InterfacePolicy {
                bss: BssData::unknown(),
                rts: RtsThreshold::Off,
                agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                rates: if way == Way::SentTogether {
                    PhyRate::Ht(HT)
                } else {
                    PhyRate::Legacy(LegacyRate::Ofdm24M)
                },
            },
        ),
        install.data,
        install.gate,
        &mut fragments,
    );
    let mut network = Network {
        does: if matches!(way, Way::Relayed | Way::Streamed) {
            Does::Relays
        } else {
            Does::Reads
        },
        peers: [None; CLIENTS],
        raised: QueueSet::EMPTY,
        own: 0,
        octets: if way == Way::SentTogether {
            SHORT
        } else {
            PAYLOAD
        },
        held: VecDeque::new(),
        answers: VecDeque::new(),
        heard: 0,
    };
    let mut told = Controller(UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>()));
    macro_rules! turn {
        () => {
            Section {
                port: &mut *model,
                network: &mut network,
                events: &mut (),
                told: &mut told,
                draws: &mut NoDraw,
                now,
            }
        };
    }
    /// The level's turns until nothing is left.
    macro_rules! passes {
        () => {
            let mut owed = Rest::Event;
            loop {
                let came = Came::poll(&mut *model, &mut network, &mut cx, now);
                if came.is_empty() && owed == Rest::Event {
                    break;
                }
                owed = data::turn(&mut engine, owed, came, &mut turn!());
            }
        };
    }
    {
        let EngineData::Rested(rested) = engine.data() else {
            panic!("the data rests");
        };
        let ((), _) = rested
            .flows(&running)
            .interface::<OfAccessPoint<'_, '_>>()
            .gate(&mut turn!(), |gate, port| {
                let GateNow::Shut(shut) = gate else {
                    panic!("the gate is shut");
                };
                let _open = shut.open(port, &running);
            });
        let Some(mut data) = engine.interface::<OfAccessPoint<'_, '_>>() else {
            panic!("the data flows");
        };
        let ReceiveRule::Off(off) = data.rule() else {
            panic!("no rule is set");
        };
        let Some(filter) = SupportedFilter::new(Rule::BSS_MEMBER) else {
            panic!("the model filters so");
        };
        off.set(
            &AccessPointReceive { filter },
            InterfaceProtection::Open,
            &mut *model,
        );
        for client in 0..linked {
            let Some(mut data) = engine.access_point() else {
                panic!("the data flows");
            };
            let Ok(at) = Index::new(usize::from(client)) else {
                panic!("a client of the fifteen");
            };
            let PeerPlace::Free(place) = data.client(Client::of_index(at)) else {
                panic!("no client is there");
            };
            let Some(peer) = OneRate::peer() else {
                panic!("a rate");
            };
            let link = ClientLink {
                link: PeerLink {
                    ends: DataLinkEnds::to_client(
                        address(client_address(client)),
                        address(OWN),
                        PeerQos::Qos,
                    ),
                    retry: Some(AggregateRetry { attempts: 2 }),
                    ht: Some(HtLimits {
                        spacing: MinimumMpduStartSpacing::NoRestriction,
                        max_length: PsduOctets::new(65_535),
                    }),
                    windows: [None; 8],
                    management: FrameProtection::Unprotected,
                    sleeps: Duration::ZERO,
                },
                rates: LinkRates {
                    peer,
                    metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
                },
            };
            let _ = place.link(link, Carrying::Carrying, &mut turn!());
        }
    }
    match way {
        Way::SentTogether => {
            let Some(mut data) = engine.access_point() else {
                panic!("the data flows");
            };
            let PeerPlace::Linked(mut second) =
                data.client(Client::of_index(Index::constant::<1>()))
            else {
                panic!("the second client is linked");
            };
            let NamePlace::Unnamed(tids) = second.naming() else {
                panic!("no TID is named");
            };
            if tids.name(WmmUserPriority::UP0, &mut turn!()).is_err() {
                panic!("a link with QoS has TIDs");
            }
            let NamePlace::Named(tid) = second.naming() else {
                panic!("nothing of the TID is on its way");
            };
            let _ = tid.tx_agreement(BlockAckWindow::constant::<32>(), &mut turn!());
        }
        Way::ReceivedTogether => {
            model.land(&addba_of_first(), RxMeta::unavailable(channel));
            passes!();
        }
        Way::Relayed | Way::Streamed | Way::Received | Way::Sent | Way::Nothing => {}
    }
    // What the engine said by itself, the answer to a request among it.
    let before = model.published().len() as u32;
    let best = WmmAccessCategory::BestEffort;
    if way == Way::Streamed {
        model.set_air(best, Air::Hold);
        model.land(
            &from_client(1, client_address(0), 1, PAYLOAD),
            RxMeta::unavailable(channel),
        );
        passes!();
    }
    for number in 1..=WARM + COUNTED {
        now = now.saturating_add(Duration::from_millis(1));
        model.set_clock(now);
        match way {
            Way::Relayed => {
                let frame = from_client(0, client_address(1), number, PAYLOAD);
                model.land(&frame, RxMeta::unavailable(channel));
            }
            Way::Received => {
                model.land(
                    &from_client(0, BEHIND, number, PAYLOAD),
                    RxMeta::unavailable(channel),
                );
            }
            Way::Streamed => {
                let from = (number % 2) as u8 ^ 1;
                // The second client's first was sent before.
                let sequence = number.div_ceil(2) + u16::from(from);
                let frame = from_client(from, client_address(from ^ 1), sequence, PAYLOAD);
                model.land(&frame, RxMeta::unavailable(channel));
            }
            Way::ReceivedTogether => {
                for at in 1..=TOGETHER {
                    let sequence = (number - 1) * TOGETHER + at;
                    let frame = from_client(0, BEHIND, sequence, SHORT);
                    model.land(&frame, RxMeta::unavailable(channel));
                }
            }
            Way::Sent | Way::SentTogether => {
                network.own += if way == Way::Sent { 1 } else { TOGETHER };
                network.raises(1);
            }
            Way::Nothing => {}
        }
        if number > WARM {
            mark(1);
        }
        if way == Way::Nothing {
            let _ = engine.round(&mut turn!());
        } else {
            passes!();
        }
        if way == Way::Streamed {
            // The chain on the air ends, and the next one stays there.
            model.set_air(best, Air::Ack);
            let came = Came::poll(&mut *model, &mut network, &mut cx, now);
            model.set_air(best, Air::Hold);
            let owed = data::turn(&mut engine, Rest::Event, came, &mut turn!());
            if owed == Rest::Round {
                let _ = data::turn(&mut engine, owed, Came::default(), &mut turn!());
            }
        }
        if number > WARM {
            mark(2);
        }
    }
    let frames = u32::from(WARM + COUNTED);
    let went = model.published().len() as u32 - before;
    let together = u32::from(TOGETHER);
    let expected = match way {
        Way::Relayed => (frames, frames),
        // One more is on the air.
        Way::Streamed => (frames + 1, frames + 1),
        Way::Received => (frames, 0),
        Way::Sent => (0, frames),
        Way::ReceivedTogether => (frames * together, 0),
        // Each go's in one aggregate.
        Way::SentTogether => (0, frames),
        Way::Nothing => (0, 0),
    };
    if (network.heard, went) != expected {
        panic!("a frame went another way");
    }
    // The case is over: its engine and its port are left where they lie.
}

/// The cases, by the names of their functions; `$together` frames of each lie between two marks.
macro_rules! cases {
    ($($name:ident: $run:expr, $together:expr;)*) => {
        $(#[inline(never)]
        fn $name() {
            $run;
        })*

        // USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
        #[used]
        static CASES: [fn(); [$($together),*].len()] = [$($name),*];
        /// The frames of each case between two marks.
        // USED-BY: `oer-tools-test-passes-count`, as the table above.
        #[used]
        static FRAMES: [u32; [$($together),*].len()] = [$($together as u32),*];
    };
}

cases! {
    relayed_with_2_clients: run(Way::Relayed, 2), 1_u16;
    relayed_with_15_clients: run(Way::Relayed, 15), 1_u16;
    streamed_with_2_clients: run(Way::Streamed, 2), 1_u16;
    streamed_with_15_clients: run(Way::Streamed, 15), 1_u16;
    received_with_1_client: run(Way::Received, 1), 1_u16;
    received_with_15_clients: run(Way::Received, 15), 1_u16;
    sent_with_2_clients: run(Way::Sent, 2), 1_u16;
    sent_with_15_clients: run(Way::Sent, 15), 1_u16;
    received_together_with_1_client: run(Way::ReceivedTogether, 1), TOGETHER;
    received_together_with_15_clients: run(Way::ReceivedTogether, 15), TOGETHER;
    sent_together_with_2_clients: run(Way::SentTogether, 2), TOGETHER;
    sent_together_with_15_clients: run(Way::SentTogether, 15), TOGETHER;
    nothing_with_1_client: run(Way::Nothing, 1), 1_u16;
    nothing_with_15_clients: run(Way::Nothing, 15), 1_u16;
    network_sends_1: network::run(1, 1), 1_u16;
    network_sends_4_at_once: network::run(4, 4), 4_u16;
    network_sends_8_at_once: network::run(8, 8), 8_u16;
    network_sends_32_at_once: network::run(32, 32), 32_u16;
    network_sends_60_by_4_a_turn: network::run(60, 4), 60_u16;
}
