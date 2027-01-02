//! A radio with an access point alone: its memory, what is made of it as the program starts, and the task of the access
//! point's controller.

use crate::memory::{Caps, HEARD, LENT, MPDU, MSDU, STAGING};
use crate::numbers::WINDOW;
use crate::port::{CountedAsks, Laid, Laying, Meta, laid};
use crate::session::{self, Found, Session};
use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::Exchange;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant, Ticket};
use oer_portable_memory_placement::{Ground, Single};
use oer_protocols_bridges_ieee80211_ethernet::Interface;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssChannel, Channel, ChannelRefused, SupportedEdca,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_controller::clients::Clients as TableOfClients;
use oer_protocols_ieee80211_core_controller::retry::RetryPolicy;
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointLayout, BSS_COMMANDS, BssEndWord, BssFacts, BssTickets, BssWord, ClientEndWord,
    ClientWord, EngineOfAccessPoint, FrameEnd, NewKey, QueryWord, RoomOf, WatchWord, Watched,
};
use oer_protocols_ieee80211_core_datapath::plane::ClientLink;
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPointPermits, ApConfig, BssPermits, ClientRooms, ClientTickets,
};
use oer_protocols_ieee80211_core_roles_ap::policy::ApPolicy;
use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_runtime::access_point::{
    self, ControllerEnd, LaneTickets, OfClient, RadioEnd, Receives as LaneReceives,
    Sends as LaneSends,
};
use oer_protocols_ieee80211_runtime::access_point_alone::{
    self as application, Answers, ArbiterOf, AtRest, Book as Told, Composed, ControllerOf, Desk,
    Ends, ExchangesAtOnce, Grounds, Lent as ControllerLent, MachineOf, PermitsOf, Policies,
    Program,
};
use oer_protocols_ieee80211_runtime::handles::Radio;
use oer_protocols_ieee80211_runtime::program::RadioStopAnswers;
use oer_protocols_ieee80211_runtime::secret::{self, Asker};
use oer_protocols_ieee80211_wire::ap::profile::Advertisement;
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_radio_regulatory::{Mbm, RegulatoryDomain};
use oer_soc_espressif_esp32s31_drivers_radio_session::Release;
use oer_soc_espressif_family_radio_ieee80211_policy::access_point::advertisement;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;

use crate::memory::{LONGEST_RECEIVED, RECEIVE_BUFFERS};
use crate::numbers;
use crate::port::radio_of_a_role;
use crate::session::{self as shared, ROUNDS_A_TURN};

/// How many clients the image has places for: its own number.
pub const CLIENTS: usize = match numbers::CLIENTS {
    Some(clients) => clients,
    None => panic!(
        "the image has an access point and names no number of clients: `clients` of \
         [package.metadata.open-radio.radio] of its manifest"
    ),
};
/// The exchanges of SAE that are under way at once.
pub(crate) const EXCHANGES: usize = 4;
/// The key of its group: an access point receives nothing by one.
pub const GROUPS: usize = 1;
/// The receive agreements of all its clients.
///
/// SOURCE(esp32s31): `HW_WIFIMAC_RX_AGREEMENTS_IN_EIGHT_ENTRIES_20261225`: the MAC has eight in the bank of an access point.
pub const AGREEMENTS: usize = 8;
/// Of them those that go to a client's TID 0 alone.
const FOR_BEST_EFFORT: u8 = 4;
/// Which of them a client may have; none where each frame comes alone.
pub const AGREED: BankShare = if WINDOW > 1 {
    BankShare::best_effort_first(FOR_BEST_EFFORT)
} else {
    BankShare::new(0)
};

/// The channels of the access point.
pub type On = BssChannel<Caps>;

/// What it announces: made of what the port does, so of nothing that it does not, and the one constant that its channels and
/// its frames are made with.
pub const ADVERTISEMENT: Advertisement = advertisement::<Caps, RECEIVE_BUFFERS, LONGEST_RECEIVED>();

/// The brands of the lanes.
type OfRadio = oer_portable_memory_placement::Right<OfImage>;
type OfUnits = oer_portable_memory_placement::Right<Next<OfImage>>;
type OfBss = oer_portable_memory_placement::Right<Next<Next<OfImage>>>;
type OfClients = oer_portable_memory_placement::Right<Next<Next<Next<OfImage>>>>;
type OfQueries = oer_portable_memory_placement::Right<Next<Next<Next<Next<OfImage>>>>>;
type OfWatches = oer_portable_memory_placement::Right<Next<Next<Next<Next<Next<OfImage>>>>>>;
/// The program's rights behind the radio's lanes.
pub type OfPlaces = Next<Next<Next<Next<Next<Next<OfImage>>>>>>;

type LaneEnd = RadioEnd<'static, OfBss, OfClients, OfQueries, OfWatches, OwnFrame, Caps, CLIENTS>;

/// What the network behind the radio and the data's level write between them.
pub type Bridge<T> = OneBridge<T>;

radio_of_a_role! {
    table: Table,
    layout: AccessPointLayout<CLIENTS, GROUPS, AGREEMENTS>,
    // The clients and the group.
    peers: CLIENTS + 1,
    // A beacon and a Probe Response have one each.
    engine_s_own: 3,
    given: 4,
    engine: Engine,
    lanes: LaneEnd,
    bridge: Bridge,
    network: NetRadio,
    interfaces: |identity| (identity.addresses.access_point(), of_an_interface(AGREED)),
    counted: |engine| engine.interface(),
}

/// The rates of the links, by the family's policy.
pub(crate) type Rates = EspressifRateControl<Caps>;
pub(crate) type Engine<'r, 'h, 'p, 'id, T> = EngineOfAccessPoint<
    'r,
    'id,
    RolePort<'h, 'p, 'id, T>,
    Rates,
    PEERS,
    CLIENTS,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>,
>;

/// The octets of an engine over the table `T`, with its tables: its type names an installation, so no
/// static does.
pub const fn engine_octets<T: Table>() -> usize {
    size_of::<RoomOf<Engine<'static, 'static, 'static, 'static, T>>>()
}

/// What the controller's side is over.
pub struct AccessPoint;
impl Composed for AccessPoint {
    type Caps = Caps;
    type Block = OwnFrame;
    type Unit = Unit;
    type Meta = Meta;
    type Down = Release;
    type OfRadio = OfRadio;
    type OfBss = OfBss;
    type OfClients = OfClients;
    type OfQueries = OfQueries;
    type OfWatches = OfWatches;
    type OfUnits = OfUnits;
}

type RadioLane = radio::RadioLane<OfRadio, PortOn>;
type BssLane =
    Circulation<BssWord<OwnFrame, Caps, CLIENTS>, BssEndWord<OwnFrame, Caps>, BSS_COMMANDS>;
type ClientLane =
    Circulation<OfClient<ClientWord, CLIENTS>, OfClient<ClientEndWord, CLIENTS>, CLIENTS>;
type QueryLane = Circulation<OfClient<QueryWord, CLIENTS>, OfClient<FrameEnd, CLIENTS>, CLIENTS>;
type WatchLane = Circulation<OfClient<WatchWord, CLIENTS>, OfClient<Watched, CLIENTS>, CLIENTS>;

const ARBITER: usize = size_of::<ArbiterOf<'static, AccessPoint>>();
const MACHINE: usize = size_of::<MachineOf<'static, 'static, AccessPoint, CLIENTS, EXCHANGES>>();
const CONTROLLER: usize =
    size_of::<ControllerOf<'static, 'static, 'static, 'static, AccessPoint, CLIENTS, EXCHANGES>>();

/// The table of the clients.
pub type Clients = TableOfClients<CLIENTS>;
/// A network as the application names it.
pub type Profile = ApProfile<CLIENTS>;

/// All that the radio has in memory that a cache may stand before, in one static of the image's. `ENGINE` is
/// [`engine_octets`].
pub struct Places<T: Table, const ENGINE: usize, const PORT: usize> {
    level: MaybeUninit<Start<T, ENGINE, PORT>>,
    controller_ends: MaybeUninit<ControllerEnds>,
    controller_at_rest: MaybeUninit<ControllerAtRest<T>>,
    radio: RadioPlaces<T>,
    net: NetPlaces<T>,
    engine: Ground<ENGINE>,
    /// The facts of the BSS and the key of its group, as they cross.
    facts: MaybeUninit<BssFacts<Caps>>,
    group: MaybeUninit<Ccmp128Key>,
    /// A client's link and its key.
    links: [MaybeUninit<ClientLink>; CLIENTS],
    keys: [MaybeUninit<NewKey>; CLIENTS],
    permits: MaybeUninit<PermitsOf<'static, AccessPoint, CLIENTS>>,
    radio_lane: RadioLane,
    bss_lane: BssLane,
    client_lane: ClientLane,
    query_lane: QueryLane,
    watch_lane: WatchLane,
    desk: Desk<'static, CLIENTS>,
    /// Who is on the network, as the application reads it.
    on_it: MaybeUninit<Clients>,
    told: MaybeUninit<Told<CLIENTS>>,
    curve: Exchange<Question<ResponderAsker>, Completion<ResponderAsker>>,
    arbiter: Ground<ARBITER>,
    machine: Ground<MACHINE>,
    controller: Ground<CONTROLLER>,
}

impl<T: Table, const ENGINE: usize, const PORT: usize> Places<T, ENGINE, PORT> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            level: MaybeUninit::uninit(),
            controller_ends: MaybeUninit::uninit(),
            controller_at_rest: MaybeUninit::uninit(),
            radio: RadioPlaces::new(),
            net: NetPlaces::new(),
            engine: zeroed(),
            facts: MaybeUninit::uninit(),
            group: MaybeUninit::uninit(),
            links: [const { MaybeUninit::uninit() }; CLIENTS],
            keys: [const { MaybeUninit::uninit() }; CLIENTS],
            permits: MaybeUninit::uninit(),
            radio_lane: Circulation::new(),
            bss_lane: Circulation::new(),
            client_lane: Circulation::new(),
            query_lane: Circulation::new(),
            watch_lane: Circulation::new(),
            desk: Desk::new(),
            on_it: MaybeUninit::uninit(),
            told: MaybeUninit::uninit(),
            curve: Exchange::new(),
            arbiter: zeroed(),
            machine: zeroed(),
            controller: zeroed(),
        }
    }
}

impl<T: Table, const ENGINE: usize, const PORT: usize> Default for Places<T, ENGINE, PORT> {
    fn default() -> Self {
        Self::new()
    }
}

/// Where the network is, of the channels that a domain and the chip have, and the most that is sent at.
#[derive(Clone, Copy)]
pub struct Serving {
    pub(crate) on: On,
    country: BssCountry,
    cap: Option<Mbm>,
}

/// A network on `channel`, of those that `domain` and the chip have, with nothing sent above `cap`: made in a const item,
/// one that they have not does not build.
///
/// # Errors
///
/// Why the channel is refused.
pub const fn serving(
    domain: &RegulatoryDomain,
    channel: Channel,
    cap: Option<Mbm>,
) -> Result<Serving, ChannelRefused> {
    match On::all(domain, &ADVERTISEMENT, [channel]) {
        Ok(on) => {
            let country = On::country(&on);
            let [on] = on;
            Ok(Serving { on, country, cap })
        }
        Err(refused) => Err(refused),
    }
}

/// The application's numbers of the radio and of the access point.
pub struct Numbers {
    pub serving: Serving,
    /// How often a network that failed is started again.
    pub retry: &'static RetryPolicy,
    /// What its own frames contend by, and how long an MSDU of each access category lives.
    pub edca: SupportedEdca<Caps>,
    pub policy: ApPolicy,
}

/// Those of a radio with an access point alone.
pub type Settings = session::Settings<On, Numbers>;

impl Numbers {
    /// What each access point is built of.
    pub(crate) fn config(&'static self, address: IndividualAddress) -> ApConfig<Caps> {
        ApConfig {
            address,
            advertisement: &ADVERTISEMENT,
            country: &self.serving.country,
            edca: self.edca,
            policy: self.policy,
        }
    }
}

/// The rights of the controller's lanes.
pub struct LaneRights {
    radio: OfRadio,
    units: OfUnits,
    bss: OfBss,
    clients: OfClients,
    queries: OfQueries,
    watches: OfWatches,
}

/// They, and the rights behind them.
pub fn lanes(rights: ProgramRights<OfImage>) -> (ProgramRights<OfPlaces>, LaneRights) {
    let (radio, rights) = rights.next();
    let (units, rights) = rights.next();
    let (bss, rights) = rights.next();
    let (clients, rights) = rights.next();
    let (queries, rights) = rights.next();
    let (watches, rights) = rights.next();
    let lanes = LaneRights {
        radio,
        units,
        bss,
        clients,
        queries,
        watches,
    };
    (rights, lanes)
}

/// What the application has of its access point.
pub type Handles = application::Handles<'static, 'static, CLIENTS>;
/// The ends of the curve engine's owner.
pub type CurveAnswers = shared::CurveAnswers<ResponderAsker>;

/// The port of the one network behind it.
pub type Nets<T> = &'static mut NetPort<T>;

/// The radio, put together: each part for its task.
pub struct Made<T: Table, const ENGINE: usize, const PORT: usize> {
    /// For [`data_level`].
    pub level: Occupied<'static, Start<T, ENGINE, PORT>>,
    pub session: Session<T>,
    pub controller: Controller<T>,
    /// In its place, which the controller's future borrows.
    pub controller_ends: &'static mut ControllerEnds,
    /// The questions for the curve's engine, for [`curve`](crate::curve).
    pub curve: CurveAnswers,
    /// What the application has of its role.
    pub handles: Handles,
    /// The application's end for the secret of a network.
    pub secrets: Asker<'static>,
    /// The application's end for what the data's level counted.
    pub counted: CountedAsks<T>,
    /// The application's handle of the radio, whatever its role does.
    pub radio: Radio<'static>,
    /// The port of the network behind the access point.
    pub net: Nets<T>,
}

/// What the controller hears by and answers. It stays where its task has it: the controller's future borrows it.
pub struct ControllerEnds {
    ends: Ends<'static, AccessPoint, PEERS, CLIENTS, HEARD>,
    answers: Answers<'static, 'static, CLIENTS>,
    stops: RadioStopAnswers<'static>,
}

/// The controller's side, in its place.
pub struct Controller<T: Table>(Occupied<'static, ControllerAtRest<T>>);

/// What the controller's future is made of.
struct ControllerAtRest<T: Table> {
    rest: AtRest<'static, AccessPoint, CLIENTS>,
    secrets: (secret::Answers<'static>, secret::Curve<'static>),
    making: &'static mut MaybeUninit<secret::Making<'static>>,
    book: &'static mut MaybeUninit<Told<CLIENTS>>,
    grounds: Grounds<'static, ARBITER, MACHINE, CONTROLLER>,
    told: &'static AtomicWaker,
    level: T::Notify,
    settings: &'static Settings,
    /// The access point's.
    address: IndividualAddress,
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
pub fn place<T: Table, const ENGINE: usize, const PORT: usize>(
    LaneRights {
        radio: of_radio,
        units: of_units,
        bss: of_bss,
        clients: of_clients,
        queries: of_queries,
        watches: of_watches,
    }: LaneRights,
    places: &'static mut Places<T, ENGINE, PORT>,
    uncached: Uncached<T, PORT>,
    dma: Dma,
    found: Found,
    settings: &'static Settings,
    notify: impl Fn() -> T::Notify,
) -> Made<T, ENGINE, PORT> {
    let identity = found.identity;
    let (between, uncached) = uncached.parts();
    let (networks, net) = places.net.bridged(between, Interface::AccessPoint, &notify);
    let lane = places.radio_lane.split(Grant::of(of_radio));
    let (bss, bss_up, bss_tickets) = ends(&mut places.bss_lane, of_bss);
    let (clients, clients_up, words) = ends(&mut places.client_lane, of_clients);
    let (queries, queries_up, questions) = ends(&mut places.query_lane, of_queries);
    let (watches, watches_up, sees) = ends(&mut places.watch_lane, of_watches);
    let Laid {
        level,
        session,
        units,
        blocks,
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
            of_units,
            radio: radio::RadioEnd {
                commands: lane.receive,
                ends: lane.raise,
            },
            role: access_point::RadioEnd {
                bss,
                clients,
                queries,
                watches,
            },
            net: Net::<T>::new(networks),
            rf: settings.rf,
            cap: settings.role.serving.cap,
            first: settings.role.serving.on.supported(),
        },
        &notify,
    );
    let (handles, answers) = places.desk.split(places.on_it.write(Clients::nobody()));
    let (ask_curve, curve) = places.curve.split();
    let permits = AccessPointPermits::place(
        &mut places.permits,
        BssPermits {
            tickets: BssTickets::of(bss_tickets),
            blocks,
            bss: &mut places.facts,
            key: &mut places.group,
            curve: ask_curve,
        },
        ClientTickets {
            words,
            queries: questions,
            watches: sees,
        },
        ClientRooms {
            links: places.links.each_mut(),
            keys: places.keys.each_mut(),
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
                access_point: ControllerEnd {
                    bss: bss_up,
                    clients: clients_up,
                    queries: queries_up,
                    watches: watches_up,
                },
                units,
            },
            answers,
            stops,
        }),
        controller: Controller(Occupied::fill(
            &mut places.controller_at_rest,
            ControllerAtRest {
                rest: AtRest {
                    radio: RadioTickets::of(lane.tickets),
                    access_point: permits,
                    under_the_port,
                },
                secrets: (secret_answers, ask_token),
                making,
                book: &mut places.told,
                grounds: Grounds {
                    arbiter: &mut places.arbiter,
                    machine: &mut places.machine,
                    controller: &mut places.controller,
                },
                told,
                level: notify(),
                settings,
                address: identity.addresses.access_point(),
            },
        )),
        curve: (curve, (token, ())),
        handles,
        secrets,
        counted,
        radio: Radio::new(stop),
        net,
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
            address,
        } = at_rest;
        async move {
            let drops = &mut ();
            let policies = Policies {
                arbiter: settings.arbiter,
                retry: settings.role.retry,
                on: settings.role.serving.on,
                radio: settings.failing,
            };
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
                    (|| settings.role.config(address), &policies),
                    ControllerLent {
                        engines,
                        random,
                        drops,
                    },
                    (told, &level),
                    timer,
                    ExchangesAtOnce::<EXCHANGES>,
                )
            );
            match served.await {}
        }
    }
}
