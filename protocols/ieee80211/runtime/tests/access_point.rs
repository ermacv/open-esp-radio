//! An access point's lanes over the data engine and the model port, driven by the pump: a BSS starts,
//! a client is linked, answered and asked, and all of it stops, each command's end with its own
//! ticket; then the lanes are whole.

use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Waker};

use oer_portable_memory_hand_over::{Circulating, Circulation, Ends, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, BackoffDraw, BackoffSource, Channel, ChannelWidth, GateNow,
    KeyWritten, ManagementTxPlan, PhyRate, PortPools, PortRate, PortWake, RadioPort, ReceiveRule,
    Received, RegulatedChannel, RetryPlan, RxMetadata, Signal, StartPoll, SupportedChannel,
    SupportedFilter, TxPort,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BssCommand, BssEnd, BssEndWord, BssFacts, BssKeys, BssTickets, BssWord, Client,
    ClientCommand, ClientEnd, ClientEndWord, ClientEvent, ClientWord, CopyPermit, DataPlace, Done,
    EmptyKeyRoom, EngineOfAccessPoint, EthernetSpan, FragmentContext, FrameClass, FrameEnd,
    FrameOf, FrameOrder, FrameTo, GivenFrame, InterfacePolicy, LendPermit, Peer, PeerOf,
    QueryCommand, QueryEnd, QueryWord, Rates, ReceivePolicy, Rest, Room, SaysHow, Starts, Told,
    Turn,
};
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, PeerLink, PpduPlan, RateLesson,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::access_point::{
    self, ControllerEnd, LaneTickets, OfClient, RadioEnd, give_ends, take_commands,
};
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady};
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS,
    MODEL_TX_BYTES, ModelBlock, ModelCaps, ModelLent, ModelPort, ModelRoom,
};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::{Mint, branded};

const CLIENTS: usize = 2;
const PEERS: usize = CLIENTS + 1;
type Layout = AccessPointModel<CLIENTS>;
type Port<'id> = ModelPort<'id, Layout, MODEL_PLACES, Frame, TxList<PEERS>>;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type ApEngine<'r, 'id, 'bss, 'client, 'query> = EngineOfAccessPoint<
    'r,
    'id,
    Port<'id>,
    PEERS,
    CLIENTS,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
    LaneTickets<'bss, 'client, 'query, CLIENTS>,
>;

const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
const CLIENT: [u8; 6] = [2, 0, 0, 0, 0, 0x0a];
const NOW: Instant = Instant::from_micros(1);

fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

/// `value` in a place of its own.
fn placed<T>(value: T) -> Occupied<'static, T> {
    Occupied::fill(Box::leak(Box::new(MaybeUninit::uninit())), value)
}

/// A network, a policy and a controller of nothing: no data goes.
struct Nobody;

impl Receives<ModelLent, PEERS> for Nobody {
    fn round_begins(&mut self) {}
    fn room(&self, _peer: Peer<PEERS>) -> Room {
        Room::new(0, 0)
    }
    fn lent(&mut self, _: Peer<PEERS>, _: LendPermit, _: ModelLent, _: EthernetSpan) {}
    fn copied(&mut self, _: Peer<PEERS>, _: CopyPermit, _: &[u8]) {}
}

impl Sends<ModelRoom, PEERS, MSDU> for Nobody {
    const GROUP_FRAMES: u8 = 0;

    fn linked(&mut self, _: Peer<PEERS>, _: Eui48) {}
    fn left(&mut self, _: Peer<PEERS>) {}
    fn raised(&mut self) -> QueueSet<PEERS> {
        QueueSet::EMPTY
    }
    fn grant(&mut self, _: Grant<ModelRoom, PEERS, MSDU>) {
        panic!("nothing was raised");
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        None
    }
}

impl<'id> Rates<'id, ModelCaps> for Nobody {
    fn single<const PEERS: usize>(
        &mut self,
        _: PpduPlan<PEERS>,
    ) -> RetryPlan<PortRate<'id, ModelCaps>> {
        panic!("no data goes");
    }
    fn aggregate<const PEERS: usize>(
        &mut self,
        _: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'id, ModelCaps>> {
        None
    }
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        _: Peer<PEERS>,
        _: RateLesson<A, B, D>,
        _: Instant,
    ) {
    }
}

impl<'id> Told<'id> for Nobody {
    fn gate_closed(&mut self) {}
    fn key_ended<const PEERS: usize>(&mut self, _: Peer<PEERS>, _: KeyWritten) {}
    fn key_room<const PEERS: usize>(&mut self, _: Peer<PEERS>, _: EmptyKeyRoom) {}
    fn frame<M: RxMetadata, const PEERS: usize>(&mut self, _: FrameOf<PEERS>, _: &Received<'_, M>) {
    }
    fn client<const PEERS: usize>(&mut self, _: ClientEvent<PEERS>) {}
    fn tid_named<const PEERS: usize>(
        &mut self,
        _: Peer<PEERS>,
        _: WmmUserPriority,
        _: SequenceNumber,
    ) {
    }
}

impl BackoffSource for Nobody {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

type BssLane = Circulation<
    BssWord<ModelBlock, ModelCaps, CLIENTS>,
    BssEndWord<ModelBlock, ModelCaps>,
    BSS_COMMANDS,
>;
type ClientLane =
    Circulation<OfClient<ClientWord, CLIENTS>, OfClient<ClientEndWord, CLIENTS>, CLIENTS>;
type QueryLane = Circulation<OfClient<QueryWord, CLIENTS>, OfClient<FrameEnd, CLIENTS>, CLIENTS>;

/// One pass of the radio's level: the commands, a turn over the data, and the ends. The answer is
/// whether the access point is to be woken.
macro_rules! pass {
    ($engine:expr, $radio:expr, $port:expr) => {{
        let mut cx = Context::from_waker(Waker::noop());
        let came = Came {
            port: $port.poll_facts(&mut cx, NOW),
            network: NetworkReady::default(),
        };
        let mut turn = Turn {
            port: &mut $port,
            network: &mut Nobody,
            rates: &mut Nobody,
            events: &mut (),
            told: &mut Nobody,
            draws: &mut Nobody,
            now: NOW,
        };
        let owed = take_commands($engine, $radio, Rest::Event, &mut turn);
        let owed = data::turn($engine, owed, came, &mut turn);
        give_ends($engine, $radio, owed, &mut turn).access_point
    }};
}

/// The two halves of a lane: the radio's end and the controller's, and its tickets.
macro_rules! split {
    ($lane:expr, $grant:expr) => {{
        let Circulating {
            send,
            receive,
            raise,
            take,
            tickets,
        } = $lane.split($grant);
        let radio = access_point::Receives {
            commands: receive,
            ends: raise,
        };
        let controller = access_point::Sends {
            commands: send,
            ends: take,
        };
        (radio, controller, tickets)
    }};
}

/// A lane whole again.
macro_rules! whole {
    ($radio:expr, $controller:expr, $tickets:expr) => {
        let _whole = Circulation::reunite(
            Ends {
                send: $controller.commands,
                receive: $radio.commands,
                take: $controller.ends,
            },
            $tickets,
        );
    };
}

#[test]
fn a_bss_lives_through_the_pump_and_its_lanes_end_whole() {
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(
            Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap(),
        ))
        .unwrap();
    let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
    let (mut bss, mut clients, mut queries) = (BssLane::new(), ClientLane::new(), QueryLane::new());
    let (bss, clients, queries) = (&mut bss, &mut clients, &mut queries);
    let test = pin!(branded(
        async |mint: Mint<'_, PortPools<Layout>>, _grant| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, on);
            let mut cx = Context::from_waker(Waker::noop());
            let starting = port.start(install.stopped, on, NOW);
            let Ok(StartPoll::Running(_running, live)) = port.poll_start(starting, &mut cx, NOW)
            else {
                panic!("the model starts at once");
            };
            let (data_rights, gate_right) = (install.data, install.gate);
            generation(async |of_bss| {
                generation(async |of_clients| {
                    generation(async |of_queries| {
                        let (bss_radio, bss_end, tickets) = split!(bss, of_bss);
                        let (clients_radio, clients_end, client_tickets) =
                            split!(clients, of_clients);
                        let (queries_radio, queries_end, query_tickets) =
                            split!(queries, of_queries);
                        let mut radio = RadioEnd {
                            bss: bss_radio,
                            clients: clients_radio,
                            queries: queries_radio,
                        };
                        let mut access_point = ControllerEnd {
                            bss: bss_end,
                            clients: clients_end,
                            queries: queries_end,
                        };
                        let mut slot = MaybeUninit::uninit();
                        let mut engine = ApEngine::place(
                            &mut slot,
                            8,
                            ReceivePolicy {
                                late: Duration::from_millis(10),
                                gap: Duration::from_millis(100),
                                reassembly: Duration::from_millis(500),
                            },
                            (
                                address(OWN),
                                InterfacePolicy {
                                    bss: BssData::unknown(),
                                    agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                                },
                            ),
                            data_rights,
                            gate_right,
                            &mut [] as &mut [FragmentContext; 0],
                        );
                        let free = port.buffers_free().get();
                        let mut tickets = BssTickets::of(tickets);
                        let [of_first, of_second] = client_tickets;
                        let [asks_first, asks_second] = query_tickets;

                        // The radio runs: the data flows and the gate opens.
                        let DataPlace::Rested(rested) = engine.access_point() else {
                            panic!("the data rests");
                        };
                        let mut turn = Turn {
                            port: &mut port,
                            network: &mut Nobody,
                            rates: &mut Nobody,
                            events: &mut (),
                            told: &mut Nobody,
                            draws: &mut Nobody,
                            now: NOW,
                        };
                        let ((), _) = rested.flows().gate(&mut turn, |gate, port| {
                            let GateNow::Shut(shut) = gate else {
                                panic!("the gate is shut");
                            };
                            let _open = shut.open(port, &live);
                        });

                        let facts = placed(BssFacts {
                            bss: BssData::unknown(),
                            rule: AccessPointReceive {
                                filter: SupportedFilter::new(ReceiveRule::OwnUnicast.set())
                                    .unwrap(),
                            },
                            keys: BssKeys::Open,
                            group_rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
                        });
                        access_point.send_bss(BssCommand::Start(tickets.start, facts));
                        assert_eq!(pass!(&mut engine, &mut radio, port), Signal::Raised);
                        let Some(BssEnd::Started(start, Starts::Started, _)) =
                            access_point.take_bss()
                        else {
                            panic!("the BSS started");
                        };
                        assert_eq!(pass!(&mut engine, &mut radio, port), Signal::Quiet);

                        // A client's link, and a frame and a question beside each other.
                        let client: Client<CLIENTS> =
                            PeerOf::<AccessPoint, CLIENTS>::of_index(Index::constant::<0>());
                        let link = PeerLink {
                            header: DataHeaderTemplate::to_client(
                                address(CLIENT),
                                address(OWN),
                                PeerQos::Qos,
                                LinkProtection::Open,
                            ),
                            retry: None,
                            ht: None,
                            windows: [None; 8],
                            management: FrameProtection::Unprotected,
                        };
                        access_point.send_client(ClientCommand {
                            client,
                            ticket: of_first,
                            word: ClientWord::Link(placed(link)),
                        });
                        let _: Signal = pass!(&mut engine, &mut radio, port);
                        let Some(ClientEnd {
                            ticket: of_first,
                            word: ClientEndWord::Linked(Done::Done, _),
                            ..
                        }) = access_point.take_client()
                        else {
                            panic!("the client is linked");
                        };
                        access_point.send_client(ClientCommand {
                            client,
                            ticket: of_first,
                            word: ClientWord::Release,
                        });
                        let plan = ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::MIN);
                        let until = Instant::from_micros(1_000);
                        let order = FrameOrder {
                            class: FrameClass::Management,
                            sealed: FrameProtection::Unprotected,
                            plan,
                            until,
                        };
                        let block = port.lend_block().unwrap();
                        let Ok(frame) =
                            GivenFrame::encode(block, order, |octets| octets.get_mut(..24))
                        else {
                            panic!("a header fits");
                        };
                        let [first, second, third, fourth] = tickets.frames;
                        access_point.send_bss(BssCommand::Frame(
                            third,
                            FrameTo::Client(client),
                            frame,
                        ));
                        access_point.send_query(QueryCommand {
                            client,
                            ticket: asks_first,
                            word: QueryWord {
                                transaction: SaQueryTransaction::from_bytes([1, 2]),
                                how: SaysHow { plan, until },
                            },
                        });
                        for _ in 0..4 {
                            let _: Signal = pass!(&mut engine, &mut radio, port);
                        }
                        let Some(BssEnd::Frame(third, FrameEnd::Delivered, block, _)) =
                            access_point.take_bss()
                        else {
                            panic!("the frame was answered");
                        };
                        port.block_unused(block);
                        let Some(ClientEnd {
                            ticket: of_first,
                            word: ClientEndWord::Released(Done::Done),
                            ..
                        }) = access_point.take_client()
                        else {
                            panic!("the client's data goes");
                        };
                        let Some(QueryEnd {
                            ticket: asks_first,
                            end: FrameEnd::Delivered,
                            ..
                        }) = access_point.take_query()
                        else {
                            panic!("the client was asked");
                        };

                        access_point.send_bss(BssCommand::Stop(tickets.stop));
                        for _ in 0..2 {
                            let _: Signal = pass!(&mut engine, &mut radio, port);
                        }
                        let Some(BssEnd::Stopped(stop)) = access_point.take_bss() else {
                            panic!("nothing of the interface is left");
                        };
                        assert!(access_point.take_bss().is_none());
                        assert_eq!(port.buffers_free().get(), free);
                        assert_eq!(port.state().access_point.receive, None);

                        tickets = BssTickets {
                            frames: [first, second, third, fourth],
                            start,
                            protection: tickets.protection,
                            stop,
                        };
                        let RadioEnd {
                            bss,
                            clients,
                            queries,
                        } = radio;
                        let ControllerEnd {
                            bss: bss_end,
                            clients: clients_end,
                            queries: queries_end,
                        } = access_point;
                        whole!(bss, bss_end, tickets.into_lane());
                        whole!(clients, clients_end, [of_first, of_second]);
                        whole!(queries, queries_end, [asks_first, asks_second]);
                    })
                    .await;
                })
                .await;
            })
            .await;
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Future::poll(test, &mut cx).is_ready());
}
