//! A radio with a station alone: its memory, what is made of it as the program starts, and the task of the station's
//! controller.

use crate::memory::{Caps, HEARD, LENT, MPDU, MSDU, STAGING};
use crate::numbers::WINDOW;
use crate::port::{CountedAsks, Laid, Laying, Meta, laid};
use crate::session::{self, Found, Session};
use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::Exchange;
use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant};
use oer_portable_memory_placement::Ground;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Set;
use oer_portable_values_power::Decibels;
use oer_protocols_bridges_ieee80211_ethernet::Interface;
use oer_protocols_ieee80211_contracts_lower_mac::{InstanceChannel, StationChannel};
use oer_protocols_ieee80211_core_controller::station::StationPolicy;
use oer_protocols_ieee80211_core_datapath::engine::{
    EndWord, EngineOfStation, GroupWord, LinkFacts, NewKey, RoomOf, STATION_COMMANDS,
    StationLayout, StationTickets, StationWord,
};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_sta::machine::{GroupCapacity, ScanEnds, StaConfig};
use oer_protocols_ieee80211_core_roles_sta::policy::StaPolicy;
use oer_protocols_ieee80211_core_roles_sta::request::{PowerSave, StationListenInterval};
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{BankShare, TxBlockAckPolicy};
use oer_protocols_ieee80211_runtime::handles::Radio;
use oer_protocols_ieee80211_runtime::program::RadioStopAnswers;
use oer_protocols_ieee80211_runtime::secret::{self, Asker};
use oer_protocols_ieee80211_runtime::station::{self, StationTicket};
use oer_protocols_ieee80211_runtime::station_alone::application::{
    self, Answers, ArbiterOf, AtRest, Composed, ControllerOf, Desk, Ends, Grounds,
    Lent as ControllerLent, MachineOf, Policies, Program,
};
use oer_protocols_ieee80211_wire::address::OwnAddress;
use oer_protocols_ieee80211_wire::rates::SupportedRate;
use oer_protocols_ieee80211_wire::station::AssociationCapabilities;
use oer_soc_espressif_esp32s31_drivers_radio_session::Release;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;
use oer_soc_espressif_family_radio_ieee80211_policy::station::association;

use crate::memory::{LONGEST_RECEIVED, RECEIVE_BUFFERS};
use crate::port::radio_of_a_role;
use crate::session::{self as shared, ROUNDS_A_TURN};

mod channels;
#[cfg(feature = "station-and-access-point")]
pub(crate) use channels::scan_of;
pub use channels::{Scan, ScanRefused, Scanning, scanned, wide};

/// The channels of the station.
pub type On = StationChannel<Caps>;

/// The group keys and the receive agreements of its interface.
pub const GROUPS: usize = 2;
/// The receive agreements that the access point may have at once, each of a TID.
///
/// It asks for a TID as it has a frame of it, and no timeout ends what was granted. With one for all of them whoever asked
/// first had it as long as the link stood: an access point whose address server sends by TID 7 had asked for that before
/// TID 0, which was declined for good. Its data came frame by frame, 21.7 Mbit/s at 40 MHz, and 60 of 60 offered where
/// TID 0 had asked first. It asked for TID 7 first in five of six associations behind a reset of the board. The vendor's
/// driver gives a station four, of the hardware's eight (`ampdu_alloc_rx_ba_index`, entries 0 to 3).
///
/// Their windows together retain no more than one of them: past that the oldest hole gives way, so what the network and
/// the controller are lent has its places ([`STAGING`]).
/// Where each frame comes alone every request is declined.
///
/// SOURCE(esp32s31): `HW_S31_ONE_RECEIVE_AGREEMENT_FOR_ALL_TIDS_20261231`.
pub const RECEIVE_AGREEMENTS: u8 = if WINDOW > 1 { 4 } else { 0 };
/// The places for them: the engine has one where none is granted, too.
pub const AGREEMENTS: usize = if WINDOW > 1 {
    RECEIVE_AGREEMENTS as usize
} else {
    1
};
/// The brand of the station's lane.
pub(crate) type OfStation = oer_portable_memory_placement::Right<Next<OfImage>>;
pub(crate) type OfRadio = oer_portable_memory_placement::Right<OfImage>;
pub(crate) type OfUnits = oer_portable_memory_placement::Right<Next<Next<OfImage>>>;
/// The program's rights behind the radio's lanes.
pub type OfPlaces = Next<Next<Next<OfImage>>>;

/// What the network behind the radio and the data's level write between them.
pub type Bridge<T> = OneBridge<T>;

radio_of_a_role! {
    table: Table,
    layout: StationLayout<GROUPS, AGREEMENTS>,
    peers: 1,
    engine_s_own: 1,
    given: 1,
    engine: Engine,
    lanes: station::RadioEnd<'static, OfStation, OwnFrame, Caps>,
    bridge: Bridge,
    network: NetRadio,
    interfaces: |identity| (identity.addresses.station(), of_an_interface(AGREED)),
    counted: |engine| engine.interface(),
}

/// Those of them that a link may have.
pub const AGREED: BankShare = BankShare::new(RECEIVE_AGREEMENTS);

/// The rates of the link, by the family's policy.
type Rates = EspressifRateControl<Caps>;
pub(crate) type Engine<'r, 'h, 'p, 'id, T> = EngineOfStation<
    'r,
    'id,
    RolePort<'h, 'p, 'id, T>,
    Rates,
    LENT,
    GROUPS,
    AGREEMENTS,
    MSDU,
    MPDU,
    BUFFERS,
    STAGING,
    WINDOW,
    StationTicket<OfStation>,
>;

/// The octets of an engine over the table `T`, with its tables: its type names an installation, so no
/// static does.
pub const fn engine_octets<T: Table>() -> usize {
    size_of::<RoomOf<Engine<'static, 'static, 'static, 'static, T>>>()
}
/// What the controller's side is over.
pub struct Station;
impl Composed for Station {
    type Channel = On;
    type Block = OwnFrame;
    type Unit = Unit;
    type Meta = Meta;
    type Down = Release;
    type OfRadio = OfRadio;
    type OfStation = OfStation;
    type OfUnits = OfUnits;
}

type RadioLane = radio::RadioLane<OfRadio, PortOn>;
type StationLane =
    Circulation<StationWord<OwnFrame, Caps>, EndWord<OwnFrame, Caps>, STATION_COMMANDS>;

const ARBITER: usize = size_of::<ArbiterOf<'static, Station>>();
const MACHINE: usize = size_of::<MachineOf<'static, 'static, 'static, Station>>();
const CONTROLLER: usize = size_of::<ControllerOf<'static, 'static, 'static, 'static, Station>>();

/// All that the radio has in memory that a cache may stand before, in one static of the image's. `ENGINE` is
/// [`engine_octets`].
pub struct Places<T: Table, const ENGINE: usize, const PORT: usize> {
    level: MaybeUninit<Start<T, ENGINE, PORT>>,
    controller_ends: MaybeUninit<ControllerEnds>,
    controller_at_rest: MaybeUninit<ControllerAtRest<T>>,
    radio: RadioPlaces<T>,
    net: NetPlaces<T>,
    engine: Ground<ENGINE>,
    key: MaybeUninit<NewKey>,
    group: MaybeUninit<GroupWord>,
    facts: MaybeUninit<LinkFacts<Caps>>,
    radio_lane: RadioLane,
    station_lane: StationLane,
    desk: Desk<Caps>,
    curve: Exchange<Question<StationAsker>, Completion<StationAsker>>,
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
            key: MaybeUninit::uninit(),
            group: MaybeUninit::uninit(),
            facts: MaybeUninit::uninit(),
            radio_lane: Circulation::new(),
            station_lane: Circulation::new(),
            desk: Desk::new(),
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

/// What the station says of itself as it associates, of the image's set and of its receive side.
pub const ASSOCIATION: AssociationCapabilities =
    association::<Caps, RECEIVE_BUFFERS, LONGEST_RECEIVED>();

/// The application's numbers of the radio and of the station.
pub struct Numbers<C: InstanceChannel = On> {
    /// The channels that the scan visits, of the network's domain, with the most that is sent at beside what the
    /// domain, the board and the PHY allow; and the 40 MHz channels that a join of that width may tune.
    pub scan: Scanning<C>,
    pub wide_channels: &'static [C],
    /// What the port is made for before its first run is asked: any channel of the domain.
    pub first: C,
    pub station: StationPolicy,
    /// How long the scan listens on a channel, and where it ends.
    pub dwell: Duration,
    pub scan_ends: ScanEnds,
    pub skipped_absences: u8,
    pub access_point_margin: Decibels,
    /// Whether the radio sleeps between beacons.
    pub power_save: PowerSave,
    pub listen_interval: StationListenInterval,
    pub block_ack: &'static TxBlockAckPolicy,
    pub joins: StaPolicy,
}

/// Those of a radio with a station alone.
pub type Settings = session::Settings<On, Numbers>;

impl<C: InstanceChannel> Numbers<C> {
    /// What each station is built of.
    pub(crate) fn config(&self, address: OwnAddress) -> StaConfig<C> {
        StaConfig {
            address,
            channels: self.scan.channels,
            wide_channels: self.wide_channels,
            dwell: self.dwell,
            scan_ends: self.scan_ends,
            skipped_absences: self.skipped_absences,
            access_point_margin: self.access_point_margin,
            supported_rates: RATES,
            basic_rates: BASIC,
            association: &ASSOCIATION,
            power_save: self.power_save,
            listen_interval: self.listen_interval,
            tx_block_ack: Some(self.block_ack),
            policy: self.joins,
        }
    }
}

/// The rates of 802.11b and 802.11g, which the port sends and receives.
const RATES: Set<SupportedRate> = Set::all();
/// Those that a station of 2.4 GHz marks as basic.
///
/// SOURCE: IEEE Std 802.11-2024, 16.2.3.4: a station of the HR PHY has 1, 2, 5.5 and 11 Mb/s.
const BASIC: Set<SupportedRate> = SupportedRate::Dsss1M
    .set()
    .union(SupportedRate::Dsss2M.set())
    .union(SupportedRate::Cck5M5.set())
    .union(SupportedRate::Cck11M.set());

/// The rights of the controller's lanes.
pub struct LaneRights {
    radio: OfRadio,
    station: OfStation,
    units: OfUnits,
}

/// They, and the rights behind them.
pub fn lanes(rights: ProgramRights<OfImage>) -> (ProgramRights<OfPlaces>, LaneRights) {
    let (radio, rights) = rights.next();
    let (station, rights) = rights.next();
    let (units, rights) = rights.next();
    let lanes = LaneRights {
        radio,
        station,
        units,
    };
    (rights, lanes)
}

/// What the application has of its station.
pub type Handles = application::Handles<'static, Caps>;
/// The ends of the curve engine's owner.
pub type CurveAnswers = shared::CurveAnswers<StationAsker>;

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
    /// The port of the network behind the station.
    pub net: Nets<T>,
}

/// What the controller hears by and answers. It stays where its task has it: the controller's future borrows it.
pub struct ControllerEnds {
    ends: Ends<'static, Station, HEARD>,
    answers: Answers<'static, Caps>,
    stops: RadioStopAnswers<'static>,
}

/// The controller's side, in its place.
pub struct Controller<T: Table>(Occupied<'static, ControllerAtRest<T>>);

/// What the controller's future is made of.
struct ControllerAtRest<T: Table> {
    rest: AtRest<'static, Station>,
    secrets: (secret::Answers<'static>, secret::Curve<'static>),
    making: &'static mut MaybeUninit<secret::Making<'static>>,
    grounds: Grounds<'static, ARBITER, MACHINE, CONTROLLER>,
    told: &'static AtomicWaker,
    level: T::Notify,
    settings: &'static Settings,
    /// The station's.
    address: OwnAddress,
}

/// Put the radio together in `places` and `uncached`, over `dma`: nothing of it runs. `notify` pends the
/// data's level.
pub fn place<T: Table, const ENGINE: usize, const PORT: usize>(
    LaneRights {
        radio: of_radio,
        station: of_station,
        units: of_units,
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
    let (networks, net) = places.net.bridged(between, Interface::Station, &notify);
    let lane = places.radio_lane.split(Grant::of(of_radio));
    let of_the_station = places.station_lane.split(Grant::of(of_station));
    let Laid {
        level,
        session,
        units,
        blocks: [block],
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
            role: station::RadioEnd {
                commands: of_the_station.receive,
                ends: of_the_station.raise,
            },
            net: Net::<T>::new(networks),
            rf: settings.rf,
            cap: settings.role.scan.cap,
            first: settings.role.first.supported(),
        },
        &notify,
    );
    let (handles, answers) = places.desk.split();
    let (ask_curve, curve) = places.curve.split();
    Made {
        level,
        session,
        controller_ends: places.controller_ends.write(ControllerEnds {
            ends: Ends {
                radio: radio::ControllerEnd {
                    commands: lane.send,
                    ends: lane.take,
                },
                station: station::ControllerEnd {
                    commands: of_the_station.send,
                    ends: of_the_station.take,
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
                    station: StationTickets::of(of_the_station.tickets),
                    block,
                    link: &mut places.facts,
                    pairwise: &mut places.key,
                    group: &mut places.group,
                    curve: ask_curve,
                    under_the_port,
                },
                secrets: (secret_answers, ask_token),
                making,
                grounds: Grounds {
                    arbiter: &mut places.arbiter,
                    machine: &mut places.machine,
                    controller: &mut places.controller,
                },
                told,
                level: notify(),
                settings,
                address: OwnAddress::new(identity.addresses.station()),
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
            grounds,
            told,
            level,
            settings,
            address,
        } = at_rest;
        async move {
            let policies = Policies {
                arbiter: settings.arbiter,
                station: settings.role.station,
                radio: settings.failing,
            };
            let (events, drops) = (&mut (), &mut ());
            pinned!(
                served = application::serve(
                    Program {
                        ends,
                        answers,
                        stop: stops,
                        rest,
                        secrets,
                        making,
                        rounds: ROUNDS_A_TURN,
                        down: Release,
                    },
                    grounds,
                    (|| settings.role.config(address), &policies),
                    ControllerLent {
                        engines,
                        random,
                        events,
                        drops,
                    },
                    (told, &level),
                    timer,
                    GroupCapacity::<GROUPS>::new(),
                )
            );
            match served.await {}
        }
    }
}
