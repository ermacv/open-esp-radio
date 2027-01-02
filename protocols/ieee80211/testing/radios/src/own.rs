//! An access point alone over its own lanes and the level of an image, with clients that speak and are heard.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::vec::Vec;

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::pin::pin;
use core::task::{Context, Waker};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_memory_hand_over::{Circulation, Ends, Scope, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, Channel, PhyRate, PortWake, RxMeta, Signal, StartFailure,
    TxPort,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterPolicy};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointAlone, AccessPointAsk, AccessPointParts, AccessPointPolicy, AccessPointRefused,
    AccessPointTold,
};
use oer_protocols_ieee80211_core_controller::permission::{Permission, kind};
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired, Roles};
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BssEndWord, BssTickets, BssWord, ClientEndWord, ClientWord, EngineData,
    EngineOfAccessPoint, FragmentContext, FrameEnd, InterfacePolicy, QueryWord, ReceivePolicy,
    Rest, Turn, WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, ApConfig, ApDrop, BssPermits, ClientRooms, ClientTickets,
};
use oer_protocols_ieee80211_core_roles_ap::policy::{ApPolicy, ApPolicyValues, GroupRenewal};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApClientLimit, ApProfile, ApSecurity};
use oer_protocols_ieee80211_core_roles_ap::security_policy::RsnOverriding;
use oer_protocols_ieee80211_core_roles_sta::machine::StaProfile;
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, OfClient};
use oer_protocols_ieee80211_runtime::controller::{Above, AccessPointLanes};
use oer_protocols_ieee80211_runtime::data::Came;
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::RolesLanes as _;
use oer_protocols_ieee80211_runtime::radio::{self, Others};
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS,
    MODEL_TX_BYTES, ModelBlock, ModelCaps, ModelLent, ModelMeta, ModelPort, Programmed,
};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::{Child, branded};

use crate::both::{
    ACCESS_POINT, CLIENTS, GROUP_RENEWAL, Lanes, MCS7, OWN_SSID, On, Tickets,
    access_point_configuration, channels, home, own_asks, own_ends, own_refused, own_told,
};
use crate::curve::{Curve, Owner, Right};
use crate::engine::{Behind, MSDU, Nobody, PASSES, Parties, Talks, Up, Woken};
use crate::ether::Keys;
use crate::network::{Air, Network, PMK, SSID, credential};
use crate::rules::{Asks, EndOf};
use crate::stand::{
    Act, Do, Installation, Level, Log, Pace, Plan, Pools, PortOn, Scripted, Shown, Stands,
    ToTakeDown, Told, UNITS, WINDOW, at_once, did, keys_of, leaked, ms, plays, port_on,
};

/// The clients and the group.
pub const PEERS: usize = CLIENTS + 1;
type Port<'id> = ModelPort<'id, AccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>;
type Engine<'e, 'id, 'b, 'c, 'q, 'w> = EngineOfAccessPoint<
    'e,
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
    WINDOW,
    Tickets<'b, 'c, 'q, 'w>,
>;
type Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w> = AccessPointAlone<
    'r,
    'p,
    'id,
    Lanes<'b, 'c, 'q, 'w>,
    ModelCaps,
    ModelMeta,
    Child<Installation<'id>, 0>,
    CLIENTS,
    1,
>;

struct Application<'id, T, P> {
    start: Option<Permission<'id, kind::Start>>,
    stop: Option<Permission<'id, kind::Stop>>,
    shutdown: Option<Permission<'id, kind::Shutdown>>,
    log: Log,
    curve: Curve<ResponderAsker>,
    retired: Option<Retired<'id, T, P, ToTakeDown>>,
    /// The network of the next Start.
    serves: ApProfile<CLIENTS>,
}

impl<'r, 'p, 'id, 'b, 'c, 'q, 'w, T, P> Scripted<'id, Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w>, T>
    for Application<'id, T, P>
{
    const TICKETS: usize = BSS_COMMANDS + 3 * CLIENTS;

    fn log(&mut self) -> &mut Log {
        &mut self.log
    }
    fn names(&mut self, _: StaProfile<ModelCaps>) {
        panic!("no station is there");
    }
    fn asks(order: &<Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w> as Roles<'id>>::Order) -> Asks {
        own_asks(order)
    }
    fn ends(ended: &<Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w> as Roles<'id>>::Ended) -> EndOf {
        own_ends(ended)
    }
}

impl<'r, 'p, 'id, 'b, 'c, 'q, 'w, T> Above<'id, Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w>, T, Infallible>
    for Application<'id, T, <Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w> as Roles<'id>>::Permits>
{
    type Down = ToTakeDown;

    fn command(
        &mut self,
        takes: impl FnOnce(
            Command<'id, AccessPointAsk<'_, 'id, CLIENTS>>,
        ) -> Result<(), AccessPointRefused<'id>>,
    ) -> Option<Result<(), AccessPointRefused<'id>>> {
        let command = match self.log.asks.front()? {
            Do::Start => Command::Role(AccessPointAsk::Start(self.start.take()?, &self.serves)),
            Do::Stop => Command::Role(AccessPointAsk::Stop(self.stop.take()?)),
            Do::ShutDown => Command::ShutDown(self.shutdown.take()?),
            other => panic!("{other:?} is no command"),
        };
        self.log.asks.pop_front();
        Some(takes(command))
    }
    fn refused(&mut self, refused: AccessPointRefused<'id>) {
        let told = own_refused(refused, &mut self.start, &mut self.stop);
        self.log.tells(Told::Own(told));
    }
    fn told(&mut self, told: AccessPointTold<'id, CLIENTS>) {
        if let AccessPointTold::Joined { security, .. } = &told {
            self.log.links.push(*security);
        }
        let told = own_told(told, self.log.now, &mut self.start, &mut self.stop);
        self.log.tells(Told::Own(told));
    }
    fn dropped(&mut self, _: ApDrop) {}
    fn compute(&mut self, asked: (Operation<'_, ResponderAsker>, Right<ResponderAsker>)) {
        self.log.computed = self.curve.compute(asked);
    }
    fn completion(&mut self) -> Option<(Completion<ResponderAsker>, Right<ResponderAsker>)> {
        if core::mem::take(&mut self.log.answers) {
            self.curve.goes_on();
        }
        self.log.computed = false;
        self.curve.completion()
    }
    fn take_down(&mut self, right: ToTakeDown) {
        self.log.take_down(right);
    }
    fn is_down(&mut self) -> Option<ToTakeDown> {
        self.log.down.take()
    }
    fn retired(
        &mut self,
        retired: Retired<
            'id,
            T,
            <Alone<'r, 'p, 'id, 'b, 'c, 'q, 'w> as Roles<'id>>::Permits,
            ToTakeDown,
        >,
    ) {
        home(&mut self.retired, retired);
        self.log.tells(Told::Retired);
    }
}

passes! {
    impl ['e, 'p, 'b, 'c, 'q, 'w, 'id] over
        Occupied<'e, Engine<'e, 'id, 'b, 'c, 'q, 'w>>,
        access_point::RadioEnd<'p, Scope<'b>, Scope<'c>, Scope<'q>, Scope<'w>, ModelBlock, ModelCaps, CLIENTS>;
    linked |engine| {
        let _ = engine;
        false
    }
}

/// Run `plan` from a stopped radio on, the network named, and say what it showed. Each lane is whole behind
/// a shutdown. The plan's level is the engine's, whatever it says.
pub fn shows(plan: &Plan<'_>) -> Shown {
    at_once(lives(plan, Talks::of(plan.talks)))
}

/// The same of a radio that may be on one air with another.
pub async fn lives(plan: &Plan<'_>, behind: impl Behind<PEERS>) -> Shown {
    lives_with(plan, behind, (Owner::Lives, GROUP_RENEWAL)).await
}

/// What the access point is made with, its group's keys changing by `group_renewal`.
fn renewing(talks: u8, group_renewal: GroupRenewal) -> ApConfig<ModelCaps> {
    let configuration = access_point_configuration(ACCESS_POINT, talks);
    let values = ApPolicyValues {
        group_renewal,
        ..*configuration.policy.values()
    };
    ApConfig {
        policy: ApPolicy::new(values).unwrap(),
        ..configuration
    }
}

/// The same, and what becomes of its curve engine's owner, and when its group's keys change.
pub async fn lives_with(
    plan: &Plan<'_>,
    behind: impl Behind<PEERS>,
    (owner, renewal): (Owner, GroupRenewal),
) -> Shown {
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
    let mut watch_lane =
        Circulation::<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>::new();
    let mut unit_lane = UnitLane::<ModelLent, ModelMeta, PEERS, UNITS>::new();
    let unit_lane = &mut unit_lane;
    let (bss_lane, client_lane, query_lane) = (&mut bss_lane, &mut client_lane, &mut query_lane);
    let watch_lane = &mut watch_lane;
    let test = pin!(left_as_it_stands::<AccessPointModel<CLIENTS>, _>(
        async |port_mint| {
            branded::<Pools, _>(async |mint, _grant| {
                let shown = generation(async |for_radio| {
                    generation(async |for_bss| {
                        generation(async |for_clients| {
                            generation(async |for_queries| {
                                generation(async |for_watches| {
                                    generation(async |for_units| {
                                        let mut radio_lane = radio::RadioLane::new();
 let radio_lane = &mut radio_lane;
let radio = radio_lane.split(for_radio);
                                        let units = unit_lane.split(for_units);
                                        let (bss, bss_up, bss_tickets) = split!(bss_lane, for_bss);
                                        let (clients, clients_up, client_tickets) =
                                            split!(client_lane, for_clients);
                                        let (queries, queries_up, query_tickets) =
                                            split!(query_lane, for_queries);
                                        let (watches, watches_up, watch_tickets) =
                                            split!(watch_lane, for_watches);
                                        let install = port_mint.into_pools();
                                        let mut port = Port::new(install.key, port_on(1));
                                        let mut lent =
                                            || port.lend_block().expect("so many are free");
                                        let blocks = core::array::from_fn(|_| lent());
                                        // The access point keeps its own.
                                        let free = port.buffers_free();

                                        let mut fragments = [const { FragmentContext::new() }; 3];
                                        let interface = || InterfacePolicy {
                                            bss: BssData::unknown(),
                                            rts: RtsThreshold::Off,
                                            agreements: BankShare::new(
                                                u8::try_from(MODEL_AGREEMENTS).unwrap(),
                                            ),
                                            rates: match plan.talks {
                                                0 => PhyRate::Legacy(LegacyRate::Ofdm24M),
                                                _ => PhyRate::Ht(MCS7),
                                            },
                                        };
                                        let address =
                                            IndividualAddress::new(Eui48::new(ACCESS_POINT))
                                                .unwrap();
                                        let mut place = MaybeUninit::uninit();
                                        let engine = Engine::place(
                                            &mut place,
                                            (oer_protocols_ieee80211_core_datapath::engine::OneShare, oer_protocols_ieee80211_core_datapath::engine::Lending { section: 4, left_free: 4 }),
                                            ReceivePolicy {
                                                late: Duration::from_millis(10),
                                                first: Duration::from_millis(60),
                                                gap: NonZeroDuration::constant::<100_000>(),
                                                reassembly: Duration::from_millis(500),
                                            },
                                            (address, interface()),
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
                                            lanes: access_point::RadioEnd {
                                                bss,
                                                clients,
                                                queries,
                                                watches,
                                            },
                                            up: Up::new(RadioUnits {
                                                desk: UnitDesk::new::<WINDOW, MODEL_PLACES>(
                                                    units.tickets,
                                                    Shares::constant::<2, 3, 4>(),
                                                ),
                                                units: units.send,
                                                read: units.take,
                                            }),
                                            engine,
                                            port: &mut port,
                                            parties: Parties::default(),
                                            network: behind,
                                            aggregates: 0,
                                            air: Air::new(plan.network, plan.spacing)
                                                .over(plan.ether.clone()),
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
                                        let (arbiter, _places) = Arbiter::<On, _>::place(
                                            &mut place,
                                            policy.beside(interval).unwrap(),
                                            authority,
                                        );
                                        let [_, network, own] = channels();
                                        // Another radio of ours looks for it on the station's channels.
                                        let (own, name) = match plan.ether {
                                            Some(_) => (network, SSID),
                                            None => (own, OWN_SSID),
                                        };
                                        let mut ap_room = MaybeUninit::uninit();
                                        let (engine, ask_access_point) = Curve::new(owner);
                                        let mut permits_place = MaybeUninit::uninit();
                                        let permits = AccessPointPermits::<
                                            Lanes<'_, '_, '_, '_>,
                                            ModelCaps,
                                            CLIENTS,
                                        >::place(
                                            &mut permits_place,
                                            BssPermits {
                                                tickets: BssTickets::of(bss_tickets),
                                                blocks,
                                                bss: leaked(),
                                                key: leaked(),
                                                curve: ask_access_point,
                                            },
                                            ClientTickets {
                                                words: client_tickets,
                                                queries: query_tickets,
                                                watches: watch_tickets,
                                            },
                                            ClientRooms {
                                                links: core::array::from_fn(|_| leaked()),
                                                keys: core::array::from_fn(|_| leaked()),
                                            },
                                        );
let access_point = AccessPoint::<
                                            Lanes<'_, '_, '_, '_>,
                                            _,
                                            CLIENTS,
                                            1,
                                        >::build(
                                            &mut ap_room,
                                            renewing(plan.talks, renewal),
                                            permits,
                                        );
                                        let roles = AccessPointParts {
                                            machine: access_point,
                                            policy: AccessPointPolicy {
                                                retry: plan.policy,
                                                on: own,
                                            },
                                        };
                                        let mut place = MaybeUninit::uninit();
                                        let (mut controller, permissions) = Controller::<
                                            Alone<'_, '_, '_, '_, '_, '_, '_>,
                                            _,
                                            _,
                                        >::place(
                                            &mut place,
                                            arbiter,
                                            roles,
                                            RadioTickets::of(radio.tickets),
                                            (plan.radio, ToTakeDown),
                                        );
                                        let mut radio_up = radio::ControllerEnd {
                                            commands: radio.send,
                                            ends: radio.take,
                                        };
                                        let mut access_point_up = access_point::ControllerEnd {
                                            bss: bss_up,
                                            clients: clients_up,
                                            queries: queries_up,
                                            watches: watches_up,
                                        };
                                        let mut units_up = ControllerUnits {
                                            units: units.receive,
                                            read: units.raise,
                                        };
                                        let Permissions { roles, shutdown } = permissions;
                                        let mut application = Application {
                                            start: Some(roles.start),
                                            stop: Some(roles.stop),
                                            shutdown: Some(shutdown),
                                            log: Log::new(),
                                            curve: engine,
                                            serves: ApProfile {
                                                ssid: Ssid::new(name).unwrap(),
                                                security: match plan.network {
                                                    Network::Open => ApSecurity::Open,
                                                    Network::Wpa2 => ApSecurity::Wpa2 {
                                                        pmk: Pmk::from_bytes(PMK),
                                                    },
                                                    is @ (Network::Wpa2AndWpa3
                                                    | Network::Overridden
                                                    | Network::TransitionOver) => {
                                                        ApSecurity::Wpa2AndWpa3 {
                                                            pmk: Pmk::from_bytes(PMK),
                                                            credential: credential(),
                                                            transition: if is
                                                                == Network::TransitionOver
                                                            {
                                                                PersonalTransition::Over
                                                            } else {
                                                                PersonalTransition::Unsaid
                                                            },
                                                            overriding: if is == Network::Overridden
                                                            {
                                                                RsnOverriding::With
                                                            } else {
                                                                RsnOverriding::Without
                                                            },
                                                        }
                                                    }
                                                    Network::Wpa3 => ApSecurity::Wpa3 {
                                                        credential: credential(),
                                                        transition: PersonalTransition::Unsaid,
                                                    },
                                                },
                                                dtim_period: DtimPeriod::new(1).unwrap(),
                                                limit: ApClientLimit::ALL,
},
                                            retired: None,
                                        };
                                        let mut lanes = AccessPointLanes {
                                            radio: &mut radio_up,
                                            access_point: &mut access_point_up,
                                            units: &mut units_up,
                                        };
                                        let (at, runs, seen) = plays(
                                            &mut controller,
                                            &mut lanes,
                                            &mut application,
                                            &mut level,
                                            plan,
                                        )
                                        .await;
                                        let stands = level.stands();
                                        let shown = Shown {
                                            told: application.log.told,
                                            failed: application.log.failed,
                                            at: application.log.at,
                                            links: application.log.links,
                                            runs,
                                            seen,
                                            cuts: at,
                                            linked: stands.linked,
                                            on: stands.on,
                                            wanted: false,
                                            opened: None,
                                            serves: stands.serves,
                                            said: level.air.said,
                                            aggregates: level.aggregates,
                                            keys: keys_of(
                                                &level.port.interface_state::<AccessPointRole>(),
                                            ),
                                            sent: level.air.sent,
                                            unheard: level.up.desk().unheard().strangers,
                                        };
                                        if let Some(retired) = application.retired {
                                            let Passes {
                                                lanes: access_point,
                                                mut up,
                                                port,
                                                ..
                                            } = level;
                                            up.take_read();
                                            assert!(up.desk().is_whole());
                                            assert_eq!(port.buffers_free(), free);
                                            let mut permits = retired.roles;
let own = permits.apart().unwrap();
                                            whole!(
                                                radio_end.commands,
                                                radio_up.commands,
                                                radio_up.ends,
                                                retired.radio.into_lane()
                                            );
                                            whole!(
                                                access_point.bss.commands,
                                                access_point_up.bss.commands,
                                                access_point_up.bss.ends,
                                                own.tickets.into_lane()
                                            );
                                            whole!(
                                                access_point.clients.commands,
                                                access_point_up.clients.commands,
                                                access_point_up.clients.ends,
                                                own.clients.words
                                            );
                                            whole!(
                                                access_point.queries.commands,
                                                access_point_up.queries.commands,
                                                access_point_up.queries.ends,
                                                own.clients.queries
                                            );
                                            whole!(
                                                access_point.watches.commands,
                                                access_point_up.watches.commands,
                                                access_point_up.watches.ends,
                                                own.clients.watches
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
    test.await
}
