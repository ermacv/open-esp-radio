//! An access point's lanes over the data engine and the model port, driven by the pump: a BSS starts,
//! a client is linked, answered and asked, and all of it stops, each command's end with its own
//! ticket; then the lanes are whole.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::num::NonZeroU16;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_core_datapath::plane::{ClientLink, LinkRates};
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_memory_hand_over::{Circulating, Circulation, Ends, Scope, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_portable_values_bounded::{Index, bits::U8};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, BackoffDraw, BackoffSource, BssChannel, Channel, ChannelWidth,
    EdcaParameterSet, GateNow, ManagementTxPlan, PhyRate, PortPools, PortRates, PortWake,
    RadioPort, ReceiveRule, RegulatedChannel, RxMeta, RxMetadata, Signal, StartPoll, StopFrom,
    StopPoll, SupportedChannel, SupportedEdca, SupportedFilter, TxPort,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointCommanded as _, BSS_COMMANDS, BssCommand, BssEnd, BssEndWord, BssFacts, BssKeys,
    BssSays, BssSwitch, BssTickets, BssWord, Client, ClientCommand, ClientEnd, ClientEndWord,
    ClientWord, Done, EngineData, EngineOfAccessPoint, FragmentContext, FrameClass, FrameEnd,
    FrameGoes, FrameOrder, FrameTo, GivenFrame, InterfacePolicy, Peer, PeerOf, QueryCommand,
    QueryEnd, QueryWord, Question, ReceivePolicy, Rest, SaysHow, Starts, Switches, Told, Turn,
    WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::heard::{
    Heard, Shares as UnitShares, Stranger, UnitDesk, UnitTicket,
};
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, NoWay, OnItsOwnHart, Receives, Room, Sends,
    TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, PeerLink};
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::Waited;
use oer_protocols_ieee80211_core_installation::keeper::{
    Keeper, RadioAnswer, RadioCommand, RadioEnded, RadioTickets,
};
use oer_protocols_ieee80211_core_installation::mover::{BssMove, Move, Mover};
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint as ApMachine, AccessPointPermits, AccessPointTypes, ApAction, ApConfig,
    ApLeaveCause, ApLent, ApNotice, Apart, BssPermits, ClientRooms, ClientTickets,
};
use oer_protocols_ieee80211_core_roles_ap::policy::{
    ApPolicy, ApPolicyValues, ClientAgreements, GroupRenewal,
};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApClientLimit, ApProfile, ApSecurity};
use oer_protocols_ieee80211_core_security_rsn::frames::{
    OwnedAssociationSecurityIes, RsnTxFrame, SecureBit,
};
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::{
    anti_clogging::SaeTokenPeriod, responder::SaePolicy,
};
use oer_protocols_ieee80211_core_security_rsn::{EapolKeyFrame, Pmk, Ptk, PtkContext};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_runtime::access_point::{
    self, ControllerEnd, LaneTickets, OfClient, RadioEnd,
};
use oer_protocols_ieee80211_runtime::data::{self, Came, Clock, NetworkReady};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::RolesLanes as _;
use oer_protocols_ieee80211_runtime::radio;
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS,
    MODEL_TX_BYTES, ModelBlock, ModelCaps, ModelLent, ModelPort, ModelRoom,
};
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, ApChannel, LegacyRates};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::eapol::{Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::extensions::wmm::{
    TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::security::rsn::Akm;
use oer_protocols_ieee80211_wire::security::{BssSecurityElements, LinkSecurity};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::Mint;

const CLIENTS: usize = 2;
const PEERS: usize = CLIENTS + 1;
type Layout = AccessPointModel<CLIENTS>;
type Port<'id> = ModelPort<'id, Layout, MODEL_PLACES, Frame, TxList<PEERS>>;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type ApEngine<'r, 'id, 'bss, 'client, 'query, 'watch> = EngineOfAccessPoint<
    'r,
    'id,
    Port<'id>,
    OneRate,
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
    LaneTickets<Scope<'bss>, Scope<'client>, Scope<'query>, Scope<'watch>, CLIENTS>,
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
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        Room::NoneYet
    }
    fn give(&mut self, _: Peer<PEERS>, _: First, _: NonZeroU16) -> Gives<TakesNone, TakesNone> {
        Gives::NoneYet
    }
    fn places(&mut self, _: Peer<PEERS>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl Sends<ModelRoom, PEERS, MSDU> for Nobody {
    /// It raises nothing, so it is granted none.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _: Peer<PEERS>, _: Eui48, _sleeps: Duration) {}
    fn left(&mut self, _: Peer<PEERS>) {}
    fn raised(&mut self, _into: &mut QueueSet<PEERS>) {}
    type Way<'n>
        = NoWay
    where
        Self: 'n;

    /// Nothing was raised.
    fn way(&mut self, _: Peer<PEERS>) -> GrantWay<NoWay> {
        GrantWay::Taken
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        None
    }
}

/// The frames that the engine told of, for the access point.
/// One ticket is enough for who reads a unit as it comes.
type Desk = UnitDesk<(), 1>;

/// The signal of every frame over the noise floor.
const METRIC: LinkMetric = LinkMetric::new(Dbm::new(-40), Dbm::new(-95));

fn desk() -> Desk {
    UnitDesk::new::<0, 2>([()], UnitShares::constant::<1, 1, 1>())
}

struct Controller {
    frames: Vec<Vec<u8>>,
    desk: Desk,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            desk: desk(),
        }
    }
}

impl<'id, L: AsRef<[u8]>, M: RxMetadata, const PEERS: usize> Told<'id, L, M, PEERS> for Controller {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.desk
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        self.frames.push(unit.frame().bytes.to_vec());
        self.desk.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.desk.back(stranger.read());
    }
}

impl BackoffSource for Nobody {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// What a section is lent beside the port: nobody but a controller.
type Section<'t, 'id> = Turn<'t, Port<'id>, (Nobody, (), Controller, Nobody)>;

type BssLane = Circulation<
    BssWord<ModelBlock, ModelCaps, CLIENTS>,
    BssEndWord<ModelBlock, ModelCaps>,
    BSS_COMMANDS,
>;
type ClientLane =
    Circulation<OfClient<ClientWord, CLIENTS>, OfClient<ClientEndWord, CLIENTS>, CLIENTS>;
type WatchLane = Circulation<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>;
type QueryLane = Circulation<OfClient<QueryWord, CLIENTS>, OfClient<FrameEnd, CLIENTS>, CLIENTS>;

/// One pass of the data's level: the commands, a turn over the data, and the ends. The answer is
/// whether the access point is to be woken.
macro_rules! pass {
    ($engine:expr, $radio:expr, $port:expr) => {
        pass!($engine, $radio, $port, Controller::default())
    };
    ($engine:expr, $radio:expr, $port:expr, $told:expr) => {{
        let mut cx = Context::from_waker(Waker::noop());
        let came = Came {
            port: $port.poll_facts(&mut cx, NOW),
            network: NetworkReady::default(),
            clock: Clock::default(),
        };
        let mut turn = Section {
            port: &mut $port,
            network: &mut Nobody,
            events: &mut (),
            told: &mut $told,
            draws: &mut Nobody,
            now: NOW,
        };
        let owed = $radio.take_commands($engine, Rest::Event, &mut turn);
        let owed = data::turn($engine, owed, came, &mut turn);
        $radio.give_ends($engine, owed, &mut turn).controller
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

/// The radio runs, `$live` its proof: the data flows and the gate opens.
macro_rules! flows {
    ($engine:expr, $port:expr, $live:expr) => {{
        let EngineData::Rested(rested) = $engine.data() else {
            panic!("the data rests");
        };
        let mut all = rested.flows($live);
        let ((), _) = all.interface().gate(&mut turn!($port), |gate, port| {
            let GateNow::Shut(shut) = gate else {
                panic!("the gate is shut");
            };
            let _open = shut.open(port, $live);
        });
    }};
}

/// What a section is lent beside `$port`: nobody.
macro_rules! turn {
    ($port:expr) => {
        Section {
            port: &mut $port,
            network: &mut Nobody,
            events: &mut (),
            told: &mut Controller::default(),
            draws: &mut Nobody,
            now: NOW,
        }
    };
}

/// An access point's lanes, split, between an engine whose data flows and its controller: `$act` is
/// run over them, and answers with their tickets, of which the lanes are whole again.
macro_rules! on_lanes {
    (|$engine:ident, $radio:ident, $access_point:ident, $port:ident, $life:ident, $tickets:ident| $act:block) => {{
        let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(
                Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap(),
            ))
            .unwrap();
        let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
        let (mut bss, mut clients, mut queries) =
            (BssLane::new(), ClientLane::new(), QueryLane::new());
        let (bss, clients, queries) = (&mut bss, &mut clients, &mut queries);
        let watches = &mut WatchLane::new();
        let test = pin!(left_as_it_stands(
            async |mint: Mint<'_, PortPools<Layout>>| {
                let install = mint.into_pools();
                let mut $port = Port::new(install.key, on);
                let mut cx = Context::from_waker(Waker::noop());
                let starting = $port.start(install.stopped, on, NOW);
                let Ok(StartPoll::Running(running)) = $port.poll_start(starting, &mut cx, NOW)
                else {
                    panic!("the model starts at once");
                };
                let (data_rights, gate_right) = (install.data, install.gate);
                let $life = (install.right, running);
                generation(async |of_bss| {
                    generation(async |of_clients| {
                        generation(async |of_queries| {
                            generation(async |of_watches| {
                                let (bss_radio, bss_end, tickets) = split!(bss, of_bss);
                                let (clients_radio, clients_end, client_tickets) =
                                    split!(clients, of_clients);
                                let (queries_radio, queries_end, query_tickets) =
                                    split!(queries, of_queries);
                                let (watches_radio, watches_end, watch_tickets) =
                                    split!(watches, of_watches);
                                let mut $radio = RadioEnd {
                                    bss: bss_radio,
                                    clients: clients_radio,
                                    queries: queries_radio,
                                    watches: watches_radio,
                                };
                                let mut $access_point = ControllerEnd {
                                    bss: bss_end,
                                    clients: clients_end,
                                    queries: queries_end,
                                    watches: watches_end,
                                };
                                let mut slot = MaybeUninit::uninit();
                                let mut fragments = [const { FragmentContext::new() }; 3];
                                let mut $engine = ApEngine::place(
                                    &mut slot,
                                    (
                                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                                            section: 8,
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
                                            rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                                        },
                                    ),
                                    data_rights,
                                    gate_right,
                                    &mut fragments,
                                );
                                flows!($engine, $port, &$life.1);

                                let $tickets = (
                                    BssTickets::of(tickets),
                                    client_tickets,
                                    query_tickets,
                                    watch_tickets,
                                );
                                let (tickets, client_tickets, query_tickets, watch_tickets) = $act;
                                let RadioEnd {
                                    bss,
                                    clients,
                                    queries,
                                    watches,
                                } = $radio;
                                let ControllerEnd {
                                    bss: bss_end,
                                    clients: clients_end,
                                    queries: queries_end,
                                    watches: watches_end,
                                } = $access_point;
                                whole!(bss, bss_end, BssTickets::into_lane(tickets));
                                whole!(clients, clients_end, client_tickets);
                                whole!(queries, queries_end, query_tickets);
                                whole!(watches, watches_end, watch_tickets);
                            })
                            .await;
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
    }};
}

/// An open network on the first channel.
fn facts() -> Occupied<'static, BssFacts<ModelCaps>> {
    placed(BssFacts {
        bss: BssData::unknown(),
        rule: AccessPointReceive {
            filter: SupportedFilter::new(ReceiveRule::OwnUnicast.set()).unwrap(),
        },
        group_rate: LegacyRate::Ofdm6M,
        window: oer_protocols_ieee80211_core_datapath::engine::GroupWindow::new(
            core::num::NonZeroU8::new(4).unwrap(),
        ),
        says: BssSays {
            he: None,
            advertisement: &ADVERTISEMENT,
            ssid: Ssid::new(b"ap").unwrap(),
            channel: ApChannel::new(
                Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap(),
                &ADVERTISEMENT,
            )
            .unwrap(),
            country: &COUNTRY,
            interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
            dtim: DtimPeriod::new(1).unwrap(),
            security: BssSecurityElements::OPEN,
            answers: Duration::from_millis(4),
        },
    })
}

/// The application is told that the network is up, with the zero that the port gave its TSF.
macro_rules! started {
    ($told:expr, $port:expr) => {
        let told = $told;
        let zero = $port
            .interface_state::<AccessPoint>()
            .tsf
            .expect("it counts");
        assert_eq!(told, [ApNotice::Started { zero }]);
    };
}

#[test]
fn a_bss_lives_through_the_pump_and_its_lanes_end_whole() {
    on_lanes!(|engine, radio, access_point, port, _life, tickets| {
        let free = port.buffers_free().get();
        let (bss_tickets, [of_first, of_second], [asks_first, asks_second], watches) = tickets;
        let facts = facts();
        access_point.send_bss(BssCommand::Start(bss_tickets.start, facts, BssKeys::Open));
        assert_eq!(pass!(&mut engine, &mut radio, port), Signal::Raised);
        let Some(BssEnd::Started(start, Starts::Started(_), _)) = access_point.take_bss() else {
            panic!("the BSS started");
        };
        assert_eq!(pass!(&mut engine, &mut radio, port), Signal::Quiet);

        // A client's link, and a frame and a question beside each other.
        let client: Client<CLIENTS> =
            PeerOf::<AccessPoint, CLIENTS>::of_index(Index::constant::<0>());
        let link = PeerLink {
            ends: DataLinkEnds::to_client(address(CLIENT), address(OWN), PeerQos::Qos),
            retry: None,
            ht: None,
            windows: [None; 8],
            management: FrameProtection::Unprotected,
            sleeps: Duration::ZERO,
        };
        access_point.send_client(ClientCommand {
            client,
            ticket: of_first,
            word: ClientWord::Link(placed(ClientLink {
                link,
                rates: LinkRates {
                    peer: OneRate::peer().unwrap(),
                    metric: METRIC,
                },
            })),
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
            goes: FrameGoes::Home,
        };
        let block = port.lend_block().unwrap();
        let Ok(frame) = GivenFrame::encode(block, order, |octets| octets.get_mut(..24)) else {
            panic!("a header fits");
        };
        let [first, second, third, fourth] = bss_tickets.frames;
        access_point.send_bss(BssCommand::Frame(third, FrameTo::Client(client), frame));
        access_point.send_query(QueryCommand {
            client,
            ticket: asks_first,
            word: QueryWord {
                question: Question::Association(SaQueryTransaction::from_bytes([1, 2])),
                how: SaysHow { plan, until },
            },
        });
        for _ in 0..4 {
            let _: Signal = pass!(&mut engine, &mut radio, port);
        }
        let Some(BssEnd::Frame(third, FrameEnd::Delivered, block, _)) = access_point.take_bss()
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

        access_point.send_bss(BssCommand::Stop(bss_tickets.stop));
        for _ in 0..2 {
            let _: Signal = pass!(&mut engine, &mut radio, port);
        }
        let Some(BssEnd::Stopped(stop, Some(_))) = access_point.take_bss() else {
            panic!("nothing of the interface is left");
        };
        assert!(access_point.take_bss().is_none());
        assert_eq!(port.buffers_free().get(), free);
        assert_eq!(port.state().access_point.receive, None);

        let tickets = BssTickets {
            frames: [first, second, third, fourth],
            start,
            protection: bss_tickets.protection,
            switch: bss_tickets.switch,
            group_key: bss_tickets.group_key,
            closes: bss_tickets.closes,
            stop,
        };
        (
            tickets,
            [of_first, of_second],
            [asks_first, asks_second],
            watches,
        )
    });
}

/// What the machine under test shares with the engine.
struct Shares<'bss, 'client, 'query, 'watch>(
    PhantomData<LaneTickets<Scope<'bss>, Scope<'client>, Scope<'query>, Scope<'watch>, CLIENTS>>,
);

impl<'bss, 'client, 'query, 'watch> AccessPointTypes for Shares<'bss, 'client, 'query, 'watch> {
    type Tickets = LaneTickets<Scope<'bss>, Scope<'client>, Scope<'query>, Scope<'watch>, CLIENTS>;
    type Block = ModelBlock;
    // No network of SAE is here.
    type Curve = ();
}

/// Random octets of a test.
struct Counts(u8);

impl RandomSource for Counts {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        self.0 += 1;
        octets.fill(self.0);
        Ok(())
    }
}

/// The machine and the radio by turns, until neither has anything to do: what the machine told the
/// application.
macro_rules! serve {
    ($engine:expr, $radio:expr, $end:expr, $port:expr, $ap:expr, $random:expr) => {
        serve!($engine, $radio, $end, $port, $ap, $random, NOW)
    };
    // The same where the machine's time is `$now`.
    ($engine:expr, $radio:expr, $end:expr, $port:expr, $ap:expr, $random:expr, $now:expr) => {{
        let mut told = Vec::new();
        // An answer of the air takes a pass or two in which nothing is told.
        let mut idle = 0;
        while idle < 4 {
            idle += 1;
            while let Some(action) = $ap.poll_action(
                $now,
                ApLent {
                    engines: &mut software(),
                    random: $random,
                },
            ) {
                idle = 0;
                match action {
                    ApAction::Bss(command) => $end.send_bss(command),
                    ApAction::Client(command) => $end.send_client(command),
                    ApAction::Query(command) => $end.send_query(command),
                    ApAction::Watch(command) => $end.send_watch(command),
                    ApAction::Associated { .. } => {}
                    ApAction::Compute(..) => panic!("no network of SAE"),
                    ApAction::Notify(notice) => told.push(notice),
                }
            }
            let mut heard = Controller::default();
            let _: Signal = pass!(&mut $engine, &mut $radio, $port, heard);
            for frame in heard.frames {
                idle = 0;
                let lent = ApLent {
                    engines: &mut software(),
                    random: $random,
                };
                $ap.receive($now, &frame, (Integrity::Unverified, METRIC), lent);
            }
            while let Some(end) = $end.take_client() {
                idle = 0;
                $ap.client_ended(end, $now);
            }
            while let Some(end) = $end.take_query() {
                idle = 0;
                $ap.query_ended(end, $now);
            }
            while let Some(end) = $end.take_watch() {
                idle = 0;
                $ap.watch_ended(end, $now);
            }
            while let Some(end) = $end.take_bss() {
                idle = 0;
                $ap.bss_ended(end, $now);
            }
        }
        told
    }};
}

const PMK: [u8; 32] = [0x33; 32];
/// An RSN element: PSK, CCMP, CCMP.
const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const SNONCE: Nonce = Nonce::new([7; 32]);

const ADVERTISEMENT: Advertisement = {
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let wmm = WmmParameterSet::new(
        oer_portable_values_bounded::bits::U8::constant::<4>(),
        Uapsd::NotSupported,
        [access; 4],
    );
    let ht = HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        HtAmpduParameters::from_bytes([3]),
    );
    let rates = LegacyRates::DSSS_BASIC;
    let said = CapabilityInformation::from_bytes([0x21, 0x04]);
    match Advertisement::new(rates, ht, wmm, said) {
        Some(advertisement) => advertisement,
        None => panic!("privacy is not the hardware's"),
    }
};

/// What the network says of its country, whose channels are 1 and 6.
static COUNTRY: BssCountry = {
    const fn channel(number: u8) -> Channel {
        match Channel::ghz2_4(number, ChannelWidth::Mhz20) {
            Ok(channel) => channel,
            Err(_) => panic!("a channel"),
        }
    }
    let domain = &oer_protocols_radio_regulatory::TEST_DOMAIN;
    match BssChannel::<ModelCaps>::all(domain, &ADVERTISEMENT, [channel(1), channel(6)]) {
        Ok(channels) => BssChannel::country(&channels),
        Err(_) => panic!("the domain permits them"),
    }
};

/// How long the keys of the group last in a network that is stopped over their change.
const KEYS_LAST: Duration = Duration::from_secs(2);

/// `config` with keys of that time.
fn short_lived(config: ApConfig<ModelCaps>) -> ApConfig<ModelCaps> {
    let values = *config.policy.values();
    let group_renewal = GroupRenewal {
        every: NonZeroDuration::new(KEYS_LAST).unwrap(),
        ..values.group_renewal
    };
    ApConfig {
        policy: ApPolicy::new(ApPolicyValues {
            group_renewal,
            ..values
        })
        .unwrap(),
        ..config
    }
}

fn config() -> ApConfig<ModelCaps> {
    ApConfig {
        address: address(OWN),
        advertisement: &ADVERTISEMENT,
        country: &COUNTRY,
        edca: SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT).unwrap(),
        policy: ApPolicy::new(ApPolicyValues {
            association: NonZeroDuration::constant::<15_000_000>(),
            handshake_first: NonZeroDuration::constant::<100_000>(),
            handshake_later: NonZeroDuration::constant::<1_000_000>(),
            handshake_repeats: Index::constant::<3>(),
            inactivity: NonZeroDuration::constant::<300_000_000>(),
            sleep: NonZeroDuration::constant::<3_000_000>(),
            frame: NonZeroDuration::constant::<500_000>(),
            answer: NonZeroDuration::constant::<4_000>(),
            group_window: oer_protocols_ieee80211_core_datapath::engine::GroupWindow::new(
                core::num::NonZeroU8::new(4).unwrap(),
            ),
            sae: SaePolicy {
                open: 2,
                kept: NonZeroDuration::constant::<15_000_000>(),
                token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
            },
            sa_query: SaQueryNumbers {
                retry: NonZeroDuration::constant::<200_000>(),
                timeout: NonZeroDuration::constant::<1_024_000>(),
            },
            stranger: NonZeroDuration::constant::<1_000_000>(),
            group_renewal: GroupRenewal {
                behind_a_leave: NonZeroDuration::constant::<500_000>(),
                every: NonZeroDuration::constant::<86_400_000_000>(),
            },
            agreements: ClientAgreements::Nothing,
        })
        .unwrap(),
    }
}

/// The frame of the client with `control` and `sequence`, `body` behind its header.
fn uplink(control: [u8; 2], sequence: u16, body: &[u8]) -> Vec<u8> {
    let mut frame = [&control[..], &[0, 0], &OWN, &CLIENT, &OWN].concat();
    frame.extend_from_slice(&(sequence << 4).to_le_bytes());
    frame.extend_from_slice(body);
    frame
}

/// The client's EAPOL `message`, signed with `ptk`.
fn eapol(sequence: u16, message: RsnTxFrame<512>, ptk: &Ptk) -> Vec<u8> {
    let signed = message.authenticate(ptk, &mut software()).unwrap();
    let mut body = vec![0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
    body.extend_from_slice(signed.as_bytes());
    uplink([0x08, 0x01], sequence, &body)
}

/// A place that outlives the test.
fn leaked<V>() -> &'static mut MaybeUninit<V> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

/// The permits of the machine of the lanes' `tickets`, its blocks lent by `$port`, in `$place`.
macro_rules! permits {
    ($place:expr, $tickets:expr, $port:expr) => {{
        let (tickets, words, queries, watches) = $tickets;
        AccessPointPermits::place(
            $place,
            BssPermits {
                tickets,
                blocks: core::array::from_fn(|_| $port.lend_block().unwrap()),
                bss: leaked(),
                key: leaked(),
                curve: (),
            },
            ClientTickets {
                words,
                queries,
                watches,
            },
            ClientRooms {
                links: core::array::from_fn(|_| leaked()),
                keys: core::array::from_fn(|_| leaked()),
            },
        )
    }};
}

/// The 2.4 GHz channel `number` of the instance.
fn channel(number: u8) -> BssChannel<ModelCaps> {
    let channel = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
    let domain = &oer_protocols_radio_regulatory::TEST_DOMAIN;
    let [channel] = BssChannel::all(domain, &ADVERTISEMENT, [channel]).unwrap();
    channel
}

/// The beacons' interval.
const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();

/// A WPA2 network.
fn profile() -> ApProfile<CLIENTS> {
    ApProfile {
        ssid: Ssid::new(b"ap").unwrap(),
        security: ApSecurity::Wpa2 {
            pmk: Pmk::from_bytes(PMK),
        },
        dtim_period: DtimPeriod::new(1).unwrap(),
        limit: ApClientLimit::ALL,
    }
}

/// The engine says when the network's new channel begins. A response of the machine's from then on names
/// that one.
#[test]
fn a_response_behind_a_switch_names_the_new_channel() {
    on_lanes!(|engine, radio, access_point, port, _life, tickets| {
        let (mut slot, mut place) = (MaybeUninit::uninit(), MaybeUninit::uninit());
        let mut ap = ApMachine::<Shares<'_, '_, '_, '_>, ModelCaps, CLIENTS, 1>::build(
            &mut slot,
            config(),
            permits!(&mut place, tickets, port),
        );
        let mut random = Counts(0);
        ap.start(&profile(), channel(1), BEACONS, &mut random)
            .unwrap();
        macro_rules! run {
            () => {
                serve!(engine, radio, access_point, port, ap, &mut random)
            };
        }
        started!(run!(), port);
        port.land(
            &uplink([0xb0, 0], 1, &[0, 0, 1, 0, 0, 0]),
            RxMeta::unavailable(channel(1).channel()),
        );
        assert_eq!(run!(), []);
        let at = Instant::from_micros(1).saturating_add(BEACONS.span().saturating_mul(2));
        ap.switch(channel(6), ChannelSwitchMode::Continue, at)
            .unwrap();
        let [ApNotice::Switches(Switches::At(announced))] = run!()[..] else {
            panic!("it is announced");
        };
        let begins = announced.begins();
        let before = begins.checked_sub(Duration::from_micros(1)).unwrap();
        // An HT client, whose response has the HT Operation element with the primary channel.
        let mut asked = vec![0x31, 0x04, 10, 0, 0, 2, b'a', b'p'];
        asked.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        asked.extend_from_slice(&RSN);
        asked.extend_from_slice(&[45, 26, 0, 0, 0, 0xff]);
        asked.extend_from_slice(&[0; 22]);
        for (number, now, names) in [(2, before, 1), (3, begins, 6)] {
            port.land(
                &uplink([0, 0], number, &asked),
                RxMeta::unavailable(channel(1).channel()),
            );
            let _told = serve!(engine, radio, access_point, port, ap, &mut random, now);
            let mut went = port.published().iter().flat_map(|went| &went.frames);
            let response = went.rfind(|frame| frame[0] == 0x10).unwrap();
            let operation = response.windows(2).position(|element| element == [61, 22]);
            assert_eq!(response[operation.unwrap() + 2], names);
        }
        ap.stop().unwrap();
        let _told = run!();
        let Apart {
            tickets,
            blocks,
            clients,
        } = ap.give().expect("every command ended").apart().unwrap();
        for block in blocks {
            port.block_unused(block);
        }
        (tickets, clients.words, clients.queries, clients.watches)
    });
}

/// The access point's machine over its lanes, the engine and the model port: a client joins a WPA2
/// network, its data goes, the network stops, and every permit is home.
#[test]
fn a_machine_serves_a_client_over_its_lanes() {
    serves_and_stops(StopsOver::Listener);
}

/// What a stop finds: a client that listens, or one that sleeps and for which a frame waits in the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopsOver {
    Listener,
    /// The farewell of a client that the application removed.
    Farewell,
    /// The message of the group's next key.
    Message,
}

/// The network stops over a farewell that waits for a client that sleeps, and does not wait for it: no time goes by.
#[test]
fn a_stop_waits_for_no_farewell_to_a_client_that_sleeps() {
    serves_and_stops(StopsOver::Farewell);
}

/// The same over a message of the group's key, which would hold the farewells back too.
#[test]
fn a_stop_waits_for_no_message_to_a_client_that_sleeps() {
    serves_and_stops(StopsOver::Message);
}

fn serves_and_stops(over: StopsOver) {
    on_lanes!(|engine, radio, access_point, port, _life, tickets| {
        let free = port.buffers_free().get();
        let (mut slot, mut place) = (MaybeUninit::uninit(), MaybeUninit::uninit());
        let mut ap = ApMachine::<Shares<'_, '_, '_, '_>, ModelCaps, CLIENTS, 1>::build(
            &mut slot,
            short_lived(config()),
            permits!(&mut place, tickets, port),
        );
        let mut random = Counts(0);
        ap.start(&profile(), channel(1), BEACONS, &mut random)
            .unwrap();
        macro_rules! run {
            () => {
                serve!(engine, radio, access_point, port, ap, &mut random)
            };
        }
        macro_rules! hear {
            ($frame:expr) => {{
                port.land(&$frame, RxMeta::unavailable(channel(1).channel()));
                run!()
            }};
        }
        /// The first octets of the frames that went, the last `$of` of them.
        macro_rules! went {
            ($of:expr) => {{
                let went: Vec<_> = port.published().iter().flat_map(|w| &w.frames).collect();
                went[went.len() - $of..]
                    .iter()
                    .map(|frame| frame[0])
                    .collect::<Vec<_>>()
            }};
        }
        started!(run!(), port);
        assert_eq!(went!(1), [0x80], "a beacon");
        assert_eq!(hear!(uplink([0xb0, 0], 1, &[0, 0, 1, 0, 0, 0])), []);
        let mut asked = vec![0x31, 0x04, 10, 0, 0, 2, b'a', b'p'];
        asked.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        asked.extend_from_slice(&RSN);
        assert_eq!(hear!(uplink([0, 0], 2, &asked)), []);
        assert_eq!(went!(3), [0xb0, 0x10, 0x08], "answered, and Message 1");

        // The supplicant's side of the handshake.
        let anonce = {
            let first = port.published().last().unwrap();
            let bytes = first.frames[0].clone();
            EapolKeyFrame::parse(&bytes[32..]).unwrap().nonce()
        };
        let ptk = Pmk::from_bytes(PMK)
            .derive_ptk(
                Akm::Psk,
                PtkContext {
                    authenticator_address: Eui48::new(OWN),
                    supplicant_address: Eui48::new(CLIENT),
                    authenticator_nonce: anonce,
                    supplicant_nonce: SNONCE,
                },
                &mut software(),
            )
            .done();
        let elements = OwnedAssociationSecurityIes::<128>::try_copy(&RSN, &[]);
        let second = RsnTxFrame::message2_with_security_ies(
            Akm::Psk,
            Eui48::new(OWN),
            ReplayCounter::new(1),
            SNONCE,
            SecureBit::Clear,
            &elements.unwrap(),
        );
        assert_eq!(hear!(eapol(3, second.unwrap(), &ptk)), []);
        assert_eq!(went!(1), [0x08], "Message 3, behind its key");
        let fourth = RsnTxFrame::message4(Akm::Psk, Eui48::new(OWN), ReplayCounter::new(2));
        let client = Index::constant::<0>();
        let joined = ApNotice::Joined {
            client,
            address: address(CLIENT),
            security: LinkSecurity::Rsn {
                akm: Akm::Psk,
                management: FrameProtection::Unprotected,
            },
        };
        assert_eq!(hear!(eapol(4, fourth.unwrap(), &ptk)), [joined]);

        // The moment of the stop: the keys' time is over where a message of theirs is to wait.
        let mut now = NOW;
        if over != StopsOver::Listener {
            // A Null that says it sleeps.
            assert_eq!(hear!(uplink([0x48, 0x11], 5, &[])), []);
            let before = port.published().len();
            if over == StopsOver::Farewell {
                ap.remove(address(CLIENT)).unwrap();
            } else {
                now = NOW.saturating_add(KEYS_LAST);
            }
            let told = serve!(engine, radio, access_point, port, ap, &mut random, now);
            assert_eq!(told, []);
            let went = port.published()[before..].iter().flat_map(|w| &w.frames);
            assert!(went.clone().all(|frame| frame[0] == 0x80), "it waits");
        }
        ap.stop().unwrap();
        let left = ApNotice::Left {
            client,
            address: address(CLIENT),
            cause: match over {
                StopsOver::Listener | StopsOver::Message => ApLeaveCause::Stopped,
                StopsOver::Farewell => ApLeaveCause::Removed,
            },
        };
        let told = serve!(engine, radio, access_point, port, ap, &mut random, now);
        assert_eq!(told, [left, ApNotice::Stopped], "{over:?}");
        let went = match over {
            StopsOver::Listener => went!(2) == [0xa0, 0xc0],
            StopsOver::Farewell => went!(1) == [0xc0],
            StopsOver::Message => went!(3) == [0x08, 0xa0, 0xc0],
        };
        assert!(went, "{over:?}");
        assert_eq!(port.state().access_point.receive, None);

        let Apart {
            tickets,
            blocks,
            clients,
        } = ap.give().expect("every command ended").apart().unwrap();
        for block in blocks {
            port.block_unused(block);
        }
        assert_eq!(port.buffers_free().get(), free);
        (tickets, clients.words, clients.queries, clients.watches)
    });
}

/// The port stops under a network that serves: its beacon's block, its TSF and the place of its
/// facts come home by the end that the machine gives the engine behind it, and the next run starts,
/// its TSF from zero.
#[test]
fn the_next_run_starts_behind_a_port_that_stopped_under_a_network() {
    on_lanes!(|engine, radio, access_point, port, life, tickets| {
        let free = port.buffers_free().get();
        let (mut right, mut running) = life;
        let (mut slot, mut place) = (MaybeUninit::uninit(), MaybeUninit::uninit());
        let mut ap = ApMachine::<Shares<'_, '_, '_, '_>, ModelCaps, CLIENTS, 1>::build(
            &mut slot,
            config(),
            permits!(&mut place, tickets, port),
        );
        let mut random = Counts(0);
        let on = channel(1).supported();
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..3 {
            let before = port.published().len();
            ap.start(&profile(), channel(1), BEACONS, &mut random)
                .unwrap();
            started!(
                serve!(engine, radio, access_point, port, ap, &mut random),
                port
            );
            let beacons = port.published()[before..].iter();
            assert!(beacons.map(|went| went.frames[0][0]).eq([0x80]));
            assert_eq!(port.state().access_point.tsf, Some(NOW));

            let EngineData::Flowing(data) = engine.data() else {
                panic!("the data flows");
            };
            let _ = data.stop(&mut turn!(port));
            let stopping = port.stop(&mut right, StopFrom::Running(running));
            let StopPoll::Stopped(stopped) = port.poll_stop(stopping, &mut cx, NOW) else {
                panic!("the model stops at once");
            };
            assert_eq!(port.state().access_point.tsf, None);
            let EngineData::Stopped(data) = engine.data() else {
                panic!("the data stopped");
            };
            data.rest(&stopped, &mut port, &mut ());
            ap.finish();
            assert_eq!(
                serve!(engine, radio, access_point, port, ap, &mut random),
                [ApNotice::Stopped]
            );
            let starting = port.start(stopped, on, NOW);
            let Ok(StartPoll::Running(again)) = port.poll_start(starting, &mut cx, NOW) else {
                panic!("the model starts at once");
            };
            running = again;
            // The stop of the radio had stopped it, and the engine knew.
            assert_eq!(port.counts().tsf_stopped_twice, 0);
            flows!(engine, port, &running);
        }
        let Apart {
            tickets,
            blocks,
            clients,
        } = ap.give().expect("every command ended").apart().unwrap();
        for block in blocks {
            port.block_unused(block);
        }
        assert_eq!(port.buffers_free().get(), free);
        (tickets, clients.words, clients.queries, clients.watches)
    });
}

/// The parties beside the engine and the controller: nobody has anything to end.
struct Idle;

impl radio::Beside for Idle {
    fn stop_network(&mut self) {}
    fn end_binding(&mut self) {}
    fn held(&mut self, _: Waited) {}
}

/// The radio moves with a network by the word that it gave its clients: until the switch the radio
/// stays, then it is retuned under the shut gate, and the network's next beacon goes on the new
/// channel and says so.
#[test]
fn the_radio_moves_with_the_bss_that_announced_it() {
    const INTERVAL: u64 = 102_400;
    on_lanes!(|engine, _radio, _access_point, port, life, tickets| {
        let (mut right, running) = life;
        let (bss_tickets, clients, queries, watches) = tickets;
        let permits = |channel: Channel| {
            let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
                .permit(RegulatedChannel::from(channel))
                .ok()?;
            SupportedChannel::<ModelCaps>::new(permitted)
        };
        // One section of the engine at an instant.
        macro_rules! at {
            ($now:expr) => {
                Section {
                    now: $now,
                    ..turn!(port)
                }
            };
        }
        let on = permits(Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap()).unwrap();
        // The radio runs again, by its lane.
        let EngineData::Flowing(data) = engine.data() else {
            panic!("the data flows");
        };
        let _ = data.stop(&mut at!(NOW));
        let mut cx = Context::from_waker(Waker::noop());
        let stopping = port.stop(&mut right, StopFrom::Running(running));
        let StopPoll::Stopped(stopped) = port.poll_stop(stopping, &mut cx, NOW) else {
            panic!("the model stops at once");
        };
        let EngineData::Stopped(data) = engine.data() else {
            panic!("the data stopped");
        };
        data.rest(&stopped, &mut port, &mut ());
        let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
        let (machine, live) = MachineOf::<Port<'_>>::place(&mut machine, stopped, right);
        let moves = pin!(generation(async |grant| {
            let mut lane = Circulation::new();
            let lane = &mut lane;
            let Circulating {
                send,
                receive,
                raise,
                take,
                tickets: radio_tickets,
            } = lane.split(grant);
            let mut keeper = MaybeUninit::uninit();
            let mut end = radio::RadioEnd {
                commands: receive,
                ends: raise,
            };
            let mut controller = radio::ControllerEnd {
                commands: send,
                ends: take,
            };
            let mut level = radio::Level {
                keeper: Keeper::place(&mut keeper, live),
                mover: Mover::place(&mut mover),
                machine,
                lane: &mut end,
            };
            // Four passes of the level at an instant: when it wants its turn then.
            macro_rules! passes {
                ($now:expr) => {{
                    let mut others = radio::Others {
                        parties: Idle,
                        end: |_| {},
                        room: |_| {},
                    };
                    let (mut owed, mut until) = (Rest::Event, None);
                    for _ in 0..4 {
                        let served = radio::pass(
                            &mut level,
                            radio::Came::default(),
                            &mut *engine,
                            owed,
                            &mut at!($now),
                            &mut others,
                            &mut cx,
                        );
                        (owed, until) = (served.data, served.until);
                    }
                    until
                }};
            }
            let RadioTickets { asks, runs } = RadioTickets::of(radio_tickets);
            controller.send(RadioCommand::Run { asks, runs, on });
            let _: Option<Instant> = passes!(NOW);
            let Some(RadioEnded::Answer(asks, RadioAnswer::Started)) = controller.take() else {
                panic!("the radio runs");
            };

            let start = BssCommand::Start(bss_tickets.start, facts(), BssKeys::Open);
            let _ = engine.bss(start, &mut at!(NOW));
            let Some(BssEnd::Started(start, Starts::Started(_), _)) = engine.bss_ended(&mut port)
            else {
                panic!("the BSS started");
            };
            let target = Channel::ghz2_4(11, ChannelWidth::Mhz20).unwrap();
            let switch = BssSwitch {
                target: ApChannel::new(target, &ADVERTISEMENT).unwrap(),
                mode: ChannelSwitchMode::StopTransmitting,
                at: Instant::from_micros(2 * INTERVAL),
            };
            let _ = engine.bss(
                BssCommand::Switch(bss_tickets.switch, switch),
                &mut at!(NOW),
            );
            let Some(BssEnd::Switches(switch, Switches::At(announced))) =
                engine.bss_ended(&mut port)
            else {
                panic!("it is announced");
            };

            let begins = announced.begins();
            let late = begins.checked_add(Duration::from_millis(10)).unwrap();
            let bss = BssMove::new(announced, late, |to| permits(to.get()).ok_or(())).unwrap();
            controller.send(RadioCommand::Move(asks, Move::Bss(bss)));
            assert_eq!(passes!(NOW), Some(begins));
            for now in [Instant::from_micros(INTERVAL + 2), begins] {
                let _ = engine.due(&mut at!(now));
                let _ = engine.transmitted(&mut at!(now));
                assert!(controller.take().is_none(), "the radio stays until then");
            }
            let before = port.published().len();
            let _: Option<Instant> = passes!(begins);
            let Some(RadioEnded::Answer(
                asks,
                RadioAnswer::Moved {
                    next_beacon: Some(next),
                },
            )) = controller.take()
            else {
                panic!("the radio moved");
            };
            assert_eq!(PortRates::channel(&port), target);
            assert_eq!(port.published().len(), before);
            let _ = engine.due(&mut at!(next));
            let beacon = &port.published().last().unwrap().frames[0];
            assert_eq!(beacon[0], 0x80);
            assert!(beacon.windows(3).any(|element| element == [3, 1, 11]));
            controller.send(RadioCommand::Halt(asks));
            let _: Option<Instant> = passes!(next);
            let (Some(RadioEnded::RunOver(runs)), Some(RadioEnded::Answer(asks, _))) =
                (controller.take(), controller.take())
            else {
                panic!("the radio is stopped");
            };
            let _whole = Circulation::reunite(
                Ends {
                    send: controller.commands,
                    receive: end.commands,
                    take: controller.ends,
                },
                RadioTickets { asks, runs }.into_lane(),
            );
            (start, switch)
        }));
        let Poll::Ready((start, switch)) = moves.poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("the test waits for nothing");
        };

        let tickets = BssTickets {
            start,
            switch,
            group_key: bss_tickets.group_key,
            closes: bss_tickets.closes,
            ..bss_tickets
        };
        (tickets, clients, queries, watches)
    });
}
