//! A radio on the table's rows: the data's level and its alarm, the MAC's handler, the curve's engine, and the statics of
//! all of it. An image's radio is a station, an access point, or both, and what is the role's is its module's of
//! [`shared`]: which one, the image's feature says.

use core::convert::Infallible;

use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory_placement::{Next, Occupied, Place, Rights, pinned};
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_ieee802_wire::ethernet::LONGEST_PAYLOAD;
use oer_protocols_network_core::{Away, ImageNetwork, NetworkClaim};
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::crypto::{
    self, EccEngine, EccEvents, EccHears, EccRight, EccWaits,
};
use oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;
use oer_soc_espressif_esp32s31_composition::start::{First, Hart0, SystemClock};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::Reference;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::MacInterruptEventRegisters;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{self as driver, MacRaise, mac_hand_over};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::EccClock;
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{
    Ecc, EccMemories, EccParts, EccPlacement, EccSupply, split,
};
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{
    AlarmInterrupt, AlarmParts, Group0,
};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::RadioParts;
use oer_soc_espressif_esp32s31_ieee80211 as shared;
#[cfg(all(feature = "access-point", not(feature = "station-and-access-point")))]
use oer_soc_espressif_esp32s31_ieee80211::access_point as role;
#[cfg(all(feature = "station", not(feature = "access-point")))]
use oer_soc_espressif_esp32s31_ieee80211::station as role;
#[cfg(feature = "station-and-access-point")]
use oer_soc_espressif_esp32s31_ieee80211::station_and_access_point as role;
use oer_soc_espressif_family_interrupt_table::{Closed, Here, Leaves, Line, Pend, WithPend};
use oer_soc_espressif_family_platform_executor::account::in_handler;
use oer_soc_espressif_family_platform_executor::level::{self, LevelTimer, OwnLevel};
use oer_soc_espressif_family_platform_executor::{HandlerNotify, LevelNotify};

use crate::{DataAlarmToken, DataTask, EccToken, InterruptTable, WakeToken, WifiToken};

#[cfg(all(
    feature = "station",
    feature = "access-point",
    not(feature = "station-and-access-point")
))]
compile_error!(
    "the radio of an image is one of `station`, `access-point` and `station-and-access-point`"
);

/// The data level's line.
const DATA_LINE: u8 = 17;
type DataLinePend = LinePend<'static, DATA_LINE>;
/// A pend of the data's level by its timer's handler, or by a task below it.
type DataPend = Pend<DataTask, DataAlarmToken, WakeToken, DataLinePend, 0>;
/// The curve engine's end, with what tells it.
pub(crate) type EccPart = crypto::EccPart<HandlerNotify<Esp32s31>>;
/// The timer's interrupt with the pend that it raises.
pub(crate) type DataAlarmPart = WithPend<AlarmInterrupt<Group0>, DataPend>;
/// A pend of the data's level by the MAC's handler.
type DataFromWifi = Pend<DataTask, WifiToken, WakeToken, DataLinePend, 0>;
/// The MAC bank's events with what their handler raises.
pub(crate) type WifiPart =
    WithPend<MacInterruptEventRegisters, MacRaise<DataFromWifi, DataFromWifi>>;

/// The timer's handler: its alarm acknowledged, the data's task pended.
pub(crate) fn data_alarm(alarm: &mut DataAlarmPart, here: Here<'_, DataAlarmToken>) -> Leaves {
    in_handler(|| {
        if alarm.part.acknowledge().came() {
            alarm.pend.from_handler(&here);
        }
        Leaves::Over
    })
}

/// The MAC bank's handler.
pub(crate) fn wifi_interrupt(part: &mut WifiPart, here: Here<'_, WifiToken>) -> Leaves {
    in_handler(|| driver::wifi_interrupt(&mut part.part, &mut part.pend, here))
}

/// What an image hears of the engine's decisions: one of the `trace` class its chains, and any other nothing.
#[cfg(oer_trace)]
pub type Heard = shared::Chains;
#[cfg(not(oer_trace))]
pub type Heard = ();

/// The rows of this table that the radio is over.
pub struct Table;

impl shared::Table for Table {
    type Notify = LevelNotify<Esp32s31, DataTask, DataAlarmToken, WakeToken, DataLinePend>;
    type Line<'h> = Closed<'h, WifiToken, 0>;
    #[cfg(not(feature = "network-on-hart-1"))]
    type Network = shared::BelowTheLevel;
    #[cfg(feature = "network-on-hart-1")]
    type Network = shared::OnItsOwnHart;
    type Copied = Away<'static, NetworkBrand, BLOCK>;
    type Heard = Heard;
}

#[cfg(feature = "station-and-access-point")]
impl role::TableOfBoth for Table {
    type CopiedForOurs = Away<'static, OursNetworkBrand, BLOCK>;
}

const _: () = shared::checks_the_network_s_place::<Table, role::NetPort<Table>>();
#[cfg(feature = "station-and-access-point")]
const _: () = shared::checks_the_network_s_place::<role::Ours<Table>, role::OursNetPort<Table>>();
const ENGINE: usize = role::engine_octets::<Table>();
const PORT: usize = size_of::<role::Parts<'static, Table>>();
type Places = role::Places<Table, ENGINE, PORT>;

type OfPlaces = role::OfPlaces;
type OfRing = Next<OfPlaces>;
type OfStages = Next<OfRing>;
type OfBetween = Next<OfStages>;
type OfPort = Next<OfBetween>;
type OfBridge = Next<OfPort>;
type OfSeen = Next<OfBridge>;
type OfFatal = Next<OfSeen>;
type OfStart = Next<OfFatal>;
type OfCurve = Next<OfStart>;
type OfNetwork = Next<OfCurve>;
/// The program's rights behind the radio's.
#[cfg(not(feature = "station-and-access-point"))]
pub type OfProgram = Next<OfNetwork>;
#[cfg(feature = "station-and-access-point")]
type OfOursNetwork = Next<OfNetwork>;
/// The program's rights behind the radio's.
#[cfg(feature = "station-and-access-point")]
pub type OfProgram = Next<OfOursNetwork>;
/// The network behind our access point, where the radio is a station's too.
#[cfg(feature = "station-and-access-point")]
pub type OursNetworkBrand = ImageNetwork<OfOursNetwork>;

/// The network behind the radio: the data's level has places of its blocks to copy into.
pub type NetworkBrand = ImageNetwork<OfNetwork>;
/// The octets of its blocks: a whole packet of an Ethernet's.
pub const BLOCK: usize = LONGEST_PAYLOAD;

static PLACES: Place<OfPlaces, Places> = Place::new(Places::new());
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static RING: core::mem::MaybeUninit<role::Ring> = core::mem::MaybeUninit::uninit(), for OfRing, in "wifi_ring";
    static STAGES: role::Stages = role::Stages::new(), for OfStages, in "wifi_stages";
    static BETWEEN: role::Between = role::Between::new(), for OfBetween, in "wifi_between";
    static PARTS: oer_portable_memory_placement::Ground<PORT> = zeroed, for OfPort, in "wifi_port";
    static BRIDGE: role::Bridge<Table> = role::Bridge::new(), for OfBridge, in "wifi_bridge";
    /// What the MAC's handler latches, and the word of a fatal cause.
    static SEEN: Latch<MacInterruptSeenSet> = Latch::new(), for OfSeen, in "wifi_seen";
    static FATAL: AffineSpscQueue<u32, 1> = AffineSpscQueue::new(), for OfFatal, in "wifi_fatal";
}

/// What the data's level is started with. It never ends.
pub(crate) struct RadioStart {
    start: Occupied<'static, role::Start<Table, ENGINE, PORT>>,
    line: Line<WifiToken>,
    alarm: Timg0LevelAlarm<DataAlarmToken>,
    clock: SystemClock,
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    /// What the curve engine's handler tells it.
    static CURVE: Place<OfCurve, EccEvents<HandlerNotify<Esp32s31>>> = Place::new(EccEvents::new()), in critical_data "wifi_curve";
}
/// The level's start, until its task takes it out.
static START: Place<OfStart, core::mem::MaybeUninit<RadioStart>> =
    Place::new(core::mem::MaybeUninit::uninit());

pub(crate) type RadioRun = impl core::future::Future<Output = Infallible>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) DataLevel: DataTask, Esp32s31 {
        start: Occupied<'static, RadioStart>, future: RadioRun,
    } = radio_run;
}

/// The data level's one task, under its timer's driver.
#[define_opaque(RadioRun)]
fn radio_run(start: Occupied<'static, RadioStart>, own: OwnLevel) -> RadioRun {
    async move {
        let (start, _place) = start.vacate();
        let RadioStart {
            start,
            mut line,
            mut alarm,
            clock,
        } = start;
        let timer = LevelTimer::new(clock);
        pinned!(served = role::data_level(start, line.closed(own.hart()), &timer));
        let mut alarm = alarm.on(own.hart());
        level::drive(&timer, &mut alarm, served).await
    }
}

/// The rows' tokens.
pub struct Rows {
    pub data: DataTask,
    pub data_alarm: DataAlarmToken,
    pub wifi: WifiToken,
    pub ecc: EccToken,
}

/// The devices.
pub struct Devices {
    pub radio: RadioParts,
    /// The radio's share of the clock tree (`Shares::radio`).
    pub reference: Reference,
    pub mac_events: MacInterruptEventRegisters,
    /// The timer of the data's level.
    pub alarm: AlarmParts<Group0>,
    pub ecc: EccParts,
    pub pend_lines: PendLines<'static>,
    pub cycles: CycleCounter,
}

/// The radio, each part for its task. The data's level runs already, and has nothing to do until the
/// controller asks.
pub struct Parts {
    pub session: shared::Session<Table>,
    pub controller: role::Controller<Table>,
    /// What its future borrows, in its place.
    pub controller_ends: &'static mut role::ControllerEnds,
    pub curve: Curve,
    /// What the application has of its role.
    pub handles: role::Handles,
    /// The application's end for the secret of a network.
    pub secrets: shared::Asker<'static>,
    /// The application's end for what the data's level counted.
    pub counted: shared::CountedAsks<Table>,
    /// The application's handle of the radio, whatever its role does.
    pub radio: shared::Radio<'static>,
    /// The right to make the network behind the radio, of both roles the station's.
    pub network: NetworkClaim<NetworkBrand>,
    /// The same of that behind our access point.
    #[cfg(feature = "station-and-access-point")]
    pub ours: NetworkClaim<OursNetworkBrand>,
    /// The port that it has, or of both roles each its own.
    pub net: role::Nets<Table>,
}

/// The curve's engine, off, with those that ask it.
pub struct Curve {
    ecc: Ecc<EccPlacement, EccRight<EccToken, 0>>,
    memories: EccMemories,
    hears: EccHears<HandlerNotify<Esp32s31>>,
    answers: role::CurveAnswers,
    cycles: CycleCounter,
}

impl Curve {
    /// The engine's owner, which its task awaits for good: the accelerator on `clock`.
    pub fn run(self, clock: EccClock<'_>, timer: impl Timer) -> impl Future<Output = ()> {
        let Self {
            mut ecc,
            mut memories,
            mut hears,
            answers,
            cycles,
        } = self;
        async move {
            let mut engine: EccEngine<'_, EccToken, 0, _, _> = EccEngine::new(
                &mut ecc,
                EccSupply::new(clock, &mut memories),
                EccWaits::new(&mut hears, timer),
                cycles,
            );
            shared::curve(&mut engine, answers).await;
        }
    }
}

/// Bind the rows, put the radio together in its places and start the data's level. No register of the
/// radio is written.
pub fn start(
    hart: &Hart0<InterruptTable>,
    rights: Rights<First>,
    rows: Rows,
    devices: Devices,
    (identity, clock): (shared::Identity, SystemClock),
    settings: &'static role::Settings,
) -> (Parts, Rights<OfProgram>) {
    let Devices {
        radio: hardware,
        reference,
        mac_events,
        alarm,
        ecc,
        pend_lines,
        cycles,
    } = devices;
    let router = hart.router();
    let (data_line, bound) = level::bind::<DataLevel, _, 0, _>(router, rows.data);
    let pend = || DataPend::of_task(&bound, pend_lines.line::<DATA_LINE>());
    let from_wifi = || DataFromWifi::of_task(&bound, pend_lines.line::<DATA_LINE>());

    let (dma, rights) = role::dma(rights);
    let (rights, places) = role::lanes(rights);
    let (at, rights) = rights.next();
    let (ring, rights) = rights.next();
    let (stages, rights) = rights.next();
    let (between, rights) = rights.next();
    let (port, rights) = rights.next();
    let (bridge, rights) = rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (curve_right, rights) = rights.next();
    let (of_network, rights) = rights.next();
    #[cfg(feature = "station-and-access-point")]
    let (of_ours, rights) = rights.next();

    let (raise, seen) = mac_hand_over(
        SEEN.take(seen).into_mut(),
        FATAL.take(fatal).into_mut(),
        from_wifi(),
        from_wifi(),
    );
    let line = router.bind(
        rows.wifi,
        WifiPart {
            part: mac_events,
            pend: raise,
        },
    );
    let alarm_line = router.bind(
        rows.data_alarm,
        DataAlarmPart {
            part: alarm.interrupt,
            pend: pend(),
        },
    );
    let made = role::place(
        places,
        PLACES.take(at),
        role::Uncached {
            ring: RING.take(ring),
            stages: STAGES.take(stages),
            between: BETWEEN.take(between),
            port: PARTS.take(port),
            bridge: BRIDGE.take(bridge),
        },
        dma,
        shared::Found {
            radio: hardware,
            reference,
            seen,
            identity,
            cycles,
            clock,
        },
        settings,
        || LevelNotify::new(pend()),
    );
    let role::Made {
        level,
        session,
        controller,
        controller_ends,
        curve,
        handles,
        secrets,
        counted,
        radio,
        net,
    } = made;

    let EccParts {
        engine,
        operands,
        status,
        memories,
        ..
    } = ecc;
    let (block, done) = split(engine, operands, status);
    let (ends, hears) = CURVE.take(curve_right).split();
    let done = WithPend {
        part: done,
        pend: ends,
    };
    let right = EccRight::new(router.bind(rows.ecc, done), hart.on_hart());
    // Nobody stops the data's level: it lives as long as the program, and this returns.
    data_line.start_for_good(
        Occupied::fill(
            START.take(level_start),
            RadioStart {
                start: level,
                line,
                alarm: Timg0LevelAlarm::new(alarm.alarm, alarm_line),
                clock,
            },
        ),
        &hart.on_hart(),
    );
    let parts = Parts {
        session,
        controller,
        controller_ends,
        curve: Curve {
            ecc: block.served(right),
            memories,
            hears,
            answers: curve,
            cycles,
        },
        handles,
        secrets,
        counted,
        radio,
        network: NetworkClaim::of(of_network),
        #[cfg(feature = "station-and-access-point")]
        ours: NetworkClaim::of(of_ours),
        net,
    };
    (parts, rights)
}
