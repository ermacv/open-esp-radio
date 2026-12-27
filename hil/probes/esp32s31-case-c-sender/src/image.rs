//! The sender's boot and its two radio tasks: the radio's session, whole, on the
//! application's level, and the port on the radio's level, the MAC started on the
//! receive ring's atoms over a small ring of its own; then each step the host's program
//! (`hil/scenarios/radio-pair`) asks for over the HIL protocol: the
//! receiver's address the host names (`target`), then case C's rounds
//! (`amsdu`) or cell E's (`ccmp`).
use crate::apart::apart;
use crate::own_run::{Cold, Failure};
use crate::own_run::{Questions, begin};
use crate::own_run::{Stopped, phase, stop_after_edge};
use crate::pair;
use crate::radio::{Identity, PortParts, RadioTimer, TaskTimer, split};
use core::convert::Infallible;
use core::future::Future as _;
use core::mem::MaybeUninit;
use core::task::Poll;
use oer_hil_agent::lent;
use oer_hil_services_radio_pair::{self as service, Refusal, SenderCommand, SenderRequest};
use oer_ip_espressif_wifi_mac_block::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use oer_portable_machine_mmio::LayoutWord;
use oer_portable_memory_dma::arena::{Arena, Handle};
use oer_portable_memory_placement::{Next, Occupied, Place, Rights, pinned};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::GateNow;
use oer_protocols_ieee80211_wire::{qos::Tid, sequence::SequenceNumber};
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    console::Binding,
    platform::Entropy,
    start::{Alarm0, Chip, First, StartFault, SystemClock, Time, Timer as AppTimer, Wake0},
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, PortLink};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{PhyPlace, wait::PhyTimer};
use oer_soc_espressif_esp32s31_drivers_radio_session::Release;
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    peripherals::usb_serial_jtag::ConsoleInterrupt,
    peripherals::{
        efuse::{FactoryIdentity, Interface},
        system_timer::SystimerAlarm1,
        timg0_alarm::Timg0AlarmInterrupt,
    },
    radio::ieee80211::{client::OpenMac, registers::WifiRxDmaRegisters},
};
use oer_soc_espressif_family_platform_executor::{LevelLine, LevelNotify, Root, Waits};
use oer_soc_espressif_family_platform_runtime::name;

/// The sender's receive ring: eight descriptors, each buffer of 256
/// octets, a frame's header of 64 before it. The MAC's start takes
/// it; the sender serves no frame of it, and the counters report its state.
const RING: usize = 8;
/// The longest unit the sender serves of its ring: none.
const SERVED: usize = 0;
const SIZE: usize = 256;
const BUFFERS: usize = RING;
const BYTES: usize = BUFFERS * SIZE;

oer_portable_memory_dma::arena! {
    /// The sender's receive buffers.
    pub(crate) SenderRx: window DmaWindow, count 8, size 256, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "case_c_sender_rx", for OfRx;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "case_c_sender_rx_table", for OfRxTable;
}
/// The rights of the start's places, behind the radio's.
type OfHost = Next<First>;
type OfLink = Next<OfHost>;
type OfRelease = Next<OfLink>;
type OfCommands = Next<OfRelease>;
/// The rights of the DMA memory, behind them.
type OfOutcome = Next<OfCommands>;
type OfStart = Next<OfOutcome>;
type OfKept = Next<OfStart>;
type OfRx = Next<OfKept>;
type OfRxTable = Next<OfRx>;
type OfTx = Next<OfRxTable>;
type OfTxTable = Next<OfTx>;
type OfQueues = Next<OfTxTable>;
type OfQueuesTable = Next<OfQueues>;
type Ring = RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();
/// The radio's domain, for the image's life: the program's first place.
static RADIO: Place<First, MaybeUninit<crate::radio::Radio>> = Place::new(MaybeUninit::uninit());

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_task: 2; radio_irq: 4; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
}

/// The radio level's pend: by TIMG0 T0's handler above it, or by the
/// owner's task below it.
pub type RadioPend = oer_soc_espressif_family_interrupt_table::Pend<
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// TIMG0 T0's interrupt part with the radio level's pend its handler raises.
pub type RadioAlarmPart =
    oer_soc_espressif_family_interrupt_table::WithPend<Timg0AlarmInterrupt, RadioPend>;
/// The radio level's notify: a pend of its line, by the owner's task.
pub type RadioNotify = LevelNotify<
    Esp32s31,
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
>;
/// The radio level's end of the hand-over.
pub type RadioWork = lent::Asks<'static, 'static, SenderCommand, Outcome, RadioNotify>;

/// What the radio level's task is started with, and what its end gives
/// back whole: a second start takes exactly what the first took.
pub struct RadioStart {
    /// The rights of the DMA memory, whose places the first bring-up opens.
    dma: Rights<OfRx>,
    parts: PortParts,
    link: PortLink<RadioNotify>,
    work: RadioWork,
    kept: &'static mut Kept,
    alarm: RadioAlarmProgram,
    /// What the level's timer reads.
    clock: SystemClock,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram = oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: Occupied<'static, RadioStart>,
        future: SessionRun,
        output: Occupied<'static, RadioStart>,
    } = session_future;
}

/// The radio level's line, held in the owner's place.
type RadioLine =
    LevelLine<RadioLevel, oer_soc_espressif_esp32s31_hal::system::platform::TaskControl<0>>;

/// The radio task's polls: the probe's own record for the case of a
/// restart.
static POLLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// TIMG0 T0's handler: its alarm acknowledged, the radio task pended.
pub fn radio_alarm(
    alarm: &mut RadioAlarmPart,
    here: oer_soc_espressif_family_interrupt_table::Here<'_, RadioAlarm>,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    if alarm.part.acknowledge().pending {
        alarm.pend.from_handler(&here);
    }
    oer_soc_espressif_family_interrupt_table::Leaves::Over
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> oer_soc_espressif_family_interrupt_table::Leaves {
    CONSOLE.interrupt(part)
}

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, interrupts, hart) = chip.adopt(InterruptTable)?;
    let on_hart = hart.on_hart();
    let factory = FactoryIdentity::read(chip.efuse);
    let station = factory.address(Interface::Station);
    let ap = factory.address(Interface::AccessPoint);
    let (radio_place, rights) = chip.rights.next();
    let (host, rights) = rights.next();
    let (link, rights) = rights.next();
    let (release, rights) = rights.next();
    let (commands, rights) = rights.next();
    let (outcome, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (kept, dma) = rights.next();
    // The radio's level task has a timer of its own (TIMG0 T0).
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, interrupts.app_alarm, time.alarm1);
    // The MAC has no handler here: the session polls, and what a run's banks raise reaches no
    // line.
    let oer_soc_espressif_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_events: _,
        power: power_irq,
    } = chip.wifi_interrupts;
    let software = chip.software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            hart.router(),
            interrupts.radio,
        );
    let pend_lines = chip.pend_lines;
    let alarm_line = hart.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: chip.timg0_alarm.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    );
    let alarm = RadioAlarmProgram::new(chip.timg0_alarm.program, alarm_line, &on_hart);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let asked = RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let mut console = CONSOLE.device(
        hart.router(),
        chip.console,
        interrupts.console_usb,
        shares.console,
    );
    let console_hart = hart.on_hart();
    // The owner's cold snapshot, read before the radio is split between its
    // two tasks.
    let HostPlace { writer, cold } = HOST.take(host);
    {
        let observed = chip.radio.observe_power();
        let platform = chip.radio.observe_platform_clocks(&observed.1);
        let agc_disable = pair::agc_disable(&chip.radio, &observed.1);
        pair::cold(
            cold,
            last.cause().code().get(),
            observed,
            chip.radio.observe_sensor_power_word(),
            agc_disable,
            platform,
            (console.compare(), pair::debugger_attached()),
        );
    }
    let mut observing = Observing { cold };
    let identity = Identity {
        seed,
        station,
        ap,
        slow_clock: oer_soc_espressif_esp32s31_composition::slow_clock_period()?,
    };
    let (mut session, parts) = split(
        RADIO.take(radio_place),
        chip.radio,
        power_irq,
        identity,
        chip.cycles,
    );
    let notify = || RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let (link, mut session_link) = LINK.take(link).write(Link::new(notify)).split();
    let (release, mut released) = RELEASE.take(release).split();
    let (commands, work) = COMMANDS.take(commands).write(lent::exchange(asked)).split();
    let commands = lent::Line::new(commands, lent::Blank::new(OUTCOME.take(outcome)));
    // The acceptance point: the radio level's task started, its line
    // enabled; its first entry comes once interrupts are enabled.
    radio_line.start(
        resting,
        Occupied::fill(
            START.take(level_start),
            RadioStart {
                dma,
                parts,
                link,
                work,
                kept: KEPT.take(kept),
                alarm,
                clock: time.clock,
            },
        ),
        &on_hart,
    );
    let mut owner = Owner {
        commands,
        release: oer_hil_agent::line::Line::new(release),
        radio: radio_line,
        pend,
        hart: on_hart,
        timer: own.timer(),
    };
    let timer = own.timer();
    let phy_timer = PhyTimer::new(&timer, session.cycles);
    let mut phy = MaybeUninit::uninit();
    let phy = PhyPlace::place(
        &mut phy,
        &mut session.radio,
        &mut session.right,
        &mut session.bus,
        &phy_timer,
    );
    // The radio's session, the product's whole: a root of its own that never ends.
    pinned!(
        session = async {
            match oer_soc_espressif_esp32s31_drivers_radio_session::session(
            oer_soc_espressif_esp32s31_drivers_radio_session::Radio {
                place: phy,
                sensor:
                    oer_soc_espressif_esp32s31_drivers_temperature_sensor::TemperatureSensor::take(
                        &mut session.sensor,
                        &mut session.sar,
                    ),
                timer: &phy_timer,
            },
            session.wifi,
            &mut session_link,
            &mut released,
            &crate::radio::POLICY,
            oer_soc_espressif_esp32s31_drivers_radio_phy::NoopPhyObserver,
        )
        .await {}
        }
    );
    // The console, which hands each request to the radio level's worker through the mailbox and
    // writes the worker's answers. Its future is pinned where it is made; the root holds a
    // pointer to it, and ends in `()` by its type, though `serve` never ends.
    let console_timer = own.timer();
    pinned!(
        host = async {
            let mut console = console.on(&console_hart, &console_timer).await;
            oer_hil_agent::serve::<SenderRequest, _, _>(
                console.stream(),
                boot,
                &last,
                IMAGE,
                oer_hil_agent::Mount {
                    writer,
                    observer: &mut observing,
                    commander: &mut owner,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    hart.run(
        own,
        chip.watchdogs.rtc,
        software.line0,
        interrupts.wake,
        software.irq0,
        (Root::new(host), Root::new(session)),
    )
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The sender: the base module and the sender's requests.
    KEYS = [SenderRequest]
}

/// What the sender announces in its Hello.
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// What the console keeps where it lies: the console's writer, and the
/// cold snapshot, which the start fills before the console runs.
struct HostPlace {
    writer: oer_hil_agent::Writer,
    cold: pair::Readings,
}

static HOST: Place<OfHost, HostPlace> = Place::new(HostPlace {
    writer: oer_hil_agent::Writer::new(),
    cold: pair::Readings::new(),
});

/// What the radio level's task gives for a command: one variant an
/// endpoint's answer, a refusal included. It is made in its maker's frame and
/// copied once, a payload, into its place, where the owner reads it.
pub(crate) enum Answer {
    LevelRestarted(service::LevelRestarted),
    SnapshotPage(service::SnapshotPage),
    BroughtUp(service::BroughtUp),
    Waits(service::Waits),
    Searches(service::Searches),
    Counters(service::Counters),
    Stopped(service::Stopped),
    Targeted(service::Targeted),
    Sent(service::Sent),
    SentOne(service::SentOne),
    RecordTold(service::RecordTold),
    Bursted(service::Bursted),
    KeyedSent(service::KeyedSent),
    Streamed(service::Streamed),
    QueueRan(service::QueueRan),
    WordsAre(service::WordsAre),
    Surveyed(service::Surveyed),
    Watched(service::Watched),
    AsideIs(service::AsideIs),
    CcaCounted(service::CcaCounted),
    TemplateSent(service::TemplateSent),
    Replayed(service::Replayed),
}

impl From<service::TemplateSent> for Answer {
    fn from(answer: service::TemplateSent) -> Self {
        Self::TemplateSent(answer)
    }
}

impl From<service::Replayed> for Answer {
    fn from(answer: service::Replayed) -> Self {
        Self::Replayed(answer)
    }
}

impl From<service::WordsAre> for Answer {
    fn from(answer: service::WordsAre) -> Self {
        Self::WordsAre(answer)
    }
}

impl From<service::Surveyed> for Answer {
    fn from(answer: service::Surveyed) -> Self {
        Self::Surveyed(answer)
    }
}

impl From<service::Watched> for Answer {
    fn from(answer: service::Watched) -> Self {
        Self::Watched(answer)
    }
}

impl From<service::AsideIs> for Answer {
    fn from(answer: service::AsideIs) -> Self {
        Self::AsideIs(answer)
    }
}

impl From<service::CcaCounted> for Answer {
    fn from(answer: service::CcaCounted) -> Self {
        Self::CcaCounted(answer)
    }
}

impl From<service::QueueRan> for Answer {
    fn from(answer: service::QueueRan) -> Self {
        Self::QueueRan(answer)
    }
}

impl From<service::Streamed> for Answer {
    fn from(answer: service::Streamed) -> Self {
        Self::Streamed(answer)
    }
}

impl From<service::LevelRestarted> for Answer {
    fn from(answer: service::LevelRestarted) -> Self {
        Self::LevelRestarted(answer)
    }
}

impl From<service::SnapshotPage> for Answer {
    fn from(answer: service::SnapshotPage) -> Self {
        Self::SnapshotPage(answer)
    }
}

impl From<service::BroughtUp> for Answer {
    fn from(answer: service::BroughtUp) -> Self {
        Self::BroughtUp(answer)
    }
}

impl From<service::Searches> for Answer {
    fn from(answer: service::Searches) -> Self {
        Self::Searches(answer)
    }
}

impl From<service::Waits> for Answer {
    fn from(answer: service::Waits) -> Self {
        Self::Waits(answer)
    }
}

impl From<service::Counters> for Answer {
    fn from(answer: service::Counters) -> Self {
        Self::Counters(answer)
    }
}

impl From<service::Stopped> for Answer {
    fn from(answer: service::Stopped) -> Self {
        Self::Stopped(answer)
    }
}

impl From<service::Targeted> for Answer {
    fn from(answer: service::Targeted) -> Self {
        Self::Targeted(answer)
    }
}

impl From<service::Sent> for Answer {
    fn from(answer: service::Sent) -> Self {
        Self::Sent(answer)
    }
}

impl From<service::RecordTold> for Answer {
    fn from(answer: service::RecordTold) -> Self {
        Self::RecordTold(answer)
    }
}

impl From<service::SentOne> for Answer {
    fn from(answer: service::SentOne) -> Self {
        Self::SentOne(answer)
    }
}

impl From<service::KeyedSent> for Answer {
    fn from(answer: service::KeyedSent) -> Self {
        Self::KeyedSent(answer)
    }
}

impl From<service::Bursted> for Answer {
    fn from(answer: service::Bursted) -> Self {
        Self::Bursted(answer)
    }
}

impl oer_hil_agent::serve::Answer for Answer {
    fn write<'f>(
        &self,
        frame: oer_hil_agent::serve::Frame<'f>,
    ) -> oer_hil_agent::serve::Written<'f> {
        match self {
            Self::LevelRestarted(answer) => frame.write(answer),
            Self::SnapshotPage(answer) => frame.write(answer),
            Self::BroughtUp(answer) => frame.write(answer),
            Self::Waits(answer) => frame.write(answer),
            Self::Searches(answer) => frame.write(answer),
            Self::Counters(answer) => frame.write(answer),
            Self::Stopped(answer) => frame.write(answer),
            Self::Targeted(answer) => frame.write(answer),
            Self::Sent(answer) => frame.write(answer),
            Self::SentOne(answer) => frame.write(answer),
            Self::RecordTold(answer) => frame.write(answer),
            Self::KeyedSent(answer) => frame.write(answer),
            Self::Streamed(answer) => frame.write(answer),
            Self::QueueRan(answer) => frame.write(answer),
            Self::WordsAre(answer) => frame.write(answer),
            Self::Surveyed(answer) => frame.write(answer),
            Self::Watched(answer) => frame.write(answer),
            Self::AsideIs(answer) => frame.write(answer),
            Self::CcaCounted(answer) => frame.write(answer),
            Self::TemplateSent(answer) => frame.write(answer),
            Self::Replayed(answer) => frame.write(answer),
            Self::Bursted(answer) => frame.write(answer),
        }
    }
}

/// The radio's owner, running on the application's level: the console calls
/// it for each command, and it commands the radio level's task through the
/// radio's hand-over, whose asking end it holds alone.
pub(crate) struct Owner<'t> {
    commands: lent::Line<'static, 'static, SenderCommand, Outcome, RadioNotify>,
    /// The application's question for the radio back.
    release: oer_hil_agent::line::Line<'static, Release, ()>,
    /// The radio level's line, in the owner's place for the image's life.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_machine_riscv::OnHart<0>,
    /// The application level's timer, by which a restart settles.
    timer: AppTimer<'t>,
}

/// What the radio level's task gives for a command through the hand-over:
/// an answer, or the end a restart asked, answered at rest.
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the task builds its answer once and the owner takes it"
)]
pub(crate) enum Outcome {
    Answer(Answer),
    Ending,
}

/// A command's answer: where the radio level's task laid it, or the owner's own.
pub(crate) enum Given<'c> {
    Lies(&'c Answer),
    Restarted(service::LevelRestarted),
}

impl oer_hil_agent::serve::Answer for Given<'_> {
    fn write<'f>(
        &self,
        frame: oer_hil_agent::serve::Frame<'f>,
    ) -> oer_hil_agent::serve::Written<'f> {
        match self {
            Self::Lies(answer) => answer.write(frame),
            Self::Restarted(answer) => frame.write(answer),
        }
    }
}

impl<'t> oer_hil_agent::serve::Run<Owner<'t>> for SenderCommand {
    type Answer<'c>
        = Given<'c>
    where
        Owner<'t>: 'c;
    type Trap = core::convert::Infallible;
    async fn run<'c>(
        self,
        owner: &'c mut Owner<'t>,
    ) -> oer_hil_agent::serve::Ran<Given<'c>, Self::Trap> {
        use oer_hil_agent::serve::{After, Unanswered};
        let restart = match self {
            SenderCommand::LevelRestart(request) => Some(request.disabled),
            _ => None,
        };
        // One command is in work at a time by the console's borrow of the
        // owner.
        match owner.commands.call(self).await {
            // The port at rest: the PHY goes down with the radio's release.
            Outcome::Answer(answer @ Answer::Stopped(service::Stopped::Stopped { .. })) => {
                owner.release.call(Release).await;
                Ok((Given::Lies(answer), After::Nothing))
            }
            Outcome::Answer(answer) => Ok((Given::Lies(answer), After::Nothing)),
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            Outcome::Ending => {
                let Some(disabled) = restart else {
                    return Err(Unanswered);
                };
                let pend = &owner.pend;
                let restarted = crate::restart::restart(
                    &mut owner.radio,
                    &owner.timer,
                    &owner.hart,
                    |hart| pend.from_task(hart),
                    &POLLS,
                    disabled,
                )
                .await;
                Ok((Given::Restarted(restarted), After::Nothing))
            }
        }
    }
}

/// What the radio's owner gives at once: its cold snapshot, read at the
/// composition before the radio's parts went to the radio level's task.
pub(crate) struct Observing {
    cold: &'static pair::Readings,
}

impl service::SenderObserver for Observing {
    fn snapshot_cold(&mut self, request: service::SnapshotCold) -> service::SnapshotPage {
        pair::page(self.cold, request.page)
    }
}

/// The radio's hand-over between its owner and the radio level's task.
static COMMANDS: Place<
    OfCommands,
    MaybeUninit<lent::Lent<'static, SenderCommand, Outcome, RadioNotify>>,
> = Place::new(MaybeUninit::uninit());
/// The level's start, there but for the task's life, which takes it out and puts it back.
static START: Place<OfStart, MaybeUninit<RadioStart>> = Place::new(MaybeUninit::uninit());
/// The place of every outcome. What lies there first is nobody's answer.
static OUTCOME: Place<OfOutcome, Outcome> = Place::new(Outcome::Ending);

/// What the sender's long series count and what they came to, in a place of its own beside the
/// worker's state.
struct Kept {
    /// The rounds' counts, and the last ones' ends.
    rounds: amsdu::Counted,
    /// The last stream's answer, and its peer.
    stream: stream::Kept,
}

static KEPT: Place<OfKept, Kept> = Place::new(Kept {
    rounds: amsdu::Counted::NONE,
    stream: stream::Kept::NEW,
});

mod amsdu;
#[cfg(feature = "ccmp")]
mod ccmp;
mod installed;
use oer_protocols_ieee80211_contracts_lower_mac::PortPools;
use oer_protocols_radio_contracts_installation::branded;
mod queues;
mod rates;
mod stream;
mod transmit;
mod words;

/// The link of the port and the session, for the image's life.
static LINK: Place<OfLink, MaybeUninit<Link<RadioNotify>>> = Place::new(MaybeUninit::uninit());
/// The application's question for the radio back. Both ends are tasks of the
/// application's executor, so an ordinary waker tells either.
static RELEASE: Place<OfRelease, oer_portable_memory_hand_over::exchange::Exchange<Release, ()>> =
    Place::new(oer_portable_memory_hand_over::exchange::Exchange::new());

type SessionRun = impl core::future::Future<Output = Occupied<'static, RadioStart>>;

/// The radio level's one task: the worker that drives the radio, each step
/// as the host asks for it, under its timer's driver, its polls counted.
/// Ended before its bring-up by a restart, it gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future(
    start: Occupied<'static, RadioStart>,
    _own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun {
    async move {
        // Out of its place, which stays empty until the end fills it again. Whole: taken apart
        // here, all of it would cross this poll's frame.
        let (start, place) = start.vacate();
        let clock = start.clock;
        // Out of the start, whose other parts are the worker's: none of it lies here behind them.
        let mut alarm = start.alarm;
        let timer = TaskTimer::new(clock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let worked = {
            pinned!(
                body = worker(
                    start.dma,
                    start.parts,
                    start.link,
                    start.work,
                    start.kept,
                    &timer
                )
            );
            pinned!(mut driven = oer_soc_espressif_family_platform_executor::level::drive(
                &timer,
                &mut alarm,
                body,
            ));
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        match worked {
            Ok((dma, parts, link, work, kept)) => Occupied::fill(
                place,
                RadioStart {
                    dma,
                    parts,
                    link,
                    work,
                    kept,
                    alarm,
                    clock,
                },
            ),
            Err(never) => match never {},
        }
    }
}

/// Wait `micros` on the radio level's timer.
pub(crate) async fn wait_micros(timer: &impl Timer, micros: u64) {
    if let Some(at) = timer.now().checked_add(Duration::from_micros(micros)) {
        timer.wait_until(at).await;
    }
}

/// MEASURE (768): the MAC quiet around the way to `channel` at 20 MHz, asked of the session. Nothing of
/// the image's is out between two commands.
async fn aside(
    run: &mut crate::own_run::MacRun,
    questions: &mut Questions<RadioNotify>,
    cycles: &impl oer_portable_time_contracts_settle::SettleCounter,
    powers: &oer_ip_espressif_wifi_mac_block::TxPowerTable,
    channel: u8,
) -> Result<(), Failure> {
    use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::run::{NothingOut, Run};
    const PHASE: u32 = 0x77;
    let there = Ghz2_4Channel::mhz20(channel).map_err(|_| (PHASE, 0))?;
    let Run::Up(running) = run.now() else {
        return Err((PHASE, 1));
    };
    let quiet = running
        .quiet(NothingOut::proved(), cycles)
        .map_err(|busy| (PHASE, 0x10 | u32::from(busy.activity.number())))?;
    questions
        .channel
        .call(there)
        .await
        .map_err(|_| (PHASE, 2))?;
    let _up = quiet.resume(powers);
    Ok(())
}

/// The first `N` items of `items`, or `None` when it has fewer.
fn first_of<T, const N: usize>(items: impl Iterator<Item = T>) -> Option<[T; N]> {
    let mut collected = heapless::Vec::<T, N>::new();
    for item in items.take(N) {
        collected.push(item).ok()?;
    }
    collected.into_array().ok()
}

/// The permit of one command's result: the radio level's task names no
/// part of the HIL agent, only the service's request and answer types as
/// data.
type Reply<'e> = lent::Owes<'e, 'static, 'static, SenderCommand, Outcome, RadioNotify>;

/// Gives a command's result, and the radio level's end back for the next one.
///
/// The body is made by `body` inside this function's own frame, never
/// inlined into its caller's: a command's answer and the outcome around it
/// lie here, once, not in a slot of each arm of the caller's `match`.
#[inline(never)]
fn answer<'e, B: Into<Answer>>(done: Reply<'e>, body: impl FnOnce() -> B) -> &'e mut RadioWork {
    done.answer(Outcome::Answer(body().into()))
}

/// Answer `request` with its endpoint's refusal. The registration's waits
/// are never refused: `book` answers them.
fn refuse<'e>(identity: Reply<'e>, request: SenderCommand, refusal: Refusal) -> &'e mut RadioWork {
    match request {
        SenderCommand::SnapshotUp(_) => {
            answer(identity, || service::SnapshotPage::Refused(refusal))
        }
        SenderCommand::BringUp(_) => answer(identity, || service::BroughtUp::Refused(refusal)),
        SenderCommand::ReceiveCounters(_) => {
            answer(identity, || service::Counters::Refused(refusal))
        }
        SenderCommand::Stop(_) => answer(identity, || service::Stopped::Refused(refusal)),
        SenderCommand::Target(_) => answer(identity, || service::Targeted::Refused(refusal)),
        SenderCommand::Round(_) => answer(identity, || service::Sent::Refused(refusal)),
        SenderCommand::Single(_) => answer(identity, || service::SentOne::Refused(refusal)),
        SenderCommand::AskRecord(_) => answer(identity, || service::RecordTold::Refused(refusal)),
        SenderCommand::Burst(_) => answer(identity, || service::Bursted::Refused(refusal)),
        SenderCommand::Keyed(_) => answer(identity, || service::KeyedSent::Refused(refusal)),
        SenderCommand::Stream(_) => answer(identity, || {
            service::Streamed::of(service::StreamEnded::Refused(refusal))
        }),
        SenderCommand::QueueRun(_) => answer(identity, || service::QueueRan::Refused(refusal)),
        SenderCommand::Words(_) => answer(identity, || service::WordsAre::Refused(refusal)),
        SenderCommand::Survey(_) => answer(identity, || service::Surveyed::Refused(refusal)),
        SenderCommand::Watch(_) => answer(identity, || service::Watched::Refused(refusal)),
        SenderCommand::Aside(_) => answer(identity, || service::AsideIs::Refused(refusal)),
        SenderCommand::Template(_) => answer(identity, || service::TemplateSent::Refused(refusal)),
        SenderCommand::Replay(_) => answer(identity, || service::Replayed::Refused(refusal)),
        SenderCommand::CcaWindow(_) => answer(identity, || service::CcaCounted::Refused(refusal)),
        SenderCommand::LevelRestart(_) => {
            answer(identity, || service::LevelRestarted::Refused(refusal))
        }
    }
}

/// After the bring-up's failure or the stop: the cold snapshot and the
/// registration's waits in `book` still answer, every other step is
/// refused, until the next boot.
#[expect(
    clippy::infinite_loop,
    reason = "every step is refused until the next boot; the task's type is `Result<Infallible, Infallible>`"
)]
async fn down(
    mut inbox: &mut RadioWork,
) -> Result<core::convert::Infallible, core::convert::Infallible> {
    loop {
        let (request, identity) = lent::next(inbox).await;
        inbox = refuse(identity, request, Refusal::Down);
    }
}

/// Whether a step of the rounds failed.
#[derive(Clone, Copy)]
enum Steps {
    Open,
    /// A round failed: rounds and targets are refused until the next boot.
    Failed,
}

/// The next frame number: `sequence`, then it moves on.
fn next(sequence: &mut u16) -> u16 {
    let this = *sequence;
    *sequence = sequence.wrapping_add(1);
    this
}

/// What the worker gives back at its end at rest: what its start took.
type Returned = (
    Rights<OfRx>,
    PortParts,
    PortLink<RadioNotify>,
    RadioWork,
    &'static mut Kept,
);

/// The sender's worker: each step the host asks for, in its order.
/// A restart asked before the bring-up ends it, the port's parts, its ends of the
/// link and the hand-over's end given back.
async fn worker(
    dma: Rights<OfRx>,
    parts: PortParts,
    link: PortLink<RadioNotify>,
    mut inbox: RadioWork,
    kept: &'static mut Kept,
    waits: &TaskTimer,
) -> Result<Returned, core::convert::Infallible> {
    let bring = loop {
        let (request, id) = lent::next(&mut inbox).await;
        match request {
            SenderCommand::BringUp(_) => break id,
            // Before the bring-up: the end, answered before the task returns.
            SenderCommand::LevelRestart(_) => {
                id.answer(Outcome::Ending);
                return Ok((dma, parts, link, inbox, kept));
            }
            other => {
                refuse(id, other, Refusal::NotUp);
            }
        }
    };
    let timer = RadioTimer::new(waits, parts.cycles);
    let mut questions = Questions::new(link);
    // The transmit side's installation, from the bring-up for good: its brand names the rates and the
    // gate of this run alone.
    pinned!(
        run = branded::<PortPools<installed::Layout>, _>(async |mint, _grant| {
            let mut air = MaybeUninit::uninit();
            pinned!(
                ended = serving(
                    bring,
                    &timer,
                    (dma, parts),
                    &mut questions,
                    (&mut air, kept),
                    installed::Installed::new(mint)
                )
            );
            let inbox = match ended.await {
                Left::Failed(bring, (phase, index)) => answer(bring, || {
                    service::BroughtUp::Failed(service::Failure { phase, index })
                }),
                Left::Stopped(id, micros) => answer(id, || service::Stopped::Stopped {
                    micros,
                    keeper: None,
                }),
                Left::Ended(inbox) => inbox,
            };
            match down(inbox).await {
                Ok(never) | Err(never) => match never {},
            }
        })
    );
    run.await
}

/// How the sender's run ended.
enum Left<'e> {
    /// The bring-up failed at its step, the MAC at rest.
    Failed(Reply<'e>, Failure),
    /// Stopped as asked, in so many microseconds.
    Stopped(Reply<'e>, u32),
    /// Stopped for the session, whose PHY failed.
    Ended(&'e mut RadioWork),
}

/// The memory the sender's life takes, claimed before Wi-Fi is on, so that
/// nothing after the MAC's start can fail.
struct Claims {
    table: RxTable<DmaWindow, RING>,
    arena: Arena<SenderRx, BYTES>,
    ring: [Handle<SenderRx>; RING],
    place: &'static mut MaybeUninit<RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>>,
    transmit: transmit::Claimed,
    msdu: &'static mut stream::Msdu,
    frames: queues::Frames,
}

impl Claims {
    fn claim(
        dma: Rights<OfRx>,
        powers: &oer_ip_espressif_wifi_mac_block::TxPowerTable,
    ) -> Result<Self, Failure> {
        let (rx, dma) = dma.next();
        let (rx_table, dma) = dma.next();
        let (tx, dma) = dma.next();
        let (tx_table, dma) = dma.next();
        let (queues, dma) = dma.next();
        let (queues_table, _left) = dma.next();
        let table = RxTable::new(RX_TABLE.share(rx_table));
        let (arena, mut fresh) = Arena::<SenderRx, BYTES>::claim(rx);
        let ring: [Handle<SenderRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let place = RING_PLACE
            .try_init(MaybeUninit::uninit())
            .ok_or((phase::RING, 5))?;
        Ok(Self {
            table,
            arena,
            ring,
            place,
            transmit: transmit::claim((tx, tx_table), powers)?,
            msdu: stream::msdu()?,
            frames: queues::Frames::claim((queues, queues_table))?,
        })
    }
}

/// The sender's run: its start, then each step the host asks for, until its stop
/// or the session's need of one. Every way out sends the MAC home at rest: before
/// its core's opening as it is, after it through the one stop.
async fn serving<'e, 'id>(
    bring: Reply<'e>,
    timer: &RadioTimer<'_>,
    (dma, parts): (Rights<OfRx>, PortParts),
    questions: &mut Questions<RadioNotify>,
    (air, kept): (&mut MaybeUninit<transmit::Air>, &mut Kept),
    installed: installed::Installed<'id>,
) -> Left<'e> {
    let PortParts {
        mut walker,
        mut power_irq,
        identity,
        cycles,
    } = parts;
    let installed::Installed { port, mut gate } = installed;
    let gate = &mut gate;
    let (station, ap) = (identity.station, identity.ap);
    // The sender's frame number, one a frame it sends to the receiver or
    // broadcasts, so that each frame is told apart.
    let mut sequence: u16 = 0;
    // What can fail of the sender's own is claimed before the MAC is asked for.
    let claimed = Cold::of(identity).and_then(|cold| {
        let claims = Claims::claim(dma, cold.powers.table())?;
        Ok((cold, claims))
    });
    let (mut cold, claims) = match claimed {
        Ok(claimed) => claimed,
        Err(failure) => return Left::Failed(bring, failure),
    };
    let Claims {
        table,
        arena,
        ring,
        place,
        transmit: claimed,
        msdu,
        mut frames,
    } = claims;
    let started = questions
        .start(&mut walker, &mut cold, timer, |_mac| {})
        .await;
    let (prepared, waited) = match started {
        Ok(started) => started,
        Err(failure) => return Left::Failed(bring, failure),
    };
    let parts = RxRingParts {
        table,
        walker,
        arena,
        ring,
    };
    // Nobody of this image opens the power bank.
    power_irq.mask_all_power_interrupts();
    let (mut run, mut ring, enabled) = begin::<_, BYTES, RING, SERVED, _>(
        (prepared, cold.powers.table()),
        |open| open,
        place,
        parts,
    );
    let mut sender = transmit::begin(claimed, port, air);
    let mut inbox = answer(bring, || service::BroughtUp::Up {
        station,
        ap,
        lent_micros: waited.lent,
        channel_micros: waited.channel,
        // The PHY is the session's own.
        phy: None,
    });
    // The receiver the host named, absent until its `target`.
    let mut receiver = None;
    let Kept { rounds, stream } = kept;
    let mut steps = Steps::Open;
    let (stopped, began) = loop {
        let came = {
            pinned!(mut asked = inbox.arrived());
            pinned!(mut needed = questions.stop_needed());
            core::future::poll_fn(|cx| {
                if needed.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Came::StopNeeded);
                }
                asked.as_mut().poll(cx).map(|()| Came::Command)
            })
            .await
        };
        if let Came::StopNeeded = came {
            break (Stop::Needed(inbox), timer.now());
        }
        let (request, id) = lent::next(inbox).await;
        match request {
            SenderCommand::SnapshotUp(request) => {
                let power = transmit::queue_power(run.open());
                inbox = answer(id, || pair::page(&power, request.page));
            }
            SenderCommand::BringUp(_) => {
                inbox = answer(id, || service::BroughtUp::Refused(Refusal::AlreadyUp));
            }
            SenderCommand::LevelRestart(_) => {
                inbox = answer(id, || service::LevelRestarted::Refused(Refusal::AlreadyUp));
            }
            SenderCommand::ReceiveCounters(_) => {
                inbox = answer(id, || {
                    pair::counters(
                        run.readings(),
                        Some({
                            let controls = ring.descriptor_controls();
                            pair::ring_state(
                            ring.standing(),
                            controls.map(|control| {
                                #[expect(
                                    clippy::disallowed_methods,
                                    reason = "the probe reports a descriptor's control word as the hardware holds it"
                                )]
                                control.word()
                            }),
                            controls.map(pair::seat),
                        )
                        }),
                    )
                })
            }
            SenderCommand::Target(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::Targeted::Refused(Refusal::StepFailed));
            }
            SenderCommand::Round(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::Sent::Refused(Refusal::StepFailed));
            }
            SenderCommand::Single(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::SentOne::Refused(Refusal::StepFailed));
            }
            SenderCommand::AskRecord(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::RecordTold::Refused(Refusal::StepFailed));
            }
            SenderCommand::Burst(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::Bursted::Refused(Refusal::StepFailed));
            }
            SenderCommand::Keyed(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::KeyedSent::Refused(Refusal::StepFailed));
            }
            SenderCommand::Stream(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || {
                    service::Streamed::of(service::StreamEnded::Refused(Refusal::StepFailed))
                });
            }
            SenderCommand::Words(request) => {
                let _open: &mut _ = run.open();
                inbox = answer(id, || words::words(&request));
            }
            SenderCommand::Template(request) => {
                match apart!(sender.template(run.open(), timer, &request)) {
                    Ok(ended) => inbox = answer(id, || service::TemplateSent::Ended(ended)),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::TemplateSent::Failed(service::Failure { phase, index })
                        });
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Replay(request) => {
                let open: &mut _ = run.open();
                if request.start_tsfs {
                    let mut hal = open.wifi_mac_hal();
                    hal.reset_and_start_access_point_tsf();
                    hal.enable_station_tsf();
                }
                if request.keys
                    && let Some(peer) = receiver
                {
                    transmit::install_key(run.open(), peer);
                    transmit::install_group_key(run.open(), peer);
                }
                let ran = apart!(words::replay(timer, &request));
                if request.keys {
                    transmit::remove_key(run.open());
                }
                inbox = answer(id, || ran);
            }
            SenderCommand::CcaWindow(request) => {
                let _open: &mut _ = run.open();
                let counted = words::cca_window(timer, request).await;
                inbox = answer(id, || counted);
            }
            SenderCommand::Survey(request) => {
                let _open: &mut _ = run.open();
                let seen = words::survey(timer, request).await;
                inbox = answer(id, || seen);
            }
            SenderCommand::Watch(request) => {
                let _open: &mut _ = run.open();
                let seen = words::watch(timer, request).await;
                inbox = answer(id, || seen);
            }
            SenderCommand::Aside(request) => {
                oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::MEASURE_POWER.store(
                    request.power.map_or(i32::MAX, i32::from),
                    core::sync::atomic::Ordering::SeqCst,
                );
                let went = match request.channel {
                    None => Ok(()),
                    Some(to) => aside(&mut run, questions, &cycles, cold.powers.table(), to).await,
                };
                inbox = answer(id, || match went {
                    Ok(()) => service::AsideIs::There,
                    Err((phase, index)) => {
                        service::AsideIs::Failed(service::Failure { phase, index })
                    }
                });
            }
            SenderCommand::QueueRun(_) if matches!(steps, Steps::Failed) => {
                inbox = answer(id, || service::QueueRan::Refused(Refusal::StepFailed));
            }
            SenderCommand::QueueRun(request) => {
                let lanes = match crate::lanes::lanes(&request) {
                    Ok(lanes) => lanes,
                    Err(refusal) => {
                        inbox = answer(id, || service::QueueRan::Refused(refusal));
                        continue;
                    }
                };
                let ran =
                    apart!(frames.run(run.open(), timer, &mut sender, station, (&request, lanes),));
                match ran {
                    Ok(ran) => {
                        if matches!(ran, service::QueueRan::Ran { hung: Some(_), .. }) {
                            // Queue 0 sends no more.
                            steps = Steps::Failed;
                        }
                        inbox = answer(id, || ran);
                    }
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::QueueRan::Failed(service::Failure { phase, index })
                        });
                        // A frame may still be the hardware's.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Stream(request) => {
                let refused =
                    |refusal| service::Streamed::of(service::StreamEnded::Refused(refusal));
                let Some(peer) = receiver else {
                    inbox = answer(id, || refused(Refusal::NoReceiver));
                    continue;
                };
                // Opened as the installation was made, for its life.
                let GateNow::Open(open_gate) = gate.now() else {
                    inbox = answer(id, || refused(Refusal::Down));
                    continue;
                };
                let data = transmit::Addresses {
                    receiver: peer,
                    transmitter: station,
                    bssid: peer,
                };
                apart!(sender.stream(
                    run.open(),
                    timer,
                    (&data, &request, &mut *msdu),
                    &open_gate,
                    stream,
                ));
                if matches!(stream.came.ended, service::StreamEnded::Failed(_)) {
                    // A chain may still be the hardware's.
                    steps = Steps::Failed;
                }
                inbox = answer(id, || stream.came.clone());
            }
            SenderCommand::Keyed(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::KeyedSent::Refused(Refusal::NoReceiver));
                    continue;
                };
                if !service::SINGLE_LENGTHS.contains(&request.length) {
                    inbox = answer(id, || {
                        service::KeyedSent::Refused(Refusal::LengthOutOfRange)
                    });
                    continue;
                }
                let sent = apart!(sender.keyed(
                    run.open(),
                    timer,
                    transmit::Data {
                        addresses: transmit::Addresses {
                            receiver: peer,
                            transmitter: station,
                            bssid: peer,
                        },
                        length: usize::from(request.length),
                        sequence: 0,
                        rate: service::Rate::Ofdm6M,
                    },
                    request.frames,
                    &mut sequence,
                ));
                match sent {
                    Ok(sent) => inbox = answer(id, || sent),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::KeyedSent::Failed(service::Failure { phase, index })
                        });
                        // The frame may still be the hardware's.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Burst(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Bursted::Refused(Refusal::NoReceiver));
                    continue;
                };
                if let service::To::Receiver { length } = request.to
                    && !service::SINGLE_LENGTHS.contains(&length)
                {
                    inbox = answer(id, || service::Bursted::Refused(Refusal::LengthOutOfRange));
                    continue;
                }
                let (mut ended, mut acknowledged, mut reclaimed) = (0_u16, 0_u16, 0_u16);
                let mut failure = None;
                let mut unheard = heapless::Vec::new();
                let began = timer.now();
                for frame in 0..request.frames {
                    if frame != 0 && request.gap_micros != 0 {
                        wait_micros(timer, u64::from(request.gap_micros)).await;
                    }
                    let sent = match request.to {
                        service::To::Receiver { length } => {
                            sender
                                .single(
                                    run.open(),
                                    transmit::Data {
                                        addresses: transmit::Addresses {
                                            receiver: peer,
                                            transmitter: station,
                                            bssid: peer,
                                        },
                                        length: usize::from(length),
                                        sequence: next(&mut sequence),
                                        rate: request.rate,
                                    },
                                    timer,
                                )
                                .await
                        }
                        service::To::ProbeRequest { length } => {
                            sender
                                .probe_request(
                                    run.open(),
                                    station,
                                    usize::from(length),
                                    next(&mut sequence),
                                    timer,
                                )
                                .await
                        }
                    };
                    match sent {
                        Ok(end) => {
                            ended = ended.saturating_add(1);
                            if let service::FrameEnd::Acknowledged | service::FrameEnd::Sent = end {
                                acknowledged = acknowledged.saturating_add(1);
                            } else {
                                // The first few are told, all are counted.
                                let _told = unheard.push(service::Unheard {
                                    frame,
                                    micros: crate::own_run::micros_between(began, timer.now()),
                                    end,
                                });
                            }
                            // Given back by the hardware's timeout: the
                            // burst goes on with the next frame.
                            reclaimed = reclaimed
                                .saturating_add(u16::from(end == service::FrameEnd::Withdrawn));
                        }
                        Err(failed) => {
                            failure = Some(failed);
                            break;
                        }
                    }
                }
                match failure {
                    None => {
                        inbox = answer(id, || service::Bursted::Sent {
                            ended,
                            acknowledged,
                            reclaimed,
                            unheard,
                        })
                    }
                    Some((phase, index)) => {
                        inbox = answer(id, || {
                            service::Bursted::Failed(service::Failure { phase, index })
                        });
                        // As after a failed single: the frame may still be
                        // the hardware's.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Single(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::SentOne::Refused(Refusal::NoReceiver));
                    continue;
                };
                if !service::SINGLE_LENGTHS.contains(&request.length) {
                    inbox = answer(id, || service::SentOne::Refused(Refusal::LengthOutOfRange));
                    continue;
                }
                match sender
                    .single(
                        run.open(),
                        transmit::Data {
                            addresses: transmit::Addresses {
                                receiver: peer,
                                transmitter: station,
                                bssid: peer,
                            },
                            length: usize::from(request.length),
                            sequence: next(&mut sequence),
                            rate: service::Rate::Ofdm6M,
                        },
                        timer,
                    )
                    .await
                {
                    Ok(end) => inbox = answer(id, || service::SentOne::Ended { end }),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::SentOne::Failed(service::Failure { phase, index })
                        });
                        // As after a failed round: the frame may still be
                        // the hardware's.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::AskRecord(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::RecordTold::Refused(Refusal::NoReceiver));
                    continue;
                };
                let (Some(tid), Some(start)) =
                    (Tid::new(request.tid), SequenceNumber::new(request.start))
                else {
                    inbox = answer(id, || service::RecordTold::Refused(Refusal::NoSuchWindow));
                    continue;
                };
                match sender
                    .ask_record(run.open(), timer, (peer, station), (tid, start))
                    .await
                {
                    Ok((_, Some(report))) => {
                        inbox = answer(id, || service::RecordTold::Told {
                            start: report.start_sequence.get(),
                            bitmap: report.bitmap,
                        });
                    }
                    Ok((end, None)) => inbox = answer(id, || service::RecordTold::Not(end)),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::RecordTold::Failed(service::Failure { phase, index })
                        });
                        // As after a failed single.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Target(request) => {
                receiver = Some(request.receiver);
                inbox = answer(id, || service::Targeted::Targeted);
            }
            SenderCommand::Round(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Sent::Refused(Refusal::NoReceiver));
                    continue;
                };
                let began = timer.now();
                // The rounds polled in a frame of their own; their ends
                // written into the task's place.
                let sent = apart!(amsdu::series(
                    amsdu::AmsduParts {
                        sender: &mut sender,
                        station,
                        peer,
                        rounds: request.rounds,
                    },
                    run.open(),
                    timer,
                    rounds,
                ));
                let micros = timer.now().saturating_duration_since(began).record_micros();
                match sent {
                    Ok(()) => {
                        inbox = answer(id, || service::Sent::Sent {
                            cases: rounds.cases.clone(),
                            micros,
                        })
                    }
                    Err(stop) => {
                        let (phase, index) = stop.failure;
                        inbox = answer(id, || {
                            service::Sent::Failed(service::RoundFailure {
                                failure: service::Failure { phase, index },
                                round: stop.round,
                                tag: stop.tag,
                                micros,
                                bound_millis: transmit::BOUND_MS,
                                queue: transmit::queue_state(run.open()),
                            })
                        });
                        // The frame may still be the hardware's: no round
                        // runs again; the counters, the snapshots and the
                        // stop still answer.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Stop(_) => break (Stop::Asked(id), timer.now()),
        }
    };
    let edge = ring.stop_walker(enabled);
    // The sender starts its ring once a boot: its parts go with this frame.
    let Stopped {
        mut mac,
        parts: _parts,
        place: _place,
    } = stop_after_edge(
        questions,
        run,
        &oer_soc_espressif_esp32s31_drivers_radio_ieee80211::NoHandler,
        ring,
        edge,
        cycles,
    )
    .await;
    sender.retire(&mut mac, timer);
    questions
        .home
        .call(oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::Home::Ended(mac.into()))
        .await;
    let micros = timer.now().saturating_duration_since(began).record_micros();
    match stopped {
        Stop::Asked(id) => Left::Stopped(id, micros),
        Stop::Needed(inbox) => Left::Ended(inbox),
    }
}

/// What came first in the sender's loop.
enum Came {
    Command,
    StopNeeded,
}

/// Why the sender's run stops.
enum Stop<'e> {
    /// The host asked.
    Asked(Reply<'e>),
    /// The session's PHY failed; the host's next command is asked of this end.
    Needed(&'e mut RadioWork),
}
