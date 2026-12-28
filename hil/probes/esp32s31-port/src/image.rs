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
use oer_hil_services_wifi_port::{self as service, Command, Request};
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AtomicWaker, Latch, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
    exchange::{Exchange, LetGo},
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

use crate::lines::{LINES, Lines};
use crate::memory::Memory;
use crate::radio::{self, Identity, PortParts, Radio};
use crate::run::{self, Around};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_executor: 2; radio: 4; profile: 5; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    radio: RadioTask = TaskPart => RadioLevel, line 17, context radio_executor, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio, hart 0, Hardware;
    // Four words, no state: the handler's ends of its two hand-overs and two pends of the port's
    // task, which serves the ring itself.
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio, hart 0, Hardware, words 4;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    sample: SampleToken = SamplePart => sample_entry, line 44, context profile, hart 0, Hardware;
}

type SamplePart = oer_soc_espressif_esp32s31_composition::sampler::SamplerPart<64>;
pub(crate) fn sample_entry(part: &mut SamplePart) -> Leaves {
    crate::addresses::look();
    part.enter()
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLER: Place<OfSampler, oer_soc_espressif_esp32s31_composition::sampler::Memory<64>> = Place::new(oer_soc_espressif_esp32s31_composition::sampler::Memory::new()), in critical_data "sampler";
    static SAMPLED: oer_soc_espressif_esp32s31_composition::sampler::Signal = oer_soc_espressif_esp32s31_composition::sampler::signal::<64, SampleToken, WakeToken>(), in critical_data "sampler_signal";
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
    if alarm.part.acknowledge().came() {
        alarm.pend.from_handler(&here);
    }
    Leaves::Over
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The samples of the MAC's handler that held a chain's end.
    static ENDS: AtomicU32 = AtomicU32::new(0), in critical_data "port_probe_ends";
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
    driver::wifi_interrupt(&mut Counted(&mut part.part), &mut part.pend, here)
}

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
                    served = run::serve(
                        (&mut start.around, &mut start.lines, own.hart()),
                        start.memory,
                        &timer,
                    )
                );
                served.await
            }
        );
        let mut alarm = start.alarm.on(own.hart());
        level::drive(&timer, &mut alarm, body).await
    }
}

/// What the radio's level answers.
pub(crate) enum Answer {
    BroughtUp(service::BroughtUp),
    Joined(service::Joined),
    BssStarted(service::BssStarted),
    GroupHeard(service::GroupHeard),
    GroupSent(service::GroupSent),
    RateSet(service::RateSet),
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
    Paged(service::Paged),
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
            Self::Paged(answer) => frame.write(answer),
            Self::Stopped(answer) => frame.write(answer),
            Self::Moved(answer) => frame.write(answer),
            Self::Reinstalled(answer) => frame.write(answer),
            Self::Ending(answer) => frame.write(answer),
        }
    }
}

/// How a wait of either end of [`ENDINGS`] is told: both run on the application's level.
type Told = AtomicWaker;

/// The console's end of the port, one command at a time, and its word to the future that ends the
/// program.
struct Owner {
    commands: lent::Line<'static, 'static, Command, Answer, RadioNotify>,
    ends: WakingSpscSender<'static, service::Way, 1, Told, Told>,
}

impl oer_hil_agent::serve::Run<Owner> for Command {
    type Answer<'c>
        = &'c Answer
    where
        Owner: 'c;
    async fn run(self, owner: &mut Owner) -> oer_hil_agent::serve::Ran<&Answer> {
        let ends = match &self {
            Self::End(asked) => Some(asked.way),
            _ => None,
        };
        let answer = owner
            .commands
            .call(self)
            .await
            .map_err(|LetGo(())| oer_hil_agent::serve::Unanswered)?;
        if let (Some(way), Answer::Ending(service::Ending::Ends)) = (ends, answer) {
            owner.ends.ready().await.send(way);
        }
        Ok(answer)
    }
}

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
static COMMANDS: Place<OfCommands, MaybeUninit<lent::Lent<'static, Command, Answer, RadioNotify>>> =
    Place::new(MaybeUninit::uninit());
type OfAnswer = Next<OfCommands>;
/// The place of every answer. What lies there first is nobody's.
static ANSWER: Place<OfAnswer, Answer> = Place::new(Answer::Ending(service::Ending::Ends));
type OfStart = Next<OfAnswer>;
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
pub(crate) type OfPort = Next<OfSampler>;
type OfSampler = Next<OfLane>;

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
        sample,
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
    let (level_start, rights) = rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (release, rights) = rights.next();
    let (endings, rights) = rights.next();
    let (lane, rights) = rights.next();
    let (sampler, rights) = rights.next();

    let (sampler, ticks) = SAMPLER.take(sampler).split(
        chip.timg1_alarm,
        oer_soc_espressif_esp32s31_composition::sampler::Harts::Own,
        &SAMPLED,
    );
    let mut ticks = hart.router().bind(sample, ticks);
    let sample_hart = hart.on_hart();
    let (mut sampler, _signal) = sampler.on(&mut ticks, &sample_hart);
    if let oer_soc_espressif_esp32s31_composition::sampler::Stands::Idle(idle) = sampler.stands() {
        if let Ok(period) = oer_soc_espressif_esp32s31_composition::sampler::Period::new(
            Duration::from_micros(1997),
        ) {
            idle.start(period);
        }
    }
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
    let memory = Memory::take(rights, walker, seen, link, cycles)?;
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
        commands: lent::Line::new(asks, lent::Blank::new(ANSWER.take(answer))),
        ends,
    };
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
        (Root::new(radio), (Root::new(host), Root::new(ending))),
    )
}
