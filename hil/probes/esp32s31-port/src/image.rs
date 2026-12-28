//! The program's start: the radio's session and the console on the application's level, the port on
//! the radio's level, below the MAC's handler, which counts each chain's end that it sees.

use core::{
    convert::Infallible,
    mem::MaybeUninit,
    sync::atomic::{AtomicU32, Ordering},
};
use oer_ip_espressif_wifi_mac_block::events::{
    Behind, MacEvents, MacInterruptSeen, MacInterruptSeenSet,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacInterruptEventRegisters;

use oer_hil_agent::lanes::{LanePlace, Lanes, Logs};
use oer_hil_agent::lent;
use oer_hil_services_wifi_port::{self as service, Request};
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AtomicWaker, Latch, WakingSpscQueue, WakingSpscReceiver, exchange::Exchange,
};
use oer_portable_memory_placement::{Next, Occupied, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_protocols_host_link_line::text;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    addresses::Addresses,
    level_alarm::Timg0LevelAlarm,
    platform::Entropy,
    start::{Alarm0, Chip, First, StartFault, Time, Timer, Wake0, restart_chip},
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    self as driver, MacRaise, link::Link, mac_hand_over,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, PhyPlace, wait::PhyTimer};
use oer_soc_espressif_esp32s31_drivers_radio_session::{self as session, Release};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        system_timer::SystimerAlarm1,
        timer_group::{AlarmInterrupt, Group0},
        usb_serial_jtag::ConsoleInterrupt,
    },
    radio::phy::power_words::ModemBus,
    system::{cores::Cores, platform::LinePend},
};
use oer_soc_espressif_family_interrupt_table::{Here, Leaves, Pend, TaskPart, WithPend};
use oer_soc_espressif_family_platform_executor::{
    LevelNotify, LevelTimer, OwnLevel, Root, Waits, level,
};

use crate::ask::{Ask, Reply};
use crate::lines::{LINES, Lines};
use crate::memory::Memory;
use crate::network::{self, Network, Order, Said};
use crate::owner::Owner;
use crate::radio::{self, Identity, PortParts, Radio};
use crate::run::{self, Around};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_executor: 2; radio: 4; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    radio: RadioTask = TaskPart => RadioLevel, line 17, context radio_executor, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio, hart 0, Hardware;
    // Four words, no state: the handler's ends of its two hand-overs and two pends of the port's
    // task, which serves the ring itself.
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio, hart 0, Hardware, words 4;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
}

/// The radio level's line.
type RadioLinePend = LinePend<'static, 17>;
/// A pend of the radio level by its timer's handler, or by a task below it.
type RadioPend = Pend<RadioTask, RadioAlarm, WakeToken, RadioLinePend, 0>;
/// The timer's interrupt with the pend that it raises.
pub(crate) type RadioAlarmPart = WithPend<AlarmInterrupt<Group0>, RadioPend>;
/// The radio level's notify, by a task of the application's.
pub(crate) type RadioNotify =
    LevelNotify<Esp32s31, RadioTask, RadioAlarm, WakeToken, RadioLinePend>;
/// A pend of the radio level by the MAC's handler.
type RadioFromWifi = Pend<RadioTask, WifiIrq, WakeToken, RadioLinePend, 0>;
/// The MAC bank's events with what their handler raises.
pub(crate) type WifiPart =
    WithPend<MacInterruptEventRegisters, MacRaise<RadioFromWifi, RadioFromWifi>>;

/// The timer's handler: its alarm acknowledged, the radio's task pended.
pub(crate) fn radio_alarm(alarm: &mut RadioAlarmPart, here: Here<'_, RadioAlarm>) -> Leaves {
    let [_, timer] = &ENTRIES;
    timer.fetch_add(1, Ordering::Relaxed);
    if alarm.part.acknowledge().came() {
        alarm.pend.from_handler(&here);
    }
    Leaves::Over
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The samples of the MAC's handler that held a chain's end.
    static ENDS: AtomicU32 = AtomicU32::new(0), in critical_data "port_probe_ends";
    /// A measure: the entries of the MAC's handler and of the timer's.
    pub(crate) static ENTRIES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)], in critical_data "port_probe_entries";
}

/// The chains' ends that the handler has seen.
pub(crate) fn ends() -> u32 {
    // ORDERING: the count is written by the handler and read by the task that it pends, on one
    // hart; nothing is published with it.
    ENDS.load(Ordering::Relaxed)
}

/// The MAC's events as the port's handler reads them, a chain's end counted: the probe's own.
struct Counted<'a>(&'a mut MacInterruptEventRegisters);

impl MacEvents for Counted<'_> {
    type Status = <MacInterruptEventRegisters as MacEvents>::Status;
    type Cleared = <MacInterruptEventRegisters as MacEvents>::Cleared;

    fn status(&self) -> Self::Status {
        let status = MacEvents::status(&*self.0);
        // The look behind a clear, which finds nothing but for an event that came meanwhile.
        if status.is_empty() {
            return status;
        }
        let seen = <MacInterruptEventRegisters as MacEvents>::seen(&status);
        {
            let bits = status.bits();
            let cause = bits >> 5 & 1 | (bits >> 14 & 1) << 1 | (bits >> 24 & 1) << 2;
            oer_portable_machine_riscv::steps::event(if cause == 0 { 8 } else { cause }, 0);
        }
        if seen.contains(MacInterruptSeen::RxSuccess) {
            let landed = &oer_portable_machine_riscv::steps::LANDED;
            if landed.load(Ordering::Relaxed) == 0 {
                landed.store(
                    oer_portable_machine_riscv::cycle32().count() | 1,
                    Ordering::Relaxed,
                );
            }
        }
        let ends = [
            MacInterruptSeen::TxComplete,
            MacInterruptSeen::TxTimeout,
            MacInterruptSeen::TxQueueCollision,
        ];
        if ends.into_iter().any(|end| seen.contains(end)) {
            // ORDERING: as at `ends`.
            ENDS.fetch_add(1, Ordering::Relaxed);
        }
        status
    }
    fn seen(status: &Self::Status) -> MacInterruptSeenSet {
        <MacInterruptEventRegisters as MacEvents>::seen(status)
    }
    fn acknowledge(&mut self, status: Self::Status) -> Self::Cleared {
        MacEvents::acknowledge(self.0, status)
    }
    fn behind(status: &Self::Status, cleared: Self::Cleared) -> Behind {
        <MacInterruptEventRegisters as MacEvents>::behind(status, cleared)
    }
    fn raw_word(&self) -> u32 {
        MacEvents::raw_word(&*self.0)
    }
}

/// The MAC bank's handler: the port's, over the counted events.
pub(crate) fn wifi_interrupt(part: &mut WifiPart, here: Here<'_, WifiIrq>) -> Leaves {
    let [mac, _] = &ENTRIES;
    mac.fetch_add(1, Ordering::Relaxed);
    driver::wifi_interrupt(&mut Counted(&mut part.part), &mut part.pend, here)
}

/// A measure: the cycles, the instructions and the polls of the radio's level.
pub(crate) static LEVEL: [core::sync::atomic::AtomicU32; 3] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 3];

/// What the radio level's task is started with. It never ends.
pub(crate) struct RadioStart {
    pub(crate) around: Around,
    pub(crate) lines: Lines,
    pub(crate) alarm: Timg0LevelAlarm<RadioAlarm>,
    pub(crate) memory: Memory,
    pub(crate) clock: crate::LevelClock,
}

pub(crate) type RadioRun = impl core::future::Future<Output = Infallible>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) RadioLevel: RadioTask, Esp32s31 {
        start: Occupied<'static, RadioStart>, future: RadioRun, output: Infallible,
    } = radio_run;
}

/// The radio level's one task: the port, under its timer's driver.
#[define_opaque(RadioRun)]
fn radio_run(start: Occupied<'static, RadioStart>, own: OwnLevel) -> RadioRun {
    async move {
        // Kept whole where it lies between the waits.
        let (mut start, _place) = start.vacate();
        let timer = LevelTimer::new(start.clock);
        pinned!(
            body = async {
                pinned!(
                    mut served = run::serve(
                        (&mut start.around, &mut start.lines, own.hart()),
                        start.memory,
                        &timer,
                    )
                );
                // A measure: what the level's polls take, the handlers above them with them.
                core::future::poll_fn(|cx| {
                    let (cycles, ran) = (
                        oer_portable_machine_riscv::cycle32().count(),
                        oer_portable_machine_riscv::instret32(),
                    );
                    let end = served.as_mut().poll(cx);
                    let [of, instructions, polls] = &LEVEL;
                    let cycles = oer_portable_machine_riscv::cycle32()
                        .count()
                        .wrapping_sub(cycles);
                    of.fetch_add(cycles, Ordering::Relaxed);
                    let ran = oer_portable_machine_riscv::instret32().wrapping_sub(ran);
                    instructions.fetch_add(ran, Ordering::Relaxed);
                    polls.fetch_add(1, Ordering::Relaxed);
                    end
                })
                .await
            }
        );
        let mut alarm = start.alarm.on(own.hart());
        level::drive(&timer, &mut alarm, body).await
    }
}

/// What the host is answered.
#[derive(Clone)]
pub(crate) enum Answer {
    BroughtUp(service::BroughtUp),
    Joined(service::Joined),
    BssStarted(service::BssStarted),
    GroupHeard(service::GroupHeard),
    GroupSent(service::GroupSent),
    RateSet(service::RateSet),
    ChannelWatched(service::ChannelWatched),
    Gathered(service::Gathered),
    Watched(service::Watched),
    Streamed(service::Streamed),
    Pinged(service::Pinged),
    Weakened(service::Weakened),
    Relays(service::Relays),
    Relayed(service::Relayed),
    Probed(service::Probed),
    Listening(service::Listening),
    Agreed(service::Agreed),
    Renewed(service::Renewed),
    Left(service::Left),
    InterfaceEnded(service::InterfaceEnded),
    MovedUnder(service::MovedUnder),
    Sent(service::Sent),
    Taken(service::Taken),
    Lines(service::LinesTaken),
    Stopped(service::Stopped),
    Moved(service::Moved),
    Reinstalled(service::Reinstalled),
    Ending(service::Ending),
}

impl oer_hil_agent::serve::Answer for Answer {
    fn write<'f>(
        &self,
        frame: oer_hil_agent::serve::Frame<'f>,
    ) -> oer_hil_agent::serve::Written<'f> {
        match self {
            Self::BroughtUp(answer) => frame.write(answer),
            Self::Joined(answer) => frame.write(answer),
            Self::BssStarted(answer) => frame.write(answer),
            Self::GroupHeard(answer) => frame.write(answer),
            Self::GroupSent(answer) => frame.write(answer),
            Self::RateSet(answer) => frame.write(answer),
            Self::ChannelWatched(answer) => frame.write(answer),
            Self::Gathered(answer) => frame.write(answer),
            Self::Watched(answer) => frame.write(answer),
            Self::Streamed(answer) => frame.write(answer),
            Self::Pinged(answer) => frame.write(answer),
            Self::Weakened(answer) => frame.write(answer),
            Self::Relays(answer) => frame.write(answer),
            Self::Relayed(answer) => frame.write(answer),
            Self::Probed(answer) => frame.write(answer),
            Self::Listening(answer) => frame.write(answer),
            Self::Agreed(answer) => frame.write(answer),
            Self::Renewed(answer) => frame.write(answer),
            Self::Left(answer) => frame.write(answer),
            Self::InterfaceEnded(answer) => frame.write(answer),
            Self::MovedUnder(answer) => frame.write(answer),
            Self::Sent(answer) => frame.write(answer),
            Self::Taken(answer) => frame.write(answer),
            Self::Lines(answer) => frame.write(answer),
            Self::Stopped(answer) => frame.write(answer),
            Self::Moved(answer) => frame.write(answer),
            Self::Reinstalled(answer) => frame.write(answer),
            Self::Ending(answer) => frame.write(answer),
        }
    }
}

/// How a wait of either end of [`ENDINGS`] is told: both run on the application's level.
type Told = AtomicWaker;

/// How long an answer has to leave before the program ends.
const LEAVES: Duration = Duration::from_millis(50);

/// End the program as the host asked it, once its answer is out. The radio is told nothing: it
/// runs, and receives.
async fn end(
    mut asked: WakingSpscReceiver<'static, service::Way, 1, Told, Told>,
    timer: Timer<'_>,
    cores: Cores,
) -> ! {
    let way = loop {
        if let Some(way) = asked.try_receive() {
            break way;
        }
        asked.ready().await;
    };
    if let Some(left) = timer.now().checked_add(LEAVES) {
        timer.wait_until(left).await;
    }
    match way {
        service::Way::Restart => restart_chip(cores),
        service::Way::Trapped => oer_portable_machine_riscv::illegal_instruction(),
    }
}

/// What is answered beside the port: how the program found the radio.
struct Observing {
    started: service::Started,
}

impl service::Observer for Observing {
    fn ask_start(&mut self, _: service::AskStart) -> service::Started {
        self.started
    }
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the port's requests.
    KEYS = [Request]
}
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

static WRITER: Place<First, oer_hil_agent::Writer> = Place::new(oer_hil_agent::Writer::new());
type OfRadio = Next<First>;
static RADIO: Place<OfRadio, MaybeUninit<Radio>> = Place::new(MaybeUninit::uninit());
type OfLink = Next<OfRadio>;
static LINK: Place<OfLink, MaybeUninit<Link<RadioNotify>>> = Place::new(MaybeUninit::uninit());
type OfCommands = Next<OfLink>;
static COMMANDS: Place<OfCommands, MaybeUninit<lent::Lent<'static, Ask, Reply, RadioNotify>>> =
    Place::new(MaybeUninit::uninit());
type OfAnswer = Next<OfCommands>;
/// The place of the host's answers. What lies there first is nobody's, and so in the two below.
static ANSWER: Place<OfAnswer, Answer> = Place::new(Answer::Ending(service::Ending::Ends));
type OfReply = Next<OfAnswer>;
/// The place of the radio level's.
static REPLY: Place<OfReply, Reply> = Place::new(Reply::Hung);
type OfOrders = Next<OfReply>;
/// What the console's task asks of the network, and the place of its answers.
static ORDERS: Place<OfOrders, lent::Lent<'static, Order, Said>> =
    Place::new(lent::exchange(AtomicWaker::new()));
type OfSaid = Next<OfOrders>;
static SAID: Place<OfSaid, Said> = Place::new(Said::Done);
type OfNetwork = Next<OfSaid>;
static NETWORK: Place<OfNetwork, MaybeUninit<Network>> = Place::new(MaybeUninit::uninit());
type OfStart = Next<OfNetwork>;
/// The level's start, until the task takes it out.
static START: Place<OfStart, MaybeUninit<RadioStart>> = Place::new(MaybeUninit::uninit());
type OfSeen = Next<OfStart>;
static SEEN: Place<OfSeen, Latch<MacInterruptSeenSet>> = Place::new(Latch::new());
type OfFatal = Next<OfSeen>;
static FATAL: Place<OfFatal, AffineSpscQueue<u32, 1>> = Place::new(AffineSpscQueue::new());
type OfRelease = Next<OfFatal>;
static RELEASE: Place<OfRelease, Exchange<Release, ()>> = Place::new(Exchange::new());
type OfEnds = Next<OfRelease>;
static ENDINGS: Place<OfEnds, WakingSpscQueue<service::Way, 1, Told, Told>> =
    Place::new(WakingSpscQueue::new());
type OfLane = Next<OfEnds>;
/// The lane of the radio's task. The host asks for its lines, or it is off.
static LANE: Place<OfLane, LanePlace<LINES>> = Place::new(LanePlace::new(Logs::WhenAsked));
/// The port's own places, from here on ([`run::Memory::take`]).
pub(crate) type OfPort = Next<OfLane>;

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
        radio: radio_token,
        radio_alarm: radio_alarm_token,
        wifi,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy
        .random()
        .map_err(|_| oer_soc_espressif_family_platform_runtime::name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse)
        .map_err(|_| oer_soc_espressif_family_platform_runtime::name!("factory-address"; 32))?;
    let identity = Identity {
        seed,
        station: addresses.station,
        ap: addresses.access_point,
        slow_clock: oer_soc_espressif_esp32s31_composition::slow_clock_period()?,
    };

    let started = {
        let (words, bus) = chip.radio.observe_power();
        service::Started {
            modem_conf: words.hp_sys_clkrst_modem_conf,
            clk_conf1: match bus {
                ModemBus::Open { words, .. } => Some(words.syscon_clk_conf1),
                ModemBus::Closed => None,
            },
        }
    };

    let (writer, rights) = chip.rights.next();
    let (radio_place, rights) = rights.next();
    let (link, rights) = rights.next();
    let (commands, rights) = rights.next();
    let (answer, rights) = rights.next();
    let (reply, rights) = rights.next();
    let (orders, rights) = rights.next();
    let (said_at, rights) = rights.next();
    let (network, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (release, rights) = rights.next();
    let (endings, rights) = rights.next();
    let (lane, rights) = rights.next();

    // The radio's level: its line, its timer's and the MAC's, bound and closed.
    let on_hart = hart.on_hart();
    let (mut radio_line, resting, bound) =
        level::bind::<RadioLevel, _, 0, _>(hart.router(), radio_token);
    let lines = chip.pend_lines;
    let pend = || RadioPend::of_task(&bound, lines.line::<17>());
    let from_wifi = || RadioFromWifi::of_task(&bound, lines.line::<17>());
    let mac_events = chip.mac_events;
    let (raise, seen) = mac_hand_over(SEEN.take(seen), FATAL.take(fatal), from_wifi(), from_wifi());
    let wifi_line = hart.router().bind(
        wifi,
        WifiPart {
            part: mac_events,
            pend: raise,
        },
    );
    let alarm_line = hart.router().bind(
        radio_alarm_token,
        RadioAlarmPart {
            part: chip.timg0_alarm.interrupt,
            pend: pend(),
        },
    );
    let alarm = Timg0LevelAlarm::new(chip.timg0_alarm.alarm, alarm_line);

    let (
        mut session,
        PortParts {
            walker,
            identity,
            cycles,
        },
    ) = radio::split(RADIO.take(radio_place), chip.radio, identity, chip.cycles);
    let (link, mut session_link) = LINK
        .take(link)
        .write(Link::new(|| RadioNotify::new(pend())))
        .split();
    let (asks, work) = COMMANDS
        .take(commands)
        .write(lent::exchange(RadioNotify::new(pend())))
        .split();
    let (memory, network) = Memory::take(
        rights,
        walker,
        seen,
        link,
        cycles,
        || RadioNotify::new(pend()),
        (NETWORK.take(network), &identity),
    )?;
    let (orders, ordered) = ORDERS.take(orders).split();
    let (lane, said) = LANE.take(lane).split(text!("radio"), time.clock);
    let mut lanes = Lanes::new([said]);
    radio_line.start(
        resting,
        Occupied::fill(
            START.take(level_start),
            RadioStart {
                around: Around {
                    wifi_line,
                    identity,
                    cycles,
                    clock: time.clock,
                    work,
                },
                lines: Lines::new(lane, time.clock, chip.cycles),
                alarm,
                memory,
                clock: time.clock,
            },
        ),
        &on_hart,
    );
    let (_clocks, shares) = chip.clocks.running();
    let mut console = crate::console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let app = own.timer();
    let phy_timer = PhyTimer::new(&app, session.cycles);
    let mut phy = MaybeUninit::uninit();
    let phy = PhyPlace::place(
        &mut phy,
        &mut session.radio,
        &mut session.right,
        &mut session.bus,
        &phy_timer,
    );
    // Nobody asks for the radio back: it is this program's for its life.
    let (_asking, mut released) = RELEASE.take(release).split();
    pinned!(
        radio = async {
            match session::session(
                session::Radio {
                    place: phy,
                    sensor: oer_ip_espressif_tsens_driver::TemperatureSensor::take(
                        &mut session.sensor,
                        &mut session.sensor_supply,
                    ),
                    timer: &phy_timer,
                },
                session.wifi,
                &mut session_link,
                &mut released,
                &radio::POLICY,
                NoopPhyObserver,
            )
            .await {}
        }
    );
    let (ends, asked) = ENDINGS.take(endings).split();
    let mut owner = Owner {
        radio: lent::Line::new(asks, lent::Blank::new(REPLY.take(reply))),
        network: lent::Line::new(orders, lent::Blank::new(SAID.take(said_at))),
        answer: ANSWER.take(answer),
        ends,
    };
    let network_timer = own.timer();
    pinned!(behind = async { network::serve(network, ordered, &network_timer).await });
    let ends_timer = own.timer();
    pinned!(ending = async { end(asked, ends_timer, chip.cores).await });
    let console_timer = own.timer();
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            oer_hil_agent::serve::<Request, _, _>(
                console.stream(),
                boot,
                &last,
                IMAGE,
                oer_hil_agent::Mount {
                    writer: WRITER.take(writer),
                    observer: &mut Observing { started },
                    commander: &mut owner,
                    lanes: &mut lanes,
                },
            )
            .await;
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (
            Root::new(radio),
            (Root::new(host), (Root::new(ending), Root::new(behind))),
        ),
    )
}
