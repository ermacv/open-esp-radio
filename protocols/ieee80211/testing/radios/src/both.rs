//! A station and an access point of one radio over the level of an image: the data engine of both and the
//! installation's machine over the reference model. The station's network is the test's; the access point has
//! no client.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::vec::Vec;

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::pin::pin;
use core::task::{Context, Waker};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_memory_hand_over::{Circulation, Ends, Scope, generation};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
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
    AccessPointAsk, AccessPointEnded, AccessPointOrder, AccessPointParts, AccessPointPolicy,
    AccessPointRefused, AccessPointTold, Started,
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
    Part, PeerPlace, QueryWord, ReceivePolicy, Rest, STATION_COMMANDS, StationWord, Surrounds,
    Turn, WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::TxList;
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, AccessPointTypes, ApConfig, BssPermits, ClientRooms,
    ClientTickets,
};
use oer_protocols_ieee80211_core_roles_ap::policy::{ApPolicy, ApPolicyValues, ClientAgreements};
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
use oer_protocols_ieee80211_runtime::level::{EndsGiven, RolesLanes};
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
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::branded;

use crate::curve::{Curve, Owner, Right};
use crate::engine::{Behind, MSDU, Nobody, PASSES, Parties, Talks, Up, Woken};
use crate::network::{Air, NETWORK_ON, Network, OWN};
use crate::rules::{Asks, EndOf};
use crate::stand::{
    AGREEMENTS, Act, BEHIND_A_LINK, Do, Level, Log, Own, Pace, Plan, Pools, PortOn, Scripted,
    Shown, Stands, ToTakeDown, Told, Types, UNITS, WINDOW, at_once, configuration, did, keys_of,
    leaked, ms, plays, port_on, profile, resources, station_asks, station_ends,
};

pub const CLIENTS: usize = 2;
/// The station's access point, the clients and the group.
pub const PEERS: usize = CLIENTS + 2;
pub const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
const ANOTHER: [u8; 6] = [2, 0, 0, 0, 0, 0x98];
/// The rate of a station whose data goes in aggregates.
pub const MCS7: HtRate = {
    let mcs = HtMcs::new(7).unwrap();
    HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Normal).unwrap()
};
/// Our own network's name.
pub const OWN_SSID: &[u8] = b"ours";
/// Our own network's channel without a station's link.
pub const OWN_ON: u8 = 11;

pub type On = BssChannel<ModelCaps>;
type Port<'id> =
    ModelPort<'id, StationAccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>;
pub type Tickets<'b, 'c, 'q, 'w> = LaneTickets<Scope<'b>, Scope<'c>, Scope<'q>, Scope<'w>, CLIENTS>;
type Engine<'e, 'id, 's, 'b, 'c, 'q, 'w> = EngineOfBoth<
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
    StationTicket<Scope<'s>>,
    Tickets<'b, 'c, 'q, 'w>,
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

pub struct Lanes<'b, 'c, 'q, 'w>(core::marker::PhantomData<Tickets<'b, 'c, 'q, 'w>>);

/// What the engines of both are asked, and what they answer, each with its asker's right.
type Asked<'a> = Of<
    (Operation<'a, StationAsker>, Right<StationAsker>),
    (Operation<'a, ResponderAsker>, Right<ResponderAsker>),
>;
type Computed = Of<
    (Completion<StationAsker>, Right<StationAsker>),
    (Completion<ResponderAsker>, Right<ResponderAsker>),
>;

impl<'b, 'c, 'q, 'w> AccessPointTypes for Lanes<'b, 'c, 'q, 'w> {
    type Curve = Right<ResponderAsker>;
    type Tickets = Tickets<'b, 'c, 'q, 'w>;
    type Block = ModelBlock;
}

type Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w> =
    Both<'r, 'p, 'id, Types<'id, 's, ModelBlock>, Lanes<'b, 'c, 'q, 'w>, ModelCaps, CLIENTS, 1>;

const ADVERTISEMENT: Advertisement = {
    use oer_protocols_ieee80211_wire::ap::profile::LegacyRates;
    use oer_protocols_ieee80211_wire::extensions::wmm::{
        TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet,
    };
    use oer_protocols_ieee80211_wire::ht::{
        HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities,
    };
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let wmm = WmmParameterSet::new(U8::constant::<4>(), Uapsd::NotSupported, [access; 4]);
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

const fn numbered(number: u8) -> Channel {
    match Channel::ghz2_4(number, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("a channel"),
    }
}

/// The station's two, and the one of our own network.
pub const fn channels() -> [On; 3] {
    let domain = &oer_protocols_radio_regulatory::TEST_DOMAIN;
    let channels = [numbered(1), numbered(NETWORK_ON), numbered(OWN_ON)];
    match BssChannel::all(domain, &ADVERTISEMENT, channels) {
        Ok(channels) => channels,
        Err(_) => panic!("the domain permits them"),
    }
}

static COUNTRY: BssCountry = BssChannel::country(&channels());

pub fn access_point_configuration(address: [u8; 6], talks: u8) -> ApConfig<ModelCaps> {
    ApConfig {
        address: IndividualAddress::new(Eui48::new(address)).unwrap(),
        advertisement: ADVERTISEMENT,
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
            group_window: GroupWindow::new(NonZeroU8::new(4).unwrap()),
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
            agreements: match talks {
                0 => ClientAgreements::Nothing,
                _ => ClientAgreements::By(&AGREEMENTS),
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
    /// The engine of the station's role, and that of the access point's.
    curve: (Curve<StationAsker>, Curve<ResponderAsker>),
    retired: Option<Retired<'id, T, P, ToTakeDown>>,
}

impl<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w, T, P> Scripted<'id, Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w>, T>
    for Application<'id, T, P>
{
    const TICKETS: usize = STATION_COMMANDS + BSS_COMMANDS + 3 * CLIENTS;

    fn log(&mut self) -> &mut Log {
        &mut self.log
    }
    fn names(
        controller: &mut Controller<'_, 'id, Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w>, T, ToTakeDown>,
        ours: bool,
        network: Network,
    ) {
        let taken = controller.set_station_profile(profile(ours, network, 0));
        assert!(taken.is_ok(), "the station rests between two attempts");
    }
    fn asks(order: &<Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w> as Roles<'id>>::Order) -> Asks {
        match order {
            Of::Station(order) => station_asks(order),
            Of::AccessPoint(order) => own_asks(order),
        }
    }
    fn ends(ended: &<Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w> as Roles<'id>>::Ended) -> EndOf {
        match ended {
            Of::Station(ended) => station_ends(ended),
            Of::AccessPoint(ended) => own_ends(ended),
        }
    }
}

/// What the rules look at of an access point's command.
pub fn own_asks<T: AccessPointTypes, K>(order: &AccessPointOrder<T, K, CLIENTS>) -> Asks {
    match order {
        AccessPointOrder::Watch(_) => Asks::WatchesAClient,
        AccessPointOrder::Bss(_) | AccessPointOrder::Client(_) | AccessPointOrder::Query(_) => {
            Asks::Another
        }
    }
}

/// The same of its end.
pub fn own_ends<T: AccessPointTypes, K>(ended: &AccessPointEnded<T, K, CLIENTS>) -> EndOf {
    match ended {
        AccessPointEnded::Watch(_) => EndOf::WatchedAClient,
        AccessPointEnded::Bss(_) | AccessPointEnded::Client(_) | AccessPointEnded::Query(_) => {
            EndOf::Another
        }
    }
}

pub fn home<T>(place: &mut Option<T>, permission: T) {
    assert!(place.replace(permission).is_none(), "it ends once");
}

/// What the application was told of its own network, whose permissions go home to `start` and `stop`.
pub fn own_told<'id>(
    told: AccessPointTold<'id, CLIENTS>,
    now: Instant,
    start: &mut Option<Permission<'id, kind::Start>>,
    stop: &mut Option<Permission<'id, kind::Stop>>,
) -> Own {
    match told {
        AccessPointTold::Started(permission, end) => {
            home(start, permission);
            match end {
                Started::Serves(on) => Own::Serves(on.number()),
                Started::GivenUp(why) => Own::GivenUp(why),
                Started::Replaced => Own::Replaced,
            }
        }
        AccessPointTold::Stopped(permission) => {
            home(stop, permission);
            Own::Stopped
        }
        AccessPointTold::Serves(on) => Own::ServesAgain(on.number()),
        AccessPointTold::Interrupted { again, .. } => Own::Interrupted {
            after: again.saturating_duration_since(now),
        },
        AccessPointTold::GivesWay => Own::GivesWay,
        AccessPointTold::Down { .. } => Own::Down,
        AccessPointTold::Joined { address, .. } => Own::Joined(address.get().octets()[5]),
        AccessPointTold::Left { address, .. } => Own::Left(address.get().octets()[5]),
    }
}

/// The same of a command that was not taken.
pub fn own_refused<'id>(
    AccessPointRefused { ask, why }: AccessPointRefused<'id>,
    start: &mut Option<Permission<'id, kind::Start>>,
    stop: &mut Option<Permission<'id, kind::Stop>>,
) -> Own {
    match ask {
        AccessPointAsk::Start(permission) => home(start, permission),
        AccessPointAsk::Stop(permission) => home(stop, permission),
    }
    Own::Refused(why)
}

impl<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w, T>
    Above<'id, Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w>, T, Infallible>
    for Application<'id, T, <Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w> as Roles<'id>>::Permits>
{
    type Down = ToTakeDown;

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
            Of::AccessPoint(refused) => {
                let told = own_refused(refused, &mut self.start, &mut self.stop);
                self.log.tells(Told::Own(told));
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
                    Connected::Linked(link) => {
                        self.log.links.push(link.security);
                        Told::Linked
                    }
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
            Of::Station(StationTold::TransitionOver) => Told::TransitionOver,
            Of::Station(StationTold::Beacons(beacons)) => Told::Beacons(beacons),
            Of::Station(StationTold::Interrupted { again, .. }) => Told::Interrupted {
                after: after(again),
            },
            Of::Station(StationTold::Down { .. }) => Told::Down,
            Of::Station(StationTold::Failed { why, .. }) => return self.log.failed.push(why),
            Of::AccessPoint(told) => {
                Told::Own(own_told(told, now, &mut self.start, &mut self.stop))
            }
        };
        self.log.tells(told);
    }
    fn dropped(&mut self, _: BothDropped<Infallible>) {}
    fn compute(&mut self, asked: Asked<'_>) {
        let (station, access_point) = &mut self.curve;
        self.log.computed |= match asked {
            Of::Station(asked) => station.compute(asked),
            Of::AccessPoint(asked) => access_point.compute(asked),
        };
    }
    fn completion(&mut self) -> Option<Computed> {
        let (station, access_point) = &mut self.curve;
        if core::mem::take(&mut self.log.answers) {
            station.goes_on();
            access_point.goes_on();
        }
        let station = station.completion().map(Of::Station);
        let came = station.or_else(|| access_point.completion().map(Of::AccessPoint));
        // The other's may be there still.
        self.log.computed = came.is_some();
        came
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
            <Two<'r, 'p, 'id, 's, 'b, 'c, 'q, 'w> as Roles<'id>>::Permits,
            ToTakeDown,
        >,
    ) {
        home(&mut self.retired, retired);
        self.log.tells(Told::Retired);
    }
}

/// The radio's ends of the roles' lanes.
struct Ours<'p, 's, 'b, 'c, 'q, 'w> {
    station: station::RadioEnd<'p, Scope<'s>, ModelBlock, ModelCaps>,
    access_point: access_point::RadioEnd<
        'p,
        Scope<'b>,
        Scope<'c>,
        Scope<'q>,
        Scope<'w>,
        ModelBlock,
        ModelCaps,
        CLIENTS,
    >,
}

impl<'e, 'id, 's, 'b, 'c, 'q, 'w, X> RolesLanes<Engine<'e, 'id, 's, 'b, 'c, 'q, 'w>, Port<'id>, X>
    for Ours<'_, 's, 'b, 'c, 'q, 'w>
where
    X: Surrounds<'id, Port<'id>, PEERS, MSDU>,
{
    fn take_commands(
        &mut self,
        engine: &mut Engine<'e, 'id, 's, 'b, 'c, 'q, 'w>,
        owed: Rest,
        turn: &mut Turn<'_, Port<'id>, X>,
    ) -> Rest {
        let owed = self.station.take_commands(engine, owed, turn);
        self.access_point.take_commands(engine, owed, turn)
    }

    fn give_ends(
        &mut self,
        engine: &mut Engine<'e, 'id, 's, 'b, 'c, 'q, 'w>,
        owed: Rest,
        turn: &mut Turn<'_, Port<'id>, X>,
    ) -> EndsGiven {
        let station = self.station.give_ends(engine, owed, turn);
        let own = self.access_point.give_ends(engine, station.data, turn);
        EndsGiven {
            data: own.data,
            controller: match station.controller {
                Signal::Raised => Signal::Raised,
                Signal::Quiet => own.controller,
            },
        }
    }
}

passes! {
    impl ['e, 'p, 's, 'b, 'c, 'q, 'w, 'id] over
        Occupied<'e, Engine<'e, 'id, 's, 'b, 'c, 'q, 'w>>, Ours<'p, 's, 'b, 'c, 'q, 'w>;
    linked |engine| engine.interface::<StationPart<'_, '_>>().is_some_and(|mut part| {
        matches!(part.access_point(), PeerPlace::Linked(_))
    })
}

/// Run `plan` from a stopped radio on, both networks named, and say what it showed. Each lane is whole behind
/// a shutdown. The plan's level is the engine's, whatever it says.
pub fn shows(plan: &Plan<'_>) -> Shown {
    at_once(lives(plan, Talks::of(plan.talks)))
}

/// The same of a radio that may be on one air with another.
pub async fn lives(plan: &Plan<'_>, behind: impl Behind<PEERS>) -> Shown {
    lives_with(plan, behind, Owner::Lives).await
}

/// The same, and what becomes of its curve engines' owner.
pub async fn lives_with(plan: &Plan<'_>, behind: impl Behind<PEERS>, owner: Owner) -> Shown {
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
    let mut watch_lane =
        Circulation::<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>::new();
    let mut unit_lane = UnitLane::<ModelLent, ModelMeta, PEERS, UNITS>::new();
    let (station_lane, unit_lane) = (&mut station_lane, &mut unit_lane);
    let (bss_lane, client_lane, query_lane) = (&mut bss_lane, &mut client_lane, &mut query_lane);
    let watch_lane = &mut watch_lane;
    let test = pin!(left_as_it_stands::<StationAccessPointModel<CLIENTS>, _>(
        async |port_mint| {
            branded::<Pools, _>(async |mint, _grant| {
                let shown = generation(async |for_radio| {
                    generation(async |for_station| {
                        generation(async |for_bss| {
                            generation(async |for_clients| {
                                generation(async |for_queries| {
                                    generation(async |for_watches| {
                                        generation(async |for_units| {
                                            let mut radio_lane = radio::RadioLane::new();
 let radio_lane = &mut radio_lane;
let radio = radio_lane.split(for_radio);
                                            let station = station_lane.split(for_station);
                                            let units = unit_lane.split(for_units);
                                            let (bss, bss_up, bss_tickets) =
                                                split!(bss_lane, for_bss);
                                            let (clients, clients_up, client_tickets) =
                                                split!(client_lane, for_clients);
                                            let (queries, queries_up, query_tickets) =
                                                split!(query_lane, for_queries);
                                            let (
                                                watches,
                                                watches_up,
 watch_tickets,
                                            ) = split!(watch_lane, for_watches);
                                            let mut permits_place = MaybeUninit::uninit();
                                            let install = port_mint.into_pools();
                                            let mut port = Port::new(install.key, port_on(1));
                                            let mut lent =
                                                || port.lend_block().expect("so many are free");
                                            let block = lent();
                                            let blocks = core::array::from_fn(|_| lent());
                                            // The roles keep theirs.
                                            let free = port.buffers_free();

                                            let mut fragments =
                                                [const { FragmentContext::new() }; 3];
                                            let interface = |rates| InterfacePolicy {
                                                bss: BssData::unknown(),
                                                rts: RtsThreshold::Off,
                                                agreements: BankShare::new(
                                                    u8::try_from(MODEL_AGREEMENTS).unwrap(),
                                                ),
                                                rates,
                                            };
                                            let slow = PhyRate::Legacy(LegacyRate::Ofdm24M);
                                            let rate = match plan.talks {
                                                0 => slow,
                                                _ => PhyRate::Ht(MCS7),
                                            };
                                            // The radio that it meets has the other address.
                                            let ours = match plan.ether {
                                                Some(_) => ANOTHER,
                                                None => ACCESS_POINT,
                                            };
                                            let [own, access_point] = [OWN, ours]
                                                .map(|own| IndividualAddress::new(Eui48::new(own)));
                                            let addresses = BothAddresses::new(
                                                own.unwrap(),
                                                access_point.unwrap(),
                                            )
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
                                                (addresses, interface(rate), interface(slow)),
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
                                                lanes: Ours {
                                                    station: station::RadioEnd {
                                                        commands: station.receive,
                                                        ends: station.raise,
                                                    },
                                                    access_point: access_point::RadioEnd {
                                                        bss,
                                                        clients,
                                                        queries,
                                                        watches,
                                                    },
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
                                            let (arbiter, places) = Arbiter::<On, _>::place(
                                                &mut place,
                                                policy.beside(interval).unwrap(),
                                                authority,
                                            );
                                            let [one, network, own] = channels();
                                            let (mut room, mut ap_room) =
                                                (MaybeUninit::uninit(), MaybeUninit::uninit());
                                            let (station_engine, ask_station) = Curve::new(owner);
                                            let (own_engine, ask_access_point) = Curve::new(owner);
                                            let engines = (station_engine, own_engine);
                                            let (machine, credits) = Station::build(
                                                &mut room,
                                                configuration(
                                                    [one, network],
                                                    plan.silence,
                                                    plan.talks,
                                                ),
                                                resources(
                                                    places,
                                                    station.tickets,
                                                    block,
                                                    ask_station,
                                                ),
                                                GroupCapacity::<2>::new(),
                                            );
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
                                                access_point_configuration(ours, 0),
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
                                            let (mut controller, permissions) = Controller::<
                                                Two<'_, '_, '_, '_, '_, '_, '_, '_>,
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
                                            let mut station_up = station::ControllerEnd {
                                                commands: station.send,
                                                ends: station.take,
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
                                                connect: Some(roles.station.connect),
                                                disconnect: Some(roles.station.disconnect),
                                                scan: Some(roles.station.scan),
                                                start: Some(roles.access_point.start),
                                                stop: Some(roles.access_point.stop),
                                                shutdown: Some(shutdown),
                                                log: Log::new(),
                                                curve: engines,
                                                retired: None,
                                            };
                                            controller
                                                .set_access_point_profile(&ApProfile {
                                                    ssid: Ssid::new(OWN_SSID).unwrap(),
                                                    security: ApSecurity::Open,
                                                    dtim_period: DtimPeriod::new(1).unwrap(),
                                                    limit: ApClientLimit::ALL,
                                                })
                                                .unwrap();
                                            let named = controller.set_station_profile(profile(
                                                true,
                                                plan.network,
                                                plan.talks,
                                            ));
                                            assert!(named.is_ok());
                                            let mut lanes = BothLanes {
                                                radio: &mut radio_up,
                                                station: &mut station_up,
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
                                                    &level.port.interface_state::<StationRole>(),
                                                ) + keys_of(
                                                    &level
                                                        .port
                                                        .interface_state::<AccessPointRole>(),
                                                ),
                                                sent: level.air.sent,
                                                unheard: level.up.desk().unheard().strangers,
                                            };
                                            if let Some(retired) = application.retired {
                                                let Passes {
                                                    lanes:
                                                        Ours {
                                                            station,
                                                            access_point,
                                                        },
                                                    mut up,
                                                    port,
                                                    ..
                                                } = level;
                                                up.take_read();
                                                assert!(up.desk().is_whole());
                                                assert_eq!(port.buffers_free(), free);
                                                let Each {
                                                    station: left,
                                                    access_point: mut permits,
                                                } = retired.roles;
let own = permits.apart().unwrap();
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
