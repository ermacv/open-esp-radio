//! A radio with a station and an access point, each with a network of its own: its memory, what is made of it as the
//! program starts, and the task of both controllers. What is a role's is its module's; this has what joins the two.

use crate::access_point::{self, ADVERTISEMENT, AGREED, CLIENTS, Clients, EXCHANGES, On};
use crate::memory::{Caps, HEARD, LENT, MPDU, MSDU, STAGING};
use crate::numbers::WINDOW;
use crate::port::{CountedAsks, Laid, Laying, Meta, laid, radio_of_a_role};
use crate::session::{self, CurveAnswer, Found, ROUNDS_A_TURN, Session};
use crate::station::{self, RECEIVE_AGREEMENTS, Scan, ScanRefused, scan_of};
use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::Exchange;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, Ticket};
use oer_portable_memory_placement::{Ground, Single};
use oer_protocols_bridges_ieee80211_ethernet::{self as bridge, Interface};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{Channel, StationChannel};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
/// A thing of each role.
pub use oer_protocols_ieee80211_core_controller::both::Each;
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BothAddresses, BothLayout, BssEndWord, BssFacts, BssTickets, BssWord,
    ClientEndWord, ClientWord, EndWord, EngineOfBoth, FrameEnd, GroupWord, LinkFacts, NewKey,
    QueryWord, RoomOf, STATION_COMMANDS, StationTickets, StationWord, WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::plane::ClientLink;
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPointPermits, BssPermits, ClientRooms, ClientTickets,
};
use oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::access_point::{
    self as own, LaneTickets, OfClient, Receives as LaneReceives, Sends as LaneSends,
};
use oer_protocols_ieee80211_runtime::access_point_alone::{
    self as own_asks, Book as Told, ExchangesAtOnce, PermitsOf,
};
use oer_protocols_ieee80211_runtime::handles::Radio;
use oer_protocols_ieee80211_runtime::level::BothEnds;
use oer_protocols_ieee80211_runtime::program::RadioStopAnswers;
use oer_protocols_ieee80211_runtime::secret::{self, Asker};
use oer_protocols_ieee80211_runtime::station::{self as its, StationTicket};
use oer_protocols_ieee80211_runtime::station_alone::application as its_asks;
use oer_protocols_ieee80211_runtime::station_and_access_point::{
    self as application, AccessPointOf, Answers, ArbiterOf, AtRest, Composed, ControllerOf, Ends,
    Grounds, ItsAccessPoint, Lent as ControllerLent, Policies, Program, StationOf,
};
use oer_protocols_ieee80211_wire::address::OwnAddress;
use oer_protocols_network_contracts_ethernet::CopyPlace;
use oer_protocols_radio_regulatory::{Mbm, RegulatoryDomain};
use oer_soc_espressif_esp32s31_drivers_radio_session::Release;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;

/// What the radio takes of the interrupt table of its image: [`Table`] for the station's network, and this for ours.
pub trait TableOfBoth: Table {
    /// Where the data's level copies a frame for the network behind our access point that it cannot lend.
    type CopiedForOurs: CopyPlace + Send + 'static;
}

/// The same table for the network behind our access point.
pub struct Ours<T>(core::marker::PhantomData<fn() -> T>);
impl<T: TableOfBoth> Table for Ours<T> {
    type Notify = T::Notify;
    type Line<'h> = T::Line<'h>;
    type Network = T::Network;
    type Copied = T::CopiedForOurs;
    type Heard = T::Heard;
}

/// The brands of the lanes.
type OfRadio = oer_portable_memory_placement::Right<OfImage>;
type OfUnits = oer_portable_memory_placement::Right<Next<OfImage>>;
type OfStation = oer_portable_memory_placement::Right<Next<Next<OfImage>>>;
type OfBss = oer_portable_memory_placement::Right<Next<Next<Next<OfImage>>>>;
type OfClients = oer_portable_memory_placement::Right<Next<Next<Next<Next<OfImage>>>>>;
type OfQueries = oer_portable_memory_placement::Right<Next<Next<Next<Next<Next<OfImage>>>>>>;
type OfWatches = oer_portable_memory_placement::Right<Next<Next<Next<Next<Next<Next<OfImage>>>>>>>;
/// The program's rights behind the radio's lanes.
pub type OfPlaces = Next<Next<Next<Next<Next<Next<Next<OfImage>>>>>>>;

type LaneEnds = BothEnds<
    its::RadioEnd<'static, OfStation, OwnFrame, Caps>,
    own::RadioEnd<'static, OfBss, OfClients, OfQueries, OfWatches, OwnFrame, Caps, CLIENTS>,
>;

/// What the two networks and the data's level write between them.
pub struct Bridges<T: TableOfBoth> {
    station: OneBridge<T>,
    access_point: OneBridge<Ours<T>>,
}

impl<T: TableOfBoth> Bridges<T> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            station: OneBridge::new(),
            access_point: OneBridge::new(),
        }
    }
}

impl<T: TableOfBoth> Default for Bridges<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// The same by the name that an image's table knows of every radio.
pub type Bridge<T> = Bridges<T>;
/// The radio's end of both networks.
type Networks<T> = bridge::Both<'static, NetRadio<T>, NetRadio<Ours<T>>, CLIENTS>;
/// The port that the network behind our access point has; the station's is [`NetPort`].
pub type OursNetPort<T> = NetPort<Ours<T>>;

radio_of_a_role! {
    table: TableOfBoth,
    layout: BothLayout<
        CLIENTS,
        { station::GROUPS },
        { station::AGREEMENTS },
        { access_point::GROUPS },
        { access_point::AGREEMENTS },
    >,
    // The station's access point, our clients and our group.
    peers: CLIENTS + 2,
    // What the station owes its peers, and an access point's three.
    engine_s_own: 4,
    given: 5,
    engine: Engine,
    lanes: LaneEnds,
    bridge: Bridges,
    network: Networks,
    interfaces: |identity| (
        BothAddresses::of(identity.addresses.both()),
        of_an_interface(BankShare::new(RECEIVE_AGREEMENTS)),
        of_an_interface(AGREED),
    ),
    counted: |engine| engine.station(),
}

/// The rates of the links, by the family's policy.
type Rates = EspressifRateControl<Caps>;
pub(crate) type Engine<'r, 'h, 'p, 'id, T> = EngineOfBoth<
    'r,
    'id,
    RolePort<'h, 'p, 'id, T>,
    Rates,
    PEERS,
    CLIENTS,
    LENT,
    { station::GROUPS },
    { station::AGREEMENTS },
    { access_point::GROUPS },
    { access_point::AGREEMENTS },
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    StationTicket<OfStation>,
    LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>,
>;

/// The octets of an engine over the table `T`, with its tables: its type names an installation, so no
/// static does.
pub const fn engine_octets<T: TableOfBoth>() -> usize {
    size_of::<RoomOf<Engine<'static, 'static, 'static, 'static, T>>>()
}

/// What the controller's side is over.
pub struct Both;
impl Composed for Both {
    type Caps = Caps;
    type Block = OwnFrame;
    type Unit = Unit;
    type Meta = Meta;
    type Down = Release;
    type OfRadio = OfRadio;
    type OfStation = OfStation;
    type OfBss = OfBss;
    type OfClients = OfClients;
    type OfQueries = OfQueries;
    type OfWatches = OfWatches;
    type OfUnits = OfUnits;
}

type RadioLane = radio::RadioLane<OfRadio, PortOn>;
type StationLane =
    Circulation<StationWord<OwnFrame, Caps>, EndWord<OwnFrame, Caps>, STATION_COMMANDS>;
type BssLane =
    Circulation<BssWord<OwnFrame, Caps, CLIENTS>, BssEndWord<OwnFrame, Caps>, BSS_COMMANDS>;
type ClientLane =
    Circulation<OfClient<ClientWord, CLIENTS>, OfClient<ClientEndWord, CLIENTS>, CLIENTS>;
type QueryLane = Circulation<OfClient<QueryWord, CLIENTS>, OfClient<FrameEnd, CLIENTS>, CLIENTS>;
type WatchLane = Circulation<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>;

const ARBITER: usize = size_of::<ArbiterOf<'static, Both>>();
const STATION: usize = size_of::<StationOf<'static, 'static, 'static, Both>>();
const ACCESS_POINT: usize = size_of::<AccessPointOf<'static, 'static, Both, CLIENTS, EXCHANGES>>();
const CONTROLLER: usize =
    size_of::<ControllerOf<'static, 'static, 'static, 'static, Both, CLIENTS, EXCHANGES>>();

/// What of the station's words lies in memory.
struct OfTheStation {
    key: MaybeUninit<NewKey>,
    group: MaybeUninit<GroupWord>,
    facts: MaybeUninit<LinkFacts<Caps>>,
    lane: StationLane,
    desk: its_asks::Desk<Caps>,
    curve: Exchange<Question<StationAsker>, Completion<StationAsker>>,
}

/// And of our access point's.
struct OfOurs {
    /// The facts of the BSS and the key of its group, as they cross.
    facts: MaybeUninit<BssFacts<Caps>>,
    group: MaybeUninit<Ccmp128Key>,
    /// A client's link and its key.
    links: [MaybeUninit<ClientLink>; CLIENTS],
    keys: [MaybeUninit<NewKey>; CLIENTS],
    permits: MaybeUninit<PermitsOf<'static, ItsAccessPoint<Both>, CLIENTS>>,
    bss_lane: BssLane,
    client_lane: ClientLane,
    query_lane: QueryLane,
    watch_lane: WatchLane,
    desk: own_asks::Desk<'static, CLIENTS>,
    /// Who is on the network, as the application reads it.
    on_it: MaybeUninit<Clients>,
    told: MaybeUninit<Told<CLIENTS>>,
    curve: Exchange<Question<ResponderAsker>, Completion<ResponderAsker>>,
}

/// All that the radio has in memory that a cache may stand before, in one static of the image's. `ENGINE` is
/// [`engine_octets`].
pub struct Places<T: TableOfBoth, const ENGINE: usize, const PORT: usize> {
    level: MaybeUninit<Start<T, ENGINE, PORT>>,
    controller_ends: MaybeUninit<ControllerEnds>,
    controller_at_rest: MaybeUninit<ControllerAtRest<T>>,
    radio: RadioPlaces<T>,
    its_net: NetPlaces<T>,
    own_net: NetPlaces<Ours<T>>,
    networks: MaybeUninit<Networks<T>>,
    engine: Ground<ENGINE>,
    radio_lane: RadioLane,
    station: OfTheStation,
    ours: OfOurs,
    arbiter: Ground<ARBITER>,
    station_s: Ground<STATION>,
    access_point_s: Ground<ACCESS_POINT>,
    controller: Ground<CONTROLLER>,
}

impl<T: TableOfBoth, const ENGINE: usize, const PORT: usize> Places<T, ENGINE, PORT> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            level: MaybeUninit::uninit(),
            controller_ends: MaybeUninit::uninit(),
            controller_at_rest: MaybeUninit::uninit(),
            radio: RadioPlaces::new(),
            its_net: NetPlaces::new(),
            own_net: NetPlaces::new(),
            networks: MaybeUninit::uninit(),
            engine: zeroed(),
            radio_lane: Circulation::new(),
            station: OfTheStation {
                key: MaybeUninit::uninit(),
                group: MaybeUninit::uninit(),
                facts: MaybeUninit::uninit(),
                lane: Circulation::new(),
                desk: its_asks::Desk::new(),
                curve: Exchange::new(),
            },
            ours: OfOurs {
                facts: MaybeUninit::uninit(),
                group: MaybeUninit::uninit(),
                links: [const { MaybeUninit::uninit() }; CLIENTS],
                keys: [const { MaybeUninit::uninit() }; CLIENTS],
                permits: MaybeUninit::uninit(),
                bss_lane: Circulation::new(),
                client_lane: Circulation::new(),
                query_lane: Circulation::new(),
                watch_lane: Circulation::new(),
                desk: own_asks::Desk::new(),
                on_it: MaybeUninit::uninit(),
                told: MaybeUninit::uninit(),
                curve: Exchange::new(),
            },
            arbiter: zeroed(),
            station_s: zeroed(),
            access_point_s: zeroed(),
            controller: zeroed(),
        }
    }
}

impl<T: TableOfBoth, const ENGINE: usize, const PORT: usize> Default for Places<T, ENGINE, PORT> {
    fn default() -> Self {
        Self::new()
    }
}

/// The `channels` that the station's scan visits beside our network, as [`scanned`](station::scanned) has them for a station
/// alone: our network follows the station to each, so each is one that an access point may serve on.
///
/// # Errors
///
/// As there.
pub const fn scanned<const N: usize>(
    domain: &RegulatoryDomain,
    channels: [Channel; N],
    cap: Option<Mbm>,
) -> Result<Scan<N, On>, ScanRefused> {
    let as_tuned = match StationChannel::<Caps>::all(domain, channels) {
        Ok(on) => on,
        Err(refused) => return Err(ScanRefused::Channel(refused)),
    };
    match On::all(domain, &ADVERTISEMENT, channels) {
        Ok(of) => scan_of(of, &as_tuned, cap),
        Err(refused) => Err(ScanRefused::Channel(refused)),
    }
}

/// The application's numbers of the radio, of the station and of our access point. What both tune is a channel that an access
/// point may be on.
pub type Settings = session::Settings<On, Each<station::Numbers<On>, access_point::Numbers>>;

/// The rights of the controller's lanes.
pub struct LaneRights {
    radio: OfRadio,
    units: OfUnits,
    station: OfStation,
    bss: OfBss,
    clients: OfClients,
    queries: OfQueries,
    watches: OfWatches,
}

/// They, and the rights behind them.
pub fn lanes(rights: ProgramRights<OfImage>) -> (ProgramRights<OfPlaces>, LaneRights) {
    let (radio, rights) = rights.next();
    let (units, rights) = rights.next();
    let (station, rights) = rights.next();
    let (bss, rights) = rights.next();
    let (clients, rights) = rights.next();
    let (queries, rights) = rights.next();
    let (watches, rights) = rights.next();
    let lanes = LaneRights {
        radio,
        units,
        station,
        bss,
        clients,
        queries,
        watches,
    };
    (rights, lanes)
}

/// What the application has of each role.
pub type Handles = Each<station::Handles, access_point::Handles>;
/// The ends of the curve engine's owner: the handshakes, for which the other side waits, before a token.
pub type CurveAnswers = (
    CurveAnswer<StationAsker>,
    (CurveAnswer<ResponderAsker>, (CurveAnswer<TokenAsker>, ())),
);
/// The ports of the two networks.
pub type Nets<T> = Each<&'static mut NetPort<T>, &'static mut OursNetPort<T>>;

/// The radio, put together: each part for its task.
pub struct Made<T: TableOfBoth, const ENGINE: usize, const PORT: usize> {
    /// For [`data_level`].
    pub level: Occupied<'static, Start<T, ENGINE, PORT>>,
    pub session: Session<T>,
    pub controller: Controller<T>,
    /// In its place, which the controller's future borrows.
    pub controller_ends: &'static mut ControllerEnds,
    /// The questions for the curve's engine, for [`curve`](crate::curve).
    pub curve: CurveAnswers,
    /// What the application has of its roles.
    pub handles: Handles,
    /// The application's end for the secret of a network, of either role's.
    pub secrets: Asker<'static>,
    /// The application's end for what the data's level counted.
    pub counted: CountedAsks<T>,
    /// The application's handle of the radio, whatever its roles do.
    pub radio: Radio<'static>,
    /// The ports of the networks behind them.
    pub net: Nets<T>,
}

/// What the controller hears by and answers. It stays where its task has it: the controller's future borrows it.
pub struct ControllerEnds {
    ends: Ends<'static, Both, PEERS, CLIENTS, HEARD>,
    answers: Answers<'static, 'static, Caps, CLIENTS>,
    stops: RadioStopAnswers<'static>,
}

/// The controller's side, in its place.
pub struct Controller<T: Table>(Occupied<'static, ControllerAtRest<T>>);

/// What the controller's future is made of.
struct ControllerAtRest<T: Table> {
    rest: AtRest<'static, Both, CLIENTS>,
    secrets: (secret::Answers<'static>, secret::Curve<'static>),
    making: &'static mut MaybeUninit<secret::Making<'static>>,
    book: &'static mut MaybeUninit<Told<CLIENTS>>,
    grounds: Grounds<'static, ARBITER, STATION, ACCESS_POINT, CONTROLLER>,
    told: &'static AtomicWaker,
    level: T::Notify,
    settings: &'static Settings,
    addresses: Each<OwnAddress, IndividualAddress>,
}

/// The radio's ends of a lane of the access point's, the controller's, and its tickets.
type EndsOf<G, W, E, const CELLS: usize> = (
    LaneReceives<'static, G, W, E, CELLS>,
    LaneSends<'static, G, W, E, CELLS>,
    [Ticket<G, CELLS>; CELLS],
);

/// The two ends of `lane`, for its one right.
fn ends<G: Single + 'static, W, E, const CELLS: usize>(
    lane: &'static mut Circulation<W, E, CELLS>,
    right: G,
) -> EndsOf<G, W, E, CELLS> {
    let whole = lane.split(Grant::of(right));
    (
        LaneReceives {
            commands: whole.receive,
            ends: whole.raise,
        },
        LaneSends {
            commands: whole.send,
            ends: whole.take,
        },
        whole.tickets,
    )
}

/// Put the radio together in `places` and `uncached`, over `dma`: nothing of it runs. `notify` pends the
/// data's level.
pub fn place<T: TableOfBoth, const ENGINE: usize, const PORT: usize>(
    rights: LaneRights,
    places: &'static mut Places<T, ENGINE, PORT>,
    uncached: Uncached<T, PORT>,
    dma: Dma,
    found: Found,
    settings: &'static Settings,
    notify: impl Fn() -> T::Notify,
) -> Made<T, ENGINE, PORT> {
    let identity = found.identity;
    let (between, uncached) = uncached.parts();
    let (its_end, its_port) =
        places
            .its_net
            .bridged(&mut between.station, Interface::Station, &notify);
    let (own_end, own_port) =
        places
            .own_net
            .bridged(&mut between.access_point, Interface::AccessPoint, &notify);
    let networks = places.networks.write(bridge::Both::new(its_end, own_end));
    let lane = places.radio_lane.split(Grant::of(rights.radio));
    let of_the_station = places.station.lane.split(Grant::of(rights.station));
    let (bss, bss_up, bss_tickets) = ends(&mut places.ours.bss_lane, rights.bss);
    let (clients, clients_up, words) = ends(&mut places.ours.client_lane, rights.clients);
    let (queries, queries_up, questions) = ends(&mut places.ours.query_lane, rights.queries);
    let (watches, watches_up, sees) = ends(&mut places.ours.watch_lane, rights.watches);
    let Laid {
        level,
        session,
        units,
        // The station's one, and our access point's.
        blocks: [block, a, b, c, d],
        told,
        under_the_port,
        secrets,
        secret_answers,
        ask_token,
        token,
        making,
        counted,
        stop,
        stops,
    } = laid(
        &mut places.radio,
        &mut places.level,
        Laying {
            uncached,
            engine: &mut places.engine,
            dma,
            found,
            of_units: rights.units,
            radio: radio::RadioEnd {
                commands: lane.receive,
                ends: lane.raise,
            },
            role: BothEnds {
                station: its::RadioEnd {
                    commands: of_the_station.receive,
                    ends: of_the_station.raise,
                },
                access_point: own::RadioEnd {
                    bss,
                    clients,
                    queries,
                    watches,
                },
            },
            net: Net::<T>::new(networks),
            rf: settings.rf,
            cap: settings.role.station.scan.cap,
            first: settings.role.station.first.supported(),
        },
        &notify,
    );
    let (its_ends, its_answers) = places.station.desk.split();
    let (own_ends, own_answers) = places
        .ours
        .desk
        .split(places.ours.on_it.write(Clients::nobody()));
    let (ask_its_curve, its_curve) = places.station.curve.split();
    let (ask_own_curve, own_curve) = places.ours.curve.split();
    let permits = AccessPointPermits::place(
        &mut places.ours.permits,
        BssPermits {
            tickets: BssTickets::of(bss_tickets),
            blocks: [a, b, c, d],
            bss: &mut places.ours.facts,
            key: &mut places.ours.group,
            curve: ask_own_curve,
        },
        ClientTickets {
            words,
            queries: questions,
            watches: sees,
        },
        ClientRooms {
            links: places.ours.links.each_mut(),
            keys: places.ours.keys.each_mut(),
        },
    );
    Made {
        level,
        session,
        controller_ends: places.controller_ends.write(ControllerEnds {
            ends: Ends {
                radio: radio::ControllerEnd {
                    commands: lane.send,
                    ends: lane.take,
                },
                station: its::ControllerEnd {
                    commands: of_the_station.send,
                    ends: of_the_station.take,
                },
                access_point: own::ControllerEnd {
                    bss: bss_up,
                    clients: clients_up,
                    queries: queries_up,
                    watches: watches_up,
                },
                units,
            },
            answers: Answers {
                station: its_answers,
                access_point: own_answers,
            },
            stops,
        }),
        controller: Controller(Occupied::fill(
            &mut places.controller_at_rest,
            ControllerAtRest {
                rest: AtRest {
                    radio: RadioTickets::of(lane.tickets),
                    station: its_asks::Rest {
                        station: StationTickets::of(of_the_station.tickets),
                        block,
                        link: &mut places.station.facts,
                        pairwise: &mut places.station.key,
                        group: &mut places.station.group,
                        curve: ask_its_curve,
                    },
                    access_point: permits,
                    under_the_port,
                },
                secrets: (secret_answers, ask_token),
                making,
                book: &mut places.ours.told,
                grounds: Grounds {
                    arbiter: &mut places.arbiter,
                    station: &mut places.station_s,
                    access_point: &mut places.access_point_s,
                    controller: &mut places.controller,
                },
                told,
                level: notify(),
                settings,
                addresses: Each {
                    station: OwnAddress::new(identity.addresses.station()),
                    access_point: identity.addresses.access_point(),
                },
            },
        )),
        curve: (its_curve, (own_curve, (token, ()))),
        handles: Each {
            station: its_ends,
            access_point: own_ends,
        },
        secrets,
        counted,
        radio: Radio::new(stop),
        net: Each {
            station: its_port,
            access_point: own_port,
        },
    }
}

impl<T: Table> Controller<T> {
    /// The radio's controller, which its task awaits for good, over the image's engines and its source of
    /// random octets.
    pub fn run(
        self,
        ControllerEnds {
            ends,
            answers,
            stops,
        }: &mut ControllerEnds,
        engines: &mut impl Engines,
        random: &mut impl RandomSource,
        timer: &impl Timer,
    ) -> impl Future<Output = ()> {
        let (at_rest, _place) = self.0.vacate();
        let ControllerAtRest {
            rest,
            secrets,
            making,
            book,
            grounds,
            told,
            level,
            settings,
            addresses,
        } = at_rest;
        async move {
            let policies = Policies {
                arbiter: settings.arbiter,
                station: settings.role.station.station,
                retry: settings.role.access_point.retry,
                on: settings.role.access_point.serving.on,
                radio: settings.failing,
            };
            let (events, its_drops, own_drops) = (&mut (), &mut (), &mut ());
            pinned!(
                served = application::serve(
                    Program {
                        ends,
                        answers,
                        stop: stops,
                        rest,
                        secrets,
                        making,
                        book,
                        rounds: ROUNDS_A_TURN,
                        down: Release,
                    },
                    grounds,
                    (
                        Each {
                            station: || settings.role.station.config(addresses.station),
                            access_point: || settings
                                .role
                                .access_point
                                .config(addresses.access_point),
                        },
                        &policies,
                    ),
                    ControllerLent {
                        engines,
                        random,
                        events,
                        drops: Each {
                            station: its_drops,
                            access_point: own_drops,
                        },
                    },
                    (told, &level),
                    timer,
                    Each {
                        station: GroupCapacity::<{ station::GROUPS }>::new(),
                        access_point: ExchangesAtOnce::<EXCHANGES>,
                    },
                )
            );
            match served.await {}
        }
    }
}
