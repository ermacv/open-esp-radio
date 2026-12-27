//! A station and an access point of one radio over the level of an image: the data engine of both and the
//! installation's machine over the reference model. The station's network is the test's; the access point has
//! no client.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_memory_hand_over::{Circulation, Ends, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, BssChannel, Channel, ChannelWidth, EdcaParameterSet, PhyRate,
    PortWake, RxMeta, Signal, StartFailure, Station as StationRole, SupportedEdca, TxPort,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicy};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointAsk, AccessPointParts, AccessPointPolicy, AccessPointRefused, AccessPointTold,
    Started,
};
use oer_protocols_ieee80211_core_controller::both::{Both, BothDropped, Each, Of};
use oer_protocols_ieee80211_core_controller::permission::{Permission, kind};
use oer_protocols_ieee80211_core_controller::station::{
    Connected, StationAsk, StationParts, StationPolicy, StationRefused, StationTold,
};
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired, Roles};
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BothAddresses, BssEndWord, BssTickets, BssWord, ClientEndWord, ClientWord,
    EndWord, EngineData, EngineOfBoth, FragmentContext, FrameEnd, GroupWindow, InterfacePolicy,
    Part, PeerPlace, QueryWord, ReceivePolicy, Rest, STATION_COMMANDS, StationWord, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{
    Keeper, RADIO_TICKETS, RadioEndWord, RadioTickets, RadioWord,
};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, AccessPointTypes, ApConfig, ClientPermits,
};
use oer_protocols_ieee80211_core_roles_ap::policy::{ApPolicy, ApPolicyValues};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApClientLimit, ApProfile, ApSecurity};

use oer_protocols_ieee80211_core_roles_sta::machine::{GroupCapacity, Station};
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::{
    anti_clogging::SaeTokenPeriod,
    responder::{ResponderAsker, SaePolicy},
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, LaneTickets, OfClient};
use oer_protocols_ieee80211_runtime::controller::{Above, BothLanes};
use oer_protocols_ieee80211_runtime::data::Came;
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::radio::{self, Others};
use oer_protocols_ieee80211_runtime::station::{self, StationTicket};
use oer_protocols_ieee80211_testing_model::{
    Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES,
    ModelBlock, ModelCaps, ModelLent, ModelMeta, ModelPort, Programmed, StationAccessPointModel,
};
use oer_protocols_ieee80211_wire::ap::profile::Advertisement;
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::branded;

use crate::engine::{MSDU, Nobody, PASSES, Parties, Up, Woken};
use crate::network::{Air, NETWORK_ON, Network, OWN};
use crate::stand::{
    Act, BEHIND_A_LINK, Do, Level, Log, Own, Pace, Plan, Pools, PortOn, Scripted, Shown, Stands,
    Told, Types, UNITS, WINDOW, configuration, leaked, ms, plays, port_on, profile, resources,
};

const CLIENTS: usize = 2;
/// The station's access point, the clients and the group.
const PEERS: usize = CLIENTS + 2;
const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
/// Our own network's channel without a station's link.
pub const OWN_ON: u8 = 11;

type On = BssChannel<ModelCaps>;
type Port<'id> =
    ModelPort<'id, StationAccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>;
type Tickets<'b, 'c, 'q> = LaneTickets<'b, 'c, 'q, CLIENTS>;
type Engine<'e, 'id, 's, 'b, 'c, 'q> = EngineOfBoth<
    'e,
    'id,
    Port<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
    StationTicket<'s>,
    Tickets<'b, 'c, 'q>,
>;
type StationPart<'e, 'id> = Part<
    'e,
    'id,
    Port<'id>,
    StationRole,
    OneRate,
    1,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MODEL_PLACES,
    WINDOW,
>;

struct Lanes<'b, 'c, 'q>(core::marker::PhantomData<Tickets<'b, 'c, 'q>>);

impl<'b, 'c, 'q> AccessPointTypes for Lanes<'b, 'c, 'q> {
    type Tickets = Tickets<'b, 'c, 'q>;
    type Block = ModelBlock;
}

type Two<'r, 'id, 's, 'b, 'c, 'q> =
    Both<'r, 'id, Types<'id, 's, ModelBlock>, Lanes<'b, 'c, 'q>, ModelCaps, CLIENTS, 1>;

const ADVERTISEMENT: Advertisement = {
    use oer_protocols_ieee80211_wire::ap::profile::{LegacyRates, WmmParameters};
    use oer_protocols_ieee80211_wire::extensions::wmm::{TxopLimit, Uapsd, WmmAcParameters};
    use oer_protocols_ieee80211_wire::ht::{HtCapabilityInfo, HtLocalCapabilities};
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let Some(wmm) = WmmParameters::new(4, Uapsd::NotSupported, [access; 4]) else {
        panic!("the parameters fit their fields");
    };
    let ht = HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0x0c, 0x10]), 3, 0xff, 1);
    let rates = LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    );
    let said = CapabilityInformation::from_bytes([0x21, 0x04]);
    match Advertisement::new(rates, ht, wmm, said) {
        Some(advertisement) => advertisement,
        None => panic!("privacy is not the hardware's"),
    }
};

const fn numbered(number: u8) -> Channel {
    match Channel::ghz2_4(number, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("a channel"),
    }
}

/// The station's two, and the one of our own network.
const fn channels() -> [On; 3] {
    let domain = &oer_protocols_radio_regulatory::TEST_DOMAIN;
    let channels = [numbered(1), numbered(NETWORK_ON), numbered(OWN_ON)];
    match BssChannel::all(domain, &ADVERTISEMENT, channels) {
        Ok(channels) => channels,
        Err(_) => panic!("the domain permits them"),
    }
}

static COUNTRY: BssCountry = BssChannel::country(&channels());

fn access_point_configuration() -> ApConfig<ModelCaps> {
    ApConfig {
        address: IndividualAddress::new(Eui48::new(ACCESS_POINT)).unwrap(),
        advertisement: ADVERTISEMENT,
        country: &COUNTRY,
        edca: SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT).unwrap(),
        policy: ApPolicy::new(ApPolicyValues {
            association: Duration::from_secs(15),
            handshake_first: Duration::from_millis(100),
            handshake_later: Duration::from_secs(1),
            handshake_repeats: Index::constant::<3>(),
            inactivity: Duration::from_secs(300),
            sleep: Duration::from_secs(3),
            frame: Duration::from_millis(500),
            answer: Duration::from_millis(4),
            group_window: GroupWindow::new(NonZeroU8::new(4).unwrap()),
            sae: SaePolicy {
                open: 2,
                kept: Duration::from_secs(15),
                token_period: SaeTokenPeriod::new(Duration::from_secs(60)).unwrap(),
            },
            sa_query: SaQueryNumbers {
                retry: Duration::from_millis(200),
                timeout: Duration::from_millis(1_024),
            },
        })
        .unwrap(),
    }
}

/// The application of both: a permission a kind, and its log.
struct Application<'id, T, P> {
    connect: Option<Permission<'id, kind::Connect>>,
    disconnect: Option<Permission<'id, kind::Disconnect>>,
    scan: Option<Permission<'id, kind::Scan>>,
    start: Option<Permission<'id, kind::Start>>,
    stop: Option<Permission<'id, kind::Stop>>,
    shutdown: Option<Permission<'id, kind::Shutdown>>,
    log: Log,
    retired: Option<Retired<'id, T, P>>,
}

impl<'r, 'id, 's, 'b, 'c, 'q, T, P> Scripted<'id, Two<'r, 'id, 's, 'b, 'c, 'q>, T>
    for Application<'id, T, P>
{
    fn log(&mut self) -> &mut Log {
        &mut self.log
    }
    fn names(
        controller: &mut Controller<'_, 'id, Two<'r, 'id, 's, 'b, 'c, 'q>, T>,
        ours: bool,
        network: Network,
    ) {
        let taken = controller.set_station_profile(profile(ours, network));
        assert!(taken.is_ok(), "the station rests between two attempts");
    }
}

fn home<T>(place: &mut Option<T>, permission: T) {
    assert!(place.replace(permission).is_none(), "it ends once");
}

impl<'r, 'id, 's, 'b, 'c, 'q, T> Above<'id, Two<'r, 'id, 's, 'b, 'c, 'q>, T, Infallible>
    for Application<'id, T, <Two<'r, 'id, 's, 'b, 'c, 'q> as Roles<'id>>::Permits>
{
    fn command(&mut self) -> Option<Command<'id, Of<StationAsk<'id>, AccessPointAsk<'id>>>> {
        let command = match self.log.asks.front()? {
            Do::Connect => Of::Station(StationAsk::Connect(self.connect.take()?)),
            Do::Disconnect => Of::Station(StationAsk::Disconnect(self.disconnect.take()?)),
            Do::Scan => Of::Station(StationAsk::Scan(self.scan.take()?)),
            Do::Start => Of::AccessPoint(AccessPointAsk::Start(self.start.take()?)),
            Do::Stop => Of::AccessPoint(AccessPointAsk::Stop(self.stop.take()?)),
            Do::ShutDown => {
                let permission = self.shutdown.take()?;
                self.log.asks.pop_front();
                return Some(Command::ShutDown(permission));
            }
            other => panic!("{other:?} is no command"),
        };
        self.log.asks.pop_front();
        Some(Command::Role(command))
    }
    fn refused(&mut self, refused: Of<StationRefused<'id>, AccessPointRefused<'id>>) {
        match refused {
            Of::Station(StationRefused { ask, why }) => {
                match ask {
                    StationAsk::Connect(permission) => home(&mut self.connect, permission),
                    StationAsk::Disconnect(permission) => home(&mut self.disconnect, permission),
                    StationAsk::Scan(permission) => home(&mut self.scan, permission),
                }
                self.log.tells(Told::Refused(why));
            }
            Of::AccessPoint(AccessPointRefused { ask, why }) => {
                match ask {
                    AccessPointAsk::Start(permission) => home(&mut self.start, permission),
                    AccessPointAsk::Stop(permission) => home(&mut self.stop, permission),
                }
                self.log.tells(Told::Own(Own::Refused(why)));
            }
        }
    }
    fn told(&mut self, told: Of<StationTold<'id>, AccessPointTold<'id, CLIENTS>>) {
        let now = self.log.now;
        let after = |again: Instant| again.saturating_duration_since(now);
        let told = match told {
            Of::Station(StationTold::Connected(permission, end)) => {
                home(&mut self.connect, permission);
                match end {
                    Connected::Linked(_) => Told::Linked,
                    Connected::GivenUp(why) => Told::GivenUp(why),
                    Connected::Replaced => Told::Replaced,
                }
            }
            Of::Station(StationTold::Disconnected(permission)) => {
                home(&mut self.disconnect, permission);
                Told::Disconnected
            }
            Of::Station(StationTold::Scanned(permission, why)) => {
                home(&mut self.scan, permission);
                Told::Scanned {
                    whole: why.is_none(),
                }
            }
            Of::Station(StationTold::Linked(_)) => Told::LinkedAgain,
            Of::Station(StationTold::Interrupted { again, .. }) => Told::Interrupted {
                after: after(again),
            },
            Of::Station(StationTold::Down { .. }) => Told::Down,
            Of::AccessPoint(told) => Told::Own(match told {
                AccessPointTold::Started(permission, end) => {
                    home(&mut self.start, permission);
                    match end {
                        Started::Serves(on) => Own::Serves(on.number()),
                        Started::GivenUp(why) => Own::GivenUp(why),
                        Started::Replaced => Own::Replaced,
                    }
                }
                AccessPointTold::Stopped(permission) => {
                    home(&mut self.stop, permission);
                    Own::Stopped
                }
                AccessPointTold::Serves(on) => Own::ServesAgain(on.number()),
                AccessPointTold::Interrupted { again, .. } => Own::Interrupted {
                    after: after(again),
                },
                AccessPointTold::GivesWay => Own::GivesWay,
                AccessPointTold::Down { .. } => Own::Down,
                AccessPointTold::Joined { .. } | AccessPointTold::Left { .. } => {
                    panic!("no client is there")
                }
            }),
        };
        self.log.tells(told);
    }
    fn dropped(&mut self, _: BothDropped<Infallible>) {}
    fn compute(&mut self, _: Of<Operation<'_, StationAsker>, Operation<'_, ResponderAsker>>) {
        panic!("an open network asks for no curve");
    }
    fn completion(&mut self) -> Option<Of<Completion<StationAsker>, Completion<ResponderAsker>>> {
        None
    }
    fn retired(
        &mut self,
        retired: Retired<'id, T, <Two<'r, 'id, 's, 'b, 'c, 'q> as Roles<'id>>::Permits>,
    ) {
        home(&mut self.retired, retired);
        self.log.tells(Told::Retired);
    }
}

/// The level, a pass at a time.
struct Passes<'a, 'e, 'p, 'r, 's, 'b, 'c, 'q, 'u, 'id> {
    radio: radio::Level<'a, 'p, 'r, 'id, Port<'id>>,
    station: station::RadioEnd<'p, 's, ModelBlock, ModelCaps>,
    access_point: access_point::RadioEnd<'p, 'b, 'c, 'q, ModelBlock, ModelCaps, CLIENTS>,
    up: Up<'p, 'u, PEERS>,
    engine: Occupied<'e, Engine<'e, 'id, 's, 'b, 'c, 'q>>,
    port: &'a mut Port<'id>,
    parties: Parties,
    air: Air,
    owed: Rest,
    until: Option<Instant>,
    now: Instant,
    woken: Arc<Woken>,
    acted: bool,
}

impl Passes<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    fn on(&mut self) -> Option<Channel> {
        let EngineData::Flowing(_) = self.engine.data() else {
            return None;
        };
        let record = self.port.record().iter().rev();
        record.copied().find_map(|programmed| match programmed {
            Programmed::Channel(channel) => Some(channel),
            _ => None,
        })
    }

    fn lands(&mut self, frame: &[u8]) {
        if let Some(on) = self.on() {
            self.port.land(frame, RxMeta::unavailable(on));
        }
    }

    fn pass(&mut self) -> bool {
        self.port.set_clock(self.now);
        self.up.units.take_read();
        self.woken.0.store(false, Ordering::SeqCst);
        let waker = Waker::from(Arc::clone(&self.woken));
        let cx = &mut Context::from_waker(&waker);
        let came = radio::Came {
            data: Came::poll(self.port, &mut Nobody, cx, self.now),
            network_stopped: core::mem::take(&mut self.parties.network_stopped),
        };
        let mut turn = Turn::<Port<'_>, (Nobody, (), Up<'_, '_, PEERS>, Nobody)> {
            port: self.port,
            network: &mut Nobody,
            events: &mut (),
            told: &mut self.up,
            draws: &mut Nobody,
            now: self.now,
        };
        let owed =
            station::take_commands(&mut self.engine, &mut self.station, self.owed, &mut turn);
        let owed =
            access_point::take_commands(&mut self.engine, &mut self.access_point, owed, &mut turn);
        let mut others = Others {
            parties: &mut self.parties,
            end: |_| {},
            room: |_| {},
        };
        let served = radio::pass(
            &mut self.radio,
            came,
            &mut *self.engine,
            owed,
            &mut turn,
            &mut others,
            cx,
        );
        let station =
            station::give_ends(&mut self.engine, &mut self.station, served.data, &mut turn);
        let access_point = access_point::give_ends(
            &mut self.engine,
            &mut self.access_point,
            station.data,
            &mut turn,
        );
        self.owed = access_point.data;
        self.until = served.until;
        let gave = core::mem::take(&mut self.up.gave);
        let mut acted = came != radio::Came::default()
            || [
                served.controller,
                station.station,
                access_point.access_point,
                gave,
            ]
            .into_iter()
            .any(Signal::is_raised)
            || self.owed == Rest::Round
            || self.parties.network_stopped.is_raised()
            || self.woken.0.load(Ordering::SeqCst);
        let went = core::mem::take(self.port.published_mut());
        for frame in went.iter().flat_map(|publication| &publication.frames) {
            acted = true;
            let Some(on) = self.on() else { continue };
            let ours = frame.get(10..16) == Some(&OWN[..]);
            if ours && let Some(answer) = self.air.hears(self.now, on, frame) {
                self.lands(&answer);
            }
        }
        if let Some(message) = self.air.due(self.now) {
            acted = true;
            self.lands(&message);
        }
        acted
    }
}

impl Level for Passes<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    fn acts(&mut self, act: Act) {
        if act == Act::Stops {
            self.port.raise(Anomaly::MacFatal);
        }
        self.acted |= self.pass();
    }

    fn serves(&mut self, pace: Pace) -> bool {
        let mut acted = core::mem::take(&mut self.acted);
        if pace == Pace::One {
            return self.pass() || acted;
        }
        let mut quiet = 0;
        for _ in 0..PASSES {
            if self.pass() {
                (acted, quiet) = (true, 0);
            } else {
                quiet += 1;
            }
            if quiet == 2 {
                return acted;
            }
        }
        panic!("pass after pass");
    }

    fn until(&mut self) -> Option<Instant> {
        let of = [
            self.until,
            self.engine.deadline(),
            self.port.deadline(),
            self.air.deadline(),
        ];
        of.into_iter().flatten().min()
    }

    fn is_now(&mut self, now: Instant) {
        self.now = now;
    }

    fn fails_the_next_start(&mut self) {
        self.port.fail_start(StartFailure::Channel);
    }

    fn air(&mut self) -> &mut Air {
        &mut self.air
    }

    fn farewell(&mut self) {
        let farewell = self.air.farewell();
        self.lands(&farewell);
    }

    fn stands(&mut self) -> Stands {
        let on = matches!(self.engine.data(), EngineData::Flowing(_));
        let part = self.engine.interface::<StationPart<'_, '_>>();
        let linked =
            part.is_some_and(|mut part| matches!(part.access_point(), PeerPlace::Linked(_)));
        let state = self.port.interface_state::<AccessPointRole>();
        Stands {
            on,
            linked,
            serves: state.tsf.is_some(),
            opened: None,
        }
    }
}

/// The two ends of a lane and its tickets: `$lane` split by `$grant`.
macro_rules! split {
    ($lane:expr, $grant:expr) => {{
        let whole = $lane.split($grant);
        (
            access_point::Receives {
                commands: whole.receive,
                ends: whole.raise,
            },
            access_point::Sends {
                commands: whole.send,
                ends: whole.take,
            },
            whole.tickets,
        )
    }};
}

/// A lane whole again.
macro_rules! whole {
    ($receive:expr, $send:expr, $take:expr, $tickets:expr) => {
        let _whole = Circulation::reunite(
            Ends {
                send: $send,
                receive: $receive,
                take: $take,
            },
            $tickets,
        );
    };
}

/// Run `plan` from a stopped radio on, both networks named, and say what it showed. Each lane is whole behind
/// a shutdown. The plan's level is the engine's, whatever it says.
pub fn shows(plan: &Plan<'_>) -> Shown {
    let mut radio_lane = Circulation::<RadioWord<PortOn>, RadioEndWord, RADIO_TICKETS>::new();
    let mut station_lane = Circulation::<
        StationWord<ModelBlock, ModelCaps>,
        EndWord<ModelBlock, ModelCaps>,
        STATION_COMMANDS,
    >::new();
    let mut bss_lane = Circulation::<
        BssWord<ModelBlock, ModelCaps, CLIENTS>,
        BssEndWord<ModelBlock, ModelCaps>,
        BSS_COMMANDS,
    >::new();
    let mut client_lane = Circulation::<
        OfClient<ClientWord, CLIENTS>,
        OfClient<ClientEndWord, CLIENTS>,
        CLIENTS,
    >::new();
    let mut query_lane =
        Circulation::<OfClient<QueryWord, CLIENTS>, OfClient<FrameEnd, CLIENTS>, CLIENTS>::new();
    let mut unit_lane = UnitLane::<ModelLent, ModelMeta, PEERS, UNITS>::new();
    let (radio_lane, station_lane, unit_lane) =
        (&mut radio_lane, &mut station_lane, &mut unit_lane);
    let (bss_lane, client_lane, query_lane) = (&mut bss_lane, &mut client_lane, &mut query_lane);
    let test = pin!(left_as_it_stands::<StationAccessPointModel<CLIENTS>, _>(
        async |port_mint| {
            branded::<Pools, _>(async |mint, _grant| {
                let shown = generation(async |for_radio| {
                    generation(async |for_station| {
                        generation(async |for_bss| {
                            generation(async |for_clients| {
                                generation(async |for_queries| {
                                    generation(async |for_units| {
                                        let radio = radio_lane.split(for_radio);
                                        let station = station_lane.split(for_station);
                                        let units = unit_lane.split(for_units);
                                        let (bss, bss_up, bss_tickets) = split!(bss_lane, for_bss);
                                        let (clients, clients_up, [first, second]) =
                                            split!(client_lane, for_clients);
                                        let (queries, queries_up, [asks_first, asks_second]) =
                                            split!(query_lane, for_queries);
                                        let install = port_mint.into_pools();
                                        let mut port = Port::new(install.key, port_on(1));
                                        let free = port.buffers_free();
                                        let mut lent =
                                            || port.lend_block().expect("so many are free");
                                        let block = lent();
                                        let blocks = core::array::from_fn(|_| lent());

                                        let mut fragments = [const { FragmentContext::new() }; 3];
                                        let interface = || InterfacePolicy {
                                            bss: BssData::unknown(),
                                            rts: RtsThreshold::Off,
                                            agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                                            rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                                        };
                                        let [own, access_point] = [OWN, ACCESS_POINT]
                                            .map(|own| IndividualAddress::new(Eui48::new(own)));
                                        let addresses =
                                            BothAddresses::new(own.unwrap(), access_point.unwrap())
                                                .unwrap();
                                        let mut place = MaybeUninit::uninit();
                                        let engine = Engine::place(
                                            &mut place,
                                            4,
                                            ReceivePolicy {
                                                late: Duration::from_millis(10),
                                                first: Duration::from_millis(60),
                                                gap: Duration::from_millis(100),
                                                reassembly: Duration::from_millis(500),
                                            },
                                            (addresses, interface(), interface()),
                                            install.data,
                                            install.gate,
                                            &mut fragments,
                                        );
                                        let (mut machine, mut mover) =
                                            (MaybeUninit::uninit(), MaybeUninit::uninit());
                                        let (machine, live) = MachineOf::<Port<'_>>::place(
                                            &mut machine,
                                            install.stopped,
                                            install.right,
                                        );
                                        let mut keeper = MaybeUninit::uninit();
                                        let mut radio_end = radio::RadioEnd {
                                            commands: radio.receive,
                                            ends: radio.raise,
                                        };
                                        let mut level = Passes {
                                            radio: radio::Level {
                                                keeper: Keeper::place(&mut keeper, live),
                                                mover: Mover::<PortOn>::place(&mut mover),
                                                machine,
                                                lane: &mut radio_end,
                                            },
                                            station: station::RadioEnd {
                                                commands: station.receive,
                                                ends: station.raise,
                                            },
                                            access_point: access_point::RadioEnd {
                                                bss,
                                                clients,
                                                queries,
                                            },
                                            up: Up {
                                                units: RadioUnits {
                                                    desk: UnitDesk::new::<WINDOW, MODEL_PLACES>(
                                                        units.tickets,
                                                        Shares::constant::<4, 4, 4>(),
                                                    ),
                                                    units: units.send,
                                                    read: units.take,
                                                },
                                                gave: Signal::Quiet,
                                            },
                                            engine,
                                            port: &mut port,
                                            parties: Parties::default(),
                                            air: Air::new(plan.network, plan.spacing),
                                            owed: Rest::Event,
                                            until: None,
                                            now: Instant::from_micros(0),
                                            woken: Arc::default(),
                                            acted: false,
                                        };

                                        let (authority, ()) = mint.into_pools();
                                        let policy = ArbiterPolicy {
                                            absence: ms(20),
                                            quiet: Duration::ZERO,
                                            lead: Duration::ZERO,
                                            ..ArbiterPolicy::DEFAULT
                                        };
                                        let interval =
                                            BeaconInterval::new(TimeUnits::new(100)).unwrap();
                                        let mut place = MaybeUninit::uninit();
                                        let (arbiter, places) = Arbiter::<On, _>::place(
                                            &mut place,
                                            policy.beside(interval).unwrap(),
                                            authority,
                                        );
                                        let [one, network, own] = channels();
                                        let (mut room, mut ap_room) =
                                            (MaybeUninit::uninit(), MaybeUninit::uninit());
                                        let (machine, credits) = Station::build(
                                            &mut room,
                                            configuration([one, network]),
                                            resources(places, station.tickets, block),
                                            GroupCapacity::<2>::new(),
                                        );
                                        let of_client = |word, query| ClientPermits {
                                            word,
                                            query,
                                            link: leaked(),
                                            key: leaked(),
                                        };
                                        let permits = AccessPointPermits::<
                                            Lanes<'_, '_, '_>,
                                            ModelCaps,
                                            CLIENTS,
                                        > {
                                            tickets: BssTickets::of(bss_tickets),
                                            blocks,
                                            bss: leaked(),
                                            key: leaked(),
                                            clients: [
                                                of_client(first, asks_first),
                                                of_client(second, asks_second),
                                            ],
                                        };
                                        let access_point =
                                            AccessPoint::<Lanes<'_, '_, '_>, _, CLIENTS, 1>::build(
                                                &mut ap_room,
                                                access_point_configuration(),
                                                permits,
                                            );
                                        let roles = Each {
                                            station: StationParts {
                                                machine,
                                                credits,
                                                policy: StationPolicy {
                                                    retry: plan.policy,
                                                    behind_a_link: BEHIND_A_LINK,
                                                },
                                            },
                                            access_point: AccessPointParts {
                                                machine: access_point,
                                                policy: AccessPointPolicy {
                                                    retry: plan.policy,
                                                    on: own,
                                                },
                                            },
                                        };
                                        let mut place = MaybeUninit::uninit();
                                        let (mut controller, permissions) =
                                            Controller::<Two<'_, '_, '_, '_, '_, '_>, _>::place(
                                                &mut place,
                                                arbiter,
                                                roles,
                                                RadioTickets::of(radio.tickets),
                                            );
                                        let mut radio_up = radio::ControllerEnd {
                                            commands: radio.send,
                                            ends: radio.take,
                                        };
                                        let mut station_up = station::ControllerEnd {
                                            commands: station.send,
                                            ends: station.take,
                                        };
                                        let mut access_point_up = access_point::ControllerEnd {
                                            bss: bss_up,
                                            clients: clients_up,
                                            queries: queries_up,
                                        };
                                        let mut units_up = ControllerUnits {
                                            units: units.receive,
                                            read: units.raise,
                                        };
                                        let Permissions { roles, shutdown } = permissions;
                                        let mut application = Application {
                                            connect: Some(roles.station.connect),
                                            disconnect: Some(roles.station.disconnect),
                                            scan: Some(roles.station.scan),
                                            start: Some(roles.access_point.start),
                                            stop: Some(roles.access_point.stop),
                                            shutdown: Some(shutdown),
                                            log: Log::new(),
                                            retired: None,
                                        };
                                        controller
                                            .set_access_point_profile(&ApProfile {
                                                ssid: Ssid::new(b"ours").unwrap(),
                                                security: ApSecurity::Open,
                                                dtim_period: DtimPeriod::new(1).unwrap(),
                                                limit: ApClientLimit::ALL,
                                            })
                                            .unwrap();
                                        let named = controller
                                            .set_station_profile(profile(true, plan.network));
                                        assert!(named.is_ok());
                                        let mut lanes = BothLanes {
                                            radio: &mut radio_up,
                                            station: &mut station_up,
                                            access_point: &mut access_point_up,
                                            units: &mut units_up,
                                        };
                                        let (at, runs) = plays(
                                            &mut controller,
                                            &mut lanes,
                                            &mut application,
                                            &mut level,
                                            plan,
                                        );
                                        let stands = level.stands();
                                        let shown = Shown {
                                            told: application.log.told,
                                            at: application.log.at,
                                            runs,
                                            cuts: at,
                                            linked: stands.linked,
                                            on: stands.on,
                                            wanted: false,
                                            opened: None,
                                            serves: stands.serves,
                                            said: level.air.said,
                                        };
                                        if let Some(retired) = application.retired {
                                            let Passes {
                                                station,
                                                access_point,
                                                mut up,
                                                port,
                                                ..
                                            } = level;
                                            up.units.take_read();
                                            assert!(up.units.desk.is_whole());
                                            assert_eq!(port.buffers_free(), free);
                                            let Each {
                                                station: left,
                                                access_point: own,
                                            } = retired.roles;
                                            whole!(
                                                radio_end.commands,
                                                radio_up.commands,
                                                radio_up.ends,
                                                retired.radio.into_lane()
                                            );
                                            whole!(
                                                station.commands,
                                                station_up.commands,
                                                station_up.ends,
                                                left.tickets.into_lane()
                                            );
                                            whole!(
                                                access_point.bss.commands,
                                                access_point_up.bss.commands,
                                                access_point_up.bss.ends,
                                                own.tickets.into_lane()
                                            );
                                            let [one, two] = own.clients;
                                            whole!(
                                                access_point.clients.commands,
                                                access_point_up.clients.commands,
                                                access_point_up.clients.ends,
                                                [one.word, two.word]
                                            );
                                            whole!(
                                                access_point.queries.commands,
                                                access_point_up.queries.commands,
                                                access_point_up.queries.ends,
                                                [one.query, two.query]
                                            );
                                        }
                                        shown
                                    })
                                    .await
                                })
                                .await
                            })
                            .await
                        })
                        .await
                    })
                    .await
                })
                .await;
                (((), ()), shown)
            })
            .await
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(shown) = Future::poll(test, &mut cx) else {
        panic!("the test waits for nothing");
    };
    shown
}
