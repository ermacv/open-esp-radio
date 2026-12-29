//! A Wi-Fi station on the table's rows: the radio's level and its alarm, the MAC's handler, the curve's
//! engine, and the statics of all of it.

use core::convert::Infallible;

use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory_placement::{Next, Occupied, Place, Rights, pinned};
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_ieee802_wire::ethernet::LONGEST_PAYLOAD;
use oer_protocols_network_core::{Away, ImageNetwork, NetworkClaim};
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::crypto::{
    EccEngine, EccFact, EccRight, EccWaits, ecc_interrupt,
};
use oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;
use oer_soc_espressif_esp32s31_composition::start::{First, Hart0, StartFault, SystemClock};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{self as driver, MacRaise, mac_hand_over};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::EccClock;
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{
    Done, Ecc, EccMemories, EccParts, EccPlacement, EccSupply, split,
};
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{
    AlarmInterrupt, AlarmParts, Group0,
};
use oer_soc_espressif_esp32s31_hal::radio::clocks::Reference;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacInterruptEventRegisters;
use oer_soc_espressif_esp32s31_hal::radio::partitions::RadioHardware;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
use oer_soc_espressif_esp32s31_ieee80211 as radio;
use oer_soc_espressif_family_interrupt_table::signal::{FromHandler, IrqSignal};
use oer_soc_espressif_family_interrupt_table::{Closed, Here, Leaves, Line, Pend, WithPend};
use oer_soc_espressif_family_platform_executor::level::{self, LevelTimer, OwnLevel};
use oer_soc_espressif_family_platform_executor::{Executor, LevelNotify};

use crate::{EccToken, InterruptTable, RadioAlarmToken, RadioTask, WakeToken, WifiToken};

/// The radio level's line.
const RADIO_LINE: u8 = 17;
type RadioLinePend = LinePend<'static, RADIO_LINE>;
/// A pend of the radio's level by its timer's handler, or by a task below it.
type RadioPend = Pend<RadioTask, RadioAlarmToken, WakeToken, RadioLinePend, 0>;
/// The timer's interrupt with the pend that it raises.
pub(crate) type RadioAlarmPart = WithPend<AlarmInterrupt<Group0>, RadioPend>;
/// A pend of the radio's level by the MAC's handler.
type RadioFromWifi = Pend<RadioTask, WifiToken, WakeToken, RadioLinePend, 0>;
/// The MAC bank's events with what their handler raises.
pub(crate) type WifiPart =
    WithPend<MacInterruptEventRegisters, MacRaise<RadioFromWifi, RadioFromWifi>>;
/// The curve engine's end.
pub(crate) type EccPart = Done<EccPlacement>;

/// The timer's handler: its alarm acknowledged, the radio's task pended.
pub(crate) fn radio_alarm(alarm: &mut RadioAlarmPart, here: Here<'_, RadioAlarmToken>) -> Leaves {
    if alarm.part.acknowledge().came() {
        alarm.pend.from_handler(&here);
    }
    Leaves::Over
}

/// The MAC bank's handler.
pub(crate) fn wifi_interrupt(part: &mut WifiPart, here: Here<'_, WifiToken>) -> Leaves {
    driver::wifi_interrupt(&mut part.part, &mut part.pend, here)
}

type EccSignal = IrqSignal<Executor<Esp32s31, 0>, EccFact>;
oer_soc_espressif_family_platform_runtime::placed_static! {
    static CURVE_ENDED: EccSignal = IrqSignal::new::<FromHandler<EccToken>, WakeToken>(), in critical_data "wifi_curve";
}

/// The curve engine's handler: its end told.
pub(crate) fn ecc(done: &mut EccPart) -> Leaves {
    ecc_interrupt(done, &CURVE_ENDED);
    Leaves::Over
}

/// What an image hears of the engine's decisions: one of the `trace` class its chains, and any other nothing.
#[cfg(oer_trace)]
pub type Heard = radio::Chains;
#[cfg(not(oer_trace))]
pub type Heard = ();

/// The rows of this table that the radio is over.
pub struct Table;

impl radio::Table for Table {
    type Notify = LevelNotify<Esp32s31, RadioTask, RadioAlarmToken, WakeToken, RadioLinePend>;
    type Line<'h> = Closed<'h, WifiToken, 0>;
    #[cfg(not(feature = "network-on-hart-1"))]
    type Network = radio::BelowTheLevel;
    #[cfg(feature = "network-on-hart-1")]
    type Network = radio::OnItsOwnHart;
    type Copied = Away<'static, NetworkBrand, BLOCK>;
    type Heard = Heard;
}

const ENGINE: usize = radio::engine_octets::<Table>();
const PORT: usize = radio::parts_octets::<Table>();
type Places = radio::Places<Table, ENGINE>;

type OfPlaces = radio::OfPlaces;
type OfRing = Next<OfPlaces>;
type OfStages = Next<OfRing>;
type OfBetween = Next<OfStages>;
type OfPort = Next<OfBetween>;
type OfBridge = Next<OfPort>;
type OfSeen = Next<OfBridge>;
type OfFatal = Next<OfSeen>;
type OfStart = Next<OfFatal>;
type OfNetwork = Next<OfStart>;
/// The program's rights behind the station's.
pub type OfProgram = Next<OfNetwork>;

/// The network behind the station: the radio's level has places of its blocks to copy into.
pub type NetworkBrand = ImageNetwork<OfNetwork>;
/// The octets of its blocks: a whole packet of an Ethernet's.
pub const BLOCK: usize = LONGEST_PAYLOAD;

static PLACES: Place<OfPlaces, Places> = Place::new(Places::new());
oer_soc_espressif_family_contracts_layout::uncached_static! {
    static RING: core::mem::MaybeUninit<radio::Ring> = core::mem::MaybeUninit::uninit(), for OfRing, in "wifi_ring";
    static STAGES: radio::Stages = radio::Stages::new(), for OfStages, in "wifi_stages";
    static BETWEEN: radio::Between = radio::Between::new(), for OfBetween, in "wifi_between";
    static PARTS: oer_portable_memory_placement::Ground<PORT> = zeroed, for OfPort, in "wifi_port";
    static BRIDGE: radio::Bridge<Table> = radio::Bridge::new(), for OfBridge, in "wifi_bridge";
    /// What the MAC's handler latches, and the word of a fatal cause.
    static SEEN: Latch<MacInterruptSeenSet> = Latch::new(), for OfSeen, in "wifi_seen";
    static FATAL: AffineSpscQueue<u32, 1> = AffineSpscQueue::new(), for OfFatal, in "wifi_fatal";
}

/// What the radio's level is started with. It never ends.
pub(crate) struct RadioStart {
    start: radio::Start<Table, ENGINE, PORT>,
    line: Line<WifiToken>,
    alarm: Timg0LevelAlarm<RadioAlarmToken>,
    clock: SystemClock,
}
/// The level's start, until its task takes it out.
static START: Place<OfStart, core::mem::MaybeUninit<RadioStart>> =
    Place::new(core::mem::MaybeUninit::uninit());

pub(crate) type RadioRun = impl core::future::Future<Output = Infallible>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) RadioLevel: RadioTask, Esp32s31 {
        start: Occupied<'static, RadioStart>, future: RadioRun, output: Infallible,
    } = radio_run;
}

/// The radio level's one task, under its timer's driver.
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
        pinned!(
            body = async {
                pinned!(mut served = radio::radio_level(start, line.closed(own.hart()), &timer));
                core::future::poll_fn(|cx| {
                    let begun = oer_portable_machine_riscv::cycle32().count();
                    let ended = served.as_mut().poll(cx);
                    driver::measure::pass(
                        oer_portable_machine_riscv::cycle32()
                            .count()
                            .wrapping_sub(begun),
                    );
                    ended
                })
                .await
            }
        );
        let mut alarm = alarm.on(own.hart());
        level::drive(&timer, &mut alarm, body).await
    }
}

/// The rows' tokens.
pub struct Rows {
    pub radio: RadioTask,
    pub radio_alarm: RadioAlarmToken,
    pub wifi: WifiToken,
    pub ecc: EccToken,
}

/// The devices.
pub struct Devices {
    pub radio: RadioHardware,
    /// The radio's share of the clock tree (`Shares::radio`).
    pub reference: Reference,
    pub mac_events: MacInterruptEventRegisters,
    /// The timer of the radio's level.
    pub alarm: AlarmParts<Group0>,
    pub ecc: EccParts,
    pub pend_lines: PendLines<'static>,
    pub cycles: CycleCounter,
}

/// The station, each part for its task. The radio's level runs already, and has nothing to do until the
/// controller asks.
pub struct Station {
    pub session: radio::Session<Table>,
    pub controller: radio::Controller<Table>,
    pub curve: Curve,
    /// The application's ends.
    pub asks: radio::Asks,
    /// The application's end for the secret of a network.
    pub secrets: radio::Asker<'static>,
    /// The application's end for what the radio's level counted.
    pub counted: radio::CountedAsks<Table>,
    /// The right to make the network behind the station.
    pub network: NetworkClaim<NetworkBrand>,
    /// The port that it has.
    pub net: &'static mut radio::NetPort<Table>,
}

/// The curve's engine, off, with those that ask it.
pub struct Curve {
    ecc: Ecc<EccPlacement, EccRight<EccToken, 0>>,
    memories: EccMemories,
    answers: radio::CurveAnswers,
    cycles: CycleCounter,
}

impl Curve {
    /// The engine's owner, which its task awaits for good: the accelerator on `clock`.
    pub fn run(self, clock: EccClock<'_>, timer: impl Timer) -> impl Future<Output = ()> {
        let Self {
            mut ecc,
            mut memories,
            answers,
            cycles,
        } = self;
        async move {
            let mut engine: EccEngine<'_, EccToken, 0, _, _> = EccEngine::new(
                &mut ecc,
                EccSupply::new(clock, &mut memories),
                EccWaits::new(&CURVE_ENDED, timer),
                cycles,
            );
            radio::curve(&mut engine, answers).await;
        }
    }
}

/// Bind the rows, put the station together in its places and start the radio's level. No register of the
/// radio is written.
///
/// # Errors
///
/// What the station is made over does not fit: by its name.
pub fn start(
    hart: &Hart0<InterruptTable>,
    rights: Rights<First>,
    rows: Rows,
    devices: Devices,
    (identity, clock): (radio::Identity, SystemClock),
    settings: &'static radio::Settings,
) -> Result<(Station, Rights<OfProgram>), StartFault> {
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
    let (mut radio_line, resting, bound) = level::bind::<RadioLevel, _, 0, _>(router, rows.radio);
    let pend = || RadioPend::of_task(&bound, pend_lines.line::<RADIO_LINE>());
    let from_wifi = || RadioFromWifi::of_task(&bound, pend_lines.line::<RADIO_LINE>());

    let (dma, rights) = radio::Dma::take(rights);
    let (rights, places) = radio::lanes(rights);
    let (at, rights) = rights.next();
    let (ring, rights) = rights.next();
    let (stages, rights) = rights.next();
    let (between, rights) = rights.next();
    let (port, rights) = rights.next();
    let (bridge, rights) = rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (of_network, rights) = rights.next();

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
        rows.radio_alarm,
        RadioAlarmPart {
            part: alarm.interrupt,
            pend: pend(),
        },
    );
    let made = radio::place(
        places,
        PLACES.take(at),
        radio::Uncached {
            ring: RING.take(ring),
            stages: STAGES.take(stages),
            between: BETWEEN.take(between),
            port: PARTS.take(port),
            bridge: BRIDGE.take(bridge),
        },
        dma,
        radio::Found {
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
    let radio::Made {
        level,
        session,
        controller,
        curve,
        asks,
        secrets,
        counted,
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
    let right = EccRight::new(router.bind(rows.ecc, done), hart.on_hart());
    radio_line.start(
        resting,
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
    let station = Station {
        session,
        controller,
        curve: Curve {
            ecc: block.served(right),
            memories,
            answers: curve,
            cycles,
        },
        asks,
        secrets,
        counted,
        network: NetworkClaim::of(of_network),
        net,
    };
    Ok((station, rights))
}
