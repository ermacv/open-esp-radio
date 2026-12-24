//! The sender's boot and its two radio tasks: the radio's session, whole, on the
//! application's level, and the port on the radio's level, the MAC started on the
//! receive ring's atoms over a small ring of its own; then each step the host's program
//! (`hil/scenarios/radio-pair`) asks for over the HIL protocol: the
//! receiver's address the host names (`target`), then case C's rounds
//! (`amsdu`) or cell E's (`ccmp`).
use crate::pair;
use crate::radio::{
    Cold, Failure, Identity, PortParts, Questions, RadioTimer, SessionParts, TaskTimer, apart,
    begin, phase, split, stop_after_edge,
};
use crate::usb;
use core::future::Future as _;
use core::mem::MaybeUninit;
use core::task::Poll;
use oer_hil_services_radio_pair::{self as service, Refusal, SenderCommand, SenderRequest};
use oer_portable_machine_mmio::LayoutWord;
use oer_portable_memory_dma::arena::{Arena, Handle};
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_embassy::EmbassyClock;
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::GateNow;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, PortLink, SessionLink};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{PhyPlace, wait::PhyTimer};
use oer_soc_espressif_esp32s31_drivers_radio_session::Release;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    peripherals::usb_serial_jtag::ConsoleInterrupt,
    peripherals::{
        efuse::{FactoryIdentity, Interface},
        software_interrupt::FromCpu0Irq,
        system_timer::SystimerAlarm1,
        timg0_alarm::Timg0AlarmInterrupt,
    },
    radio::ieee80211::{
        client::OpenMac,
        dma::receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
        registers::WifiRxDmaRegisters,
    },
    system::root::Root,
};
use oer_soc_espressif_family_platform_executor::{Executor, LevelLine, LevelNotify};

/// The sender's receive ring: eight descriptors, each buffer of 256
/// octets with the 64-octet header below its floor. The MAC's start takes
/// it; the sender serves no frame of it, and the counters report its state.
const RING: usize = 8;
/// The longest unit the sender serves of its ring: none.
const SERVED: usize = 1_600;
const SIZE: usize = 1_664;
/// MEASURE (`tasks/754`, H): as many spares.
const SPARES: usize = 8;
const BUFFERS: usize = RING + SPARES;
const BYTES: usize = BUFFERS * SIZE;

oer_portable_memory_dma::arena! {
    /// The sender's receive buffers.
    pub(crate) SenderRx: window DmaWindow, count 16, size 1664, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "case_c_sender_rx";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "case_c_sender_rx_table";
}
type Ring = RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_task: 2; radio_irq: 4; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = SystimerAlarm1 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 1, SystimerAlarm1>, line 42, context app, hart 0, Hardware;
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
pub type RadioWork = crate::radio::Work<SenderCommand, Outcome, RadioNotify>;

/// What the radio level's task is started with, and what its end gives
/// back whole: a second start takes exactly what the first took.
pub struct RadioStart {
    parts: PortParts,
    link: PortLink<RadioNotify>,
    work: RadioWork,
    alarm: RadioAlarmProgram,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram = oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: RadioStart, future<'a>: SessionRun<'a>, output: RadioStart,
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
oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
        session: Session = session_task;
    }
}
oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(
    main,
    oer_soc_espressif_esp32s31_hal::system::platform::Port,
    hook = crate::diagnostic::panic,
    exception = crate::diagnostic::exception
);
fn main(
    handoff: oer_soc_espressif_family_platform_runtime::Handoff<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >,
) -> ! {
    let (rights, mut handoff) = handoff.into_parts();
    let root = Root::take(rights);
    // The boot hart's proof, from the identity its hand-off minted.
    let on_hart = handoff.pre_admission().hart().on_hart();
    let (
        (
            table,
            last,
            runtime_efuse,
            runtime_radio,
            runtime_system_timer,
            runtime_wifi_interrupts,
            runtime_software_interrupts,
            runtime_entropy,
            runtime_watchdogs,
            runtime_cycles,
            runtime_timg0,
            runtime_pend_lines,
        ),
        adopted,
    ) = match oer_soc_espressif_family_platform_runtime::adoption::run::<
        oer_soc_espressif_esp32s31_composition::Esp32s31,
        _,
        _,
    >(
        handoff,
        root.into_runtime(),
        InterruptTable,
        |(hardware, table, _hart1)| {
            let reset_causes =
                oer_soc_espressif_esp32s31_composition::reset_causes::read(hardware.reset_cause);
            // Before the records are printed and cleared.
            let last = oer_soc_espressif_esp32s31_composition::start::Last::of(reset_causes);
            crate::diagnostic::report_previous();
            (
                table,
                last,
                hardware.efuse,
                hardware.radio,
                hardware.system_timer,
                hardware.wifi_interrupts,
                hardware.software_interrupts,
                hardware.entropy,
                hardware.watchdogs,
                hardware.cycles,
                hardware.timg0_alarm,
                hardware.pend_lines,
            )
        },
    ) {
        Ok(value) => value.into_parts(),
        Err(error) => fail(error.name()),
    };
    let (interrupts, _) =
        oer_soc_espressif_family_interrupt_table::Table::tokens(InterruptTable, table);
    crate::diagnostic::phase(1);
    let factory = FactoryIdentity::read(runtime_efuse);
    let station = factory.address(Interface::Station);
    let ap = factory.address(Interface::AccessPoint);
    let timer = runtime_system_timer;
    // The application's executor is the time driver's writer: the radio's
    // level task has a timer of its own (TIMG0 T0).
    let timer_ready = oer_soc_espressif_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_soc_espressif_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.parts().0,
        adopted.router(),
        interrupts.app_alarm,
        timer.alarm1,
    )
    .unwrap_or_else(|fault| {
        fault.reset::<oer_soc_espressif_esp32s31_hal::system::platform::Port>()
    });
    // No other executor binds an alarm: the readiness is not asked again.
    let _ = timer_ready;
    // No Wi-Fi interrupt consumer is installed: the session polls, and the bank
    // stays masked. Its
    // stale RAW is acknowledged once, and nothing reads the bank after.
    let oer_soc_espressif_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_enable: mut mac_irq,
        mut mac_events,
        power: mut power_irq,
    } = runtime_wifi_interrupts;
    mac_irq.mask_all_mac_interrupts();
    power_irq.mask_all_power_interrupts();
    let stale = mac_events.mac_interrupt_raw();
    mac_events.acknowledge_mac_interrupt_raw(stale);
    let software = runtime_software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            adopted.router(),
            interrupts.radio,
        );
    let pend_lines = runtime_pend_lines;
    let alarm_line = adopted.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: runtime_timg0.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    );
    let alarm = RadioAlarmProgram::new(runtime_timg0.program, alarm_line, &on_hart);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let asked = RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let mut rng = oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(
        runtime_entropy,
        runtime_cycles,
    );
    let (seed, boot) = match (rng.random(), rng.random(), rng.random()) {
        (Ok(seed), Ok(high), Ok(low)) => (seed, (u64::from(high) << 32) | u64::from(low)),
        _ => fail(name!("entropy"; 32)),
    };
    let (console, pads) = match usb::open(&on_hart, adopted.router(), interrupts.console_usb) {
        Ok(value) => value,
        Err(error) => fail(error.reason()),
    };
    // The pads stay held by `main`, which never returns, so that nothing
    // switches them off: `pads` lives to the end of `main`.
    // The owner's cold snapshot, read before the radio is split between its
    // two tasks.
    let Some(HostPlace { writer, cold }) = HOST_PLACE.try_take() else {
        fail(name!("console-place"; 32));
    };
    {
        let observed = runtime_radio.observe_power();
        let platform = runtime_radio.observe_platform_clocks(&observed.1);
        let agc_disable = pair::agc_disable(&runtime_radio, &observed.1);
        pair::cold(
            cold,
            last.cause().code().get(),
            observed,
            runtime_radio.observe_sensor_power_word(),
            agc_disable,
            platform,
            (pads.received(), pair::debugger_attached()),
        );
    }
    let observing = Observing { cold };
    let identity = Identity { seed, station, ap };
    let Some((session, parts)) = split(runtime_radio, mac_irq, power_irq, identity, runtime_cycles)
    else {
        fail(name!("radio-split"; 32));
    };
    let notify = || RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let (Some(link), Some(release)) = (
        LINK.try_init(Link::new(notify)),
        RELEASE.try_init(oer_portable_memory_hand_over::exchange::Exchange::new()),
    ) else {
        fail(name!("radio-link"; 32));
    };
    let (link, session_link) = link.split();
    let (release, released) = release.split();
    let session = Session {
        parts: session,
        link: session_link,
        released,
    };
    let Some(handover) = RADIO.try_init(crate::radio::handover(asked)) else {
        fail(name!("radio-handover"; 32));
    };
    let (commands, work) = handover.split();
    let commands = oer_hil_agent::line::Line::new(commands);
    // The acceptance point: the radio level's task started, its line
    // enabled; its first entry comes once interrupts are enabled.
    radio_line.start(
        resting,
        RadioStart {
            parts,
            link,
            work,
            alarm,
        },
        &on_hart,
    );
    let host = Host {
        console,
        boot,
        last,
        writer,
        observing,
        owner: Owner {
            commands,
            release: oer_hil_agent::line::Line::new(release),
            radio: radio_line,
            pend,
            hart: on_hart,
        },
    };
    let (router, hart) = adopted.enable_interrupts();
    Executor::<Esp32s31, 0>::new(software.line0).run(
        &hart,
        &router,
        interrupts.wake,
        software.irq0,
        (),
        move |spawner| {
            if AppTasks::watchdog(spawner, runtime_watchdogs.rtc).is_err()
                || AppTasks::host(spawner, host).is_err()
                || AppTasks::session(spawner, session).is_err()
            {
                fail(name!("task"; 32));
            }
        },
    )
}

fn fail(reason: Name<32>) -> ! {
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >(reason, || {
        let _ = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_records_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(
    start: oer_soc_espressif_family_platform_executor::Given<'_, ArmedRtcWatchdog>,
) {
    let watchdog = start.take();
    match feed_every(watchdog, &EmbassyClock, RTC_WATCHDOG_FEED_PERIOD).await {}
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The sender: the base module and the sender's requests.
    KEYS = [SenderRequest]
}

/// What the sender announces in its Hello.
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// What the console's task keeps where it lies: the console's writer, and the
/// cold snapshot, which `main` fills before the task starts.
struct HostPlace {
    writer: oer_hil_agent::Writer,
    cold: pair::Readings,
}

static HOST_PLACE: static_cell::ConstStaticCell<HostPlace> =
    static_cell::ConstStaticCell::new(HostPlace {
        writer: oer_hil_agent::Writer::new(),
        cold: pair::Readings::new(),
    });

/// What the radio level's task gives for a command: one variant an
/// endpoint's answer, a refusal included. Its copy into the hand-over's
/// place and out of it is a payload's copy.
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
    Bursted(service::Bursted),
    KeyedSent(service::KeyedSent),
    FrameSent(service::FrameSent),
    HeIs(service::HeIs),
    Relayed(service::Relayed),
    GroupKeyIs(service::GroupKeyIs),
    Heard(service::Heard),
    Echoed(service::Echoed),
    Streamed(service::Streamed),
    QueueRan(service::QueueRan),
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

impl From<service::SentOne> for Answer {
    fn from(answer: service::SentOne) -> Self {
        Self::SentOne(answer)
    }
}

impl From<service::FrameSent> for Answer {
    fn from(answer: service::FrameSent) -> Self {
        Self::FrameSent(answer)
    }
}

impl From<service::HeIs> for Answer {
    fn from(answer: service::HeIs) -> Self {
        Self::HeIs(answer)
    }
}

impl From<service::GroupKeyIs> for Answer {
    fn from(answer: service::GroupKeyIs) -> Self {
        Self::GroupKeyIs(answer)
    }
}

impl From<service::Heard> for Answer {
    fn from(answer: service::Heard) -> Self {
        Self::Heard(answer)
    }
}

impl From<service::Relayed> for Answer {
    fn from(answer: service::Relayed) -> Self {
        Self::Relayed(answer)
    }
}

impl From<service::Echoed> for Answer {
    fn from(answer: service::Echoed) -> Self {
        Self::Echoed(answer)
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
            Self::KeyedSent(answer) => frame.write(answer),
            Self::FrameSent(answer) => frame.write(answer),
            Self::HeIs(answer) => frame.write(answer),
            Self::Relayed(answer) => frame.write(answer),
            Self::GroupKeyIs(answer) => frame.write(answer),
            Self::Heard(answer) => frame.write(answer),
            Self::Echoed(answer) => frame.write(answer),
            Self::Streamed(answer) => frame.write(answer),
            Self::QueueRan(answer) => frame.write(answer),
            Self::Bursted(answer) => frame.write(answer),
        }
    }
}

/// The radio's owner, running on the application's level: the console calls
/// it for each command, and it commands the radio level's task through the
/// radio's hand-over, whose asking end it holds alone.
pub(crate) struct Owner {
    commands: crate::radio::Commands<SenderCommand, Outcome, RadioNotify>,
    /// The application's question for the radio back.
    release: oer_hil_agent::line::Line<'static, Release, ()>,
    /// The radio level's line, in the owner's place for the image's life.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_machine_riscv::OnHart<0>,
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

impl oer_hil_agent::serve::Run<Owner> for SenderCommand {
    type Answer = Answer;
    type Trap = core::convert::Infallible;
    async fn run(self, owner: &mut Owner) -> oer_hil_agent::serve::Ran<Answer, Self::Trap> {
        use oer_hil_agent::serve::{After, Unanswered};
        let restart = match self {
            SenderCommand::LevelRestart(request) => Some(request.disabled),
            _ => None,
        };
        // One command is in work at a time by the console's borrow of the
        // owner.
        match owner.commands.call(self).await {
            // The port at rest: the PHY goes down with the radio's release.
            Outcome::Answer(Answer::Stopped(stopped @ service::Stopped::Stopped { .. })) => {
                owner.release.call(Release).await;
                Ok((Answer::Stopped(stopped), After::Nothing))
            }
            Outcome::Answer(answer) => Ok((answer, After::Nothing)),
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            Outcome::Ending => {
                let Some(disabled) = restart else {
                    return Err(Unanswered);
                };
                let pend = &owner.pend;
                let restarted = crate::radio::restart(
                    &mut owner.radio,
                    &owner.hart,
                    |hart| pend.from_task(hart),
                    &POLLS,
                    disabled,
                )
                .await;
                Ok((Answer::LevelRestarted(restarted), After::Nothing))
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
static RADIO: static_cell::StaticCell<crate::radio::Handover<SenderCommand, Outcome, RadioNotify>> =
    static_cell::StaticCell::new();

/// What the host's link takes at boot: the console, this boot's identity,
/// what the adoption read and the mailbox's console end.
pub(crate) struct Host {
    pub(crate) console: usb::Console,
    pub(crate) boot: u64,
    pub(crate) last: oer_soc_espressif_esp32s31_composition::start::Last,
    pub(crate) writer: &'static mut oer_hil_agent::Writer,
    pub(crate) observing: Observing,
    pub(crate) owner: Owner,
}

/// The application level's task: the HIL console, which hands each request
/// to the radio level's worker through the mailbox and writes the worker's
/// answers. Its own worker never ends: the sender's work is the radio
/// level's.
async fn host_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Host>) {
    // Kept whole where it lies between the waits: taken apart here, it would
    // cross this poll's frame.
    let mut host = start.take();
    oer_hil_agent::serve::<SenderRequest, _, _>(
        &mut host.console,
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.owner,
        },
    )
    .await
}

mod amsdu;
#[cfg(feature = "ccmp")]
mod ccmp;
mod installed;
mod queues;
mod rates;
mod relay;
mod stream;
mod transmit;

/// The link of the port and the session, for the image's life.
static LINK: static_cell::StaticCell<Link<RadioNotify>> = static_cell::StaticCell::new();
/// The application's question for the radio back. Both ends are tasks of the
/// application's executor, so an ordinary waker tells either.
static RELEASE: static_cell::StaticCell<
    oer_portable_memory_hand_over::exchange::Exchange<Release, ()>,
> = static_cell::StaticCell::new();

/// What the session's task is started with.
pub(crate) struct Session {
    parts: SessionParts,
    link: SessionLink<RadioNotify>,
    released: oer_portable_memory_hand_over::exchange::Answering<'static, Release, ()>,
}

/// The radio's session, the product's whole: a task of its own that never ends.
async fn session_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Session>) {
    // Kept whole where it lies between the waits, as the host's.
    let mut session = start.take();
    let timer = PhyTimer::new(&EmbassyClock, session.parts.cycles);
    let mut place = MaybeUninit::uninit();
    let place = PhyPlace::place(
        &mut place,
        &mut session.parts.radio,
        &mut session.parts.right,
        &mut session.parts.bus,
        &timer,
    );
    let life = core::pin::pin!(oer_soc_espressif_esp32s31_drivers_radio_session::session(
        oer_soc_espressif_esp32s31_drivers_radio_session::Radio {
            place,
            sensor: &mut session.parts.sensor,
            timer: &timer,
        },
        session.parts.wifi,
        &mut session.link,
        &mut session.released,
        &crate::radio::POLICY,
        oer_soc_espressif_esp32s31_drivers_radio_phy::NoopPhyObserver,
    ));
    match life.await {}
}

type SessionRun<'a> = impl core::future::Future<Output = RadioStart>;

/// The radio level's one task: the worker that drives the radio, each step
/// as the host asks for it, under its timer's driver, its polls counted.
/// Ended before its bring-up by a restart, it gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future<'a>(
    start: oer_soc_espressif_family_platform_executor::Given<'a, RadioStart>,
    _own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun<'a> {
    async move {
        // Kept whole where it lies between the waits: taken apart here, it
        // would cross this poll's frame.
        let mut start = start.take();
        let timer = TaskTimer::new(EmbassyClock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let worked = {
            // The transmit side's installation is the worker's life: its
            // brand names the rates and the gate of this run alone.
            let body = core::pin::pin!(oer_protocols_radio_contracts_installation::branded(
                async |mint, _grant| {
                    let installed = installed::Installed::new(mint);
                    core::pin::pin!(worker(
                        start.parts,
                        start.link,
                        start.work,
                        &timer,
                        installed
                    ))
                    .await
                }
            ));
            let mut driven =
                core::pin::pin!(oer_soc_espressif_family_platform_executor::level::drive(
                    &timer,
                    &mut start.alarm,
                    body,
                ));
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        match worked {
            Ok((parts, link, work)) => RadioStart {
                parts,
                link,
                work,
                alarm: start.alarm,
            },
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
type Reply<'e> = crate::radio::Done<'e, SenderCommand, Outcome, RadioNotify>;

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
        SenderCommand::Burst(_) => answer(identity, || service::Bursted::Refused(refusal)),
        SenderCommand::SendFrame(_) => answer(identity, || service::FrameSent::Refused(refusal)),
        SenderCommand::HeAsk(_) => answer(identity, || service::HeIs::Refused(refusal)),
        SenderCommand::Relay(_) => answer(identity, || service::Relayed::Refused(refusal)),
        SenderCommand::GroupKey(_) => answer(identity, || service::GroupKeyIs::Refused(refusal)),
        SenderCommand::Hear(_) => answer(identity, || service::Heard::Refused(refusal)),
        SenderCommand::Echo(_) => answer(identity, || service::Echoed::Refused(refusal)),
        SenderCommand::Keyed(_) => answer(identity, || service::KeyedSent::Refused(refusal)),
        SenderCommand::Stream(_) => answer(identity, || {
            service::Streamed::of(service::StreamEnded::Refused(refusal))
        }),
        SenderCommand::QueueRun(_) => answer(identity, || service::QueueRan::Refused(refusal)),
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
        let (request, identity) = inbox.next().await;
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

/// The sender's worker: each step the host asks for, in its order.
/// A restart asked before the bring-up ends it, the port's parts, its ends of the
/// link and the hand-over's end given back.
async fn worker(
    parts: PortParts,
    link: PortLink<RadioNotify>,
    mut inbox: RadioWork,
    waits: &TaskTimer,
    installed: installed::Installed<'_>,
) -> Result<(PortParts, PortLink<RadioNotify>, RadioWork), core::convert::Infallible> {
    let bring = loop {
        let (request, id) = inbox.next().await;
        match request {
            SenderCommand::BringUp(_) => break id,
            // Before the bring-up: the end, answered before the task returns.
            SenderCommand::LevelRestart(_) => {
                id.answer(Outcome::Ending);
                return Ok((parts, link, inbox));
            }
            other => {
                refuse(id, other, Refusal::NotUp);
            }
        }
    };
    let timer = RadioTimer::new(waits, parts.cycles);
    let mut air = MaybeUninit::uninit();
    let mut questions = Questions::new(link);
    let ended = core::pin::pin!(serving(
        bring,
        &timer,
        parts,
        &mut questions,
        &mut air,
        installed
    ));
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
    down(inbox).await.map(|never| match never {})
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
    table: RxTable<RING>,
    arena: Arena<SenderRx, BYTES>,
    ring: [Handle<SenderRx>; RING],
    spares: relay::Spares,
    place: &'static mut MaybeUninit<RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>>,
    transmit: transmit::Claimed,
    msdu: &'static mut stream::Msdu,
    frames: queues::Frames,
}

impl Claims {
    fn claim(sources: &mut crate::radio::Sources) -> Result<Self, Failure> {
        let table = RX_TABLE.share().ok_or((phase::RING, 0))?;
        let table = RxTable::new(table);
        let (arena, mut fresh) = Arena::<SenderRx, BYTES>::claim().ok_or((phase::RING, 2))?;
        let ring: [Handle<SenderRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let spares: [Handle<SenderRx>; SPARES] = first_of(&mut fresh).ok_or((phase::RING, 4))?;
        let place = RING_PLACE
            .try_init(MaybeUninit::uninit())
            .ok_or((phase::RING, 5))?;
        Ok(Self {
            table,
            arena,
            ring,
            spares: heapless::Vec::from_array(spares),
            place,
            transmit: transmit::claim(sources)?,
            msdu: stream::msdu()?,
            frames: queues::Frames::claim()?,
        })
    }
}

/// The sender's run: its start, then each step the host asks for, until its stop
/// or the session's need of one. Every way out sends the MAC home at rest: before
/// its core's opening as it is, after it through the one stop.
async fn serving<'e, 'id>(
    bring: Reply<'e>,
    timer: &RadioTimer<'_>,
    parts: PortParts,
    questions: &mut Questions<RadioNotify>,
    air: &mut MaybeUninit<transmit::Air<'id>>,
    installed: installed::Installed<'id>,
) -> Left<'e> {
    let PortParts {
        mut walker,
        mut mac_irq,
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
    let claimed = Cold::of(identity).and_then(|mut cold| {
        let claims = Claims::claim(&mut cold.sources)?;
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
        mut spares,
        place,
        transmit: claimed,
        msdu,
        mut frames,
    } = claims;
    // Masked before the MAC's cold preparation, until the walker runs.
    mac_irq.mask_all_mac_interrupts();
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
    let (mut run, mut ring, enabled) = begin::<_, BYTES, RING, SERVED, _>(
        prepared,
        |open| open,
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Masked::take(&mut power_irq),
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
    // The last round's ends, written by the rounds where they are kept.
    let mut cases = heapless::Vec::new();
    // The last stream's answer, written by the stream where it is kept.
    let mut streamed = service::Streamed::of(service::StreamEnded::Sent);
    let mut steps = Steps::Open;
    let (stopped, began) = loop {
        let came = {
            let mut asked = core::pin::pin!(inbox.arrived());
            let mut needed = core::pin::pin!(questions.stop_needed());
            core::future::poll_fn(|cx| {
                if needed.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Came::StopNeeded);
                }
                asked.as_mut().poll(cx).map(|()| Came::Command)
            })
            .await
        };
        if let Came::StopNeeded = came {
            break (Stop::Needed(inbox), EmbassyClock.now());
        }
        let (request, id) = inbox.next().await;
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
                    &mut streamed,
                ));
                if matches!(streamed.ended, service::StreamEnded::Failed(_)) {
                    // A chain may still be the hardware's.
                    steps = Steps::Failed;
                }
                inbox = answer(id, || streamed.clone());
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
            SenderCommand::SendFrame(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::FrameSent::Refused(Refusal::NoReceiver));
                    continue;
                };
                let (mut went, mut rest) = (0_u16, 0_u16);
                let mut ended = apart!(sender.octets(run.open(), timer, &request, peer));
                for _ in 1..request.times {
                    match ended {
                        Ok(service::FrameEnd::Acknowledged | service::FrameEnd::Sent) => {
                            went = went.saturating_add(1);
                        }
                        Ok(_) => rest = rest.saturating_add(1),
                        Err(_) => break,
                    }
                    wait_micros(timer, u64::from(request.gap_micros)).await;
                    ended = apart!(sender.octets(run.open(), timer, &request, peer));
                }
                match ended {
                    Ok(end) if request.times <= 1 => {
                        inbox = answer(id, || service::FrameSent::Sent(end));
                    }
                    Ok(end) => {
                        if let service::FrameEnd::Acknowledged | service::FrameEnd::Sent = end {
                            went = went.saturating_add(1);
                        } else {
                            rest = rest.saturating_add(1);
                        }
                        inbox = answer(id, || service::FrameSent::Several { went, rest });
                    }
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::FrameSent::Failed(service::Failure { phase, index })
                        });
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::HeAsk(request) => {
                let words = relay::he(run.open(), request);
                inbox = answer(id, || service::HeIs::Words(words));
            }
            SenderCommand::GroupKey(request) => {
                let is = relay::group_key(run.open(), request);
                inbox = answer(id, || is);
            }
            SenderCommand::Hear(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Heard::Refused(Refusal::NoReceiver));
                    continue;
                };
                let mut own = relay::Own {
                    ring: &mut ring,
                    arena,
                    spares: &mut spares,
                    station,
                    peer,
                };
                let counts = apart!(relay::hear(timer, &mut own, request));
                inbox = answer(id, || service::Heard::Done(counts));
            }
            SenderCommand::Relay(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Relayed::Refused(Refusal::NoReceiver));
                    continue;
                };
                let mut own = relay::Own {
                    ring: &mut ring,
                    arena,
                    spares: &mut spares,
                    station,
                    peer,
                };
                match apart!(relay::relay(
                    &mut sender,
                    run.open(),
                    timer,
                    &mut own,
                    request
                )) {
                    Ok(counts) => inbox = answer(id, || service::Relayed::Done(counts)),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::Relayed::Failed(service::Failure { phase, index })
                        });
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Echo(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Echoed::Refused(Refusal::NoReceiver));
                    continue;
                };
                let mut own = relay::Own {
                    ring: &mut ring,
                    arena,
                    spares: &mut spares,
                    station,
                    peer,
                };
                match apart!(relay::echo(
                    &mut sender,
                    run.open(),
                    timer,
                    &mut own,
                    request
                )) {
                    Ok(counts) => inbox = answer(id, || service::Echoed::Done(counts)),
                    Err((phase, index)) => {
                        inbox = answer(id, || {
                            service::Echoed::Failed(service::Failure { phase, index })
                        });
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
                                    micros: crate::radio::micros_between(began, timer.now()),
                                    end,
                                });
                            }
                            // Given back by the hardware's timeout: the
                            // burst goes on with the next frame.
                            reclaimed = reclaimed.saturating_add(u16::from(
                                end == service::FrameEnd::ContentionLimit,
                            ));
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
            SenderCommand::Target(request) => {
                receiver = Some(request.receiver);
                inbox = answer(id, || service::Targeted::Targeted);
            }
            SenderCommand::Round(request) => {
                let Some(peer) = receiver else {
                    inbox = answer(id, || service::Sent::Refused(Refusal::NoReceiver));
                    continue;
                };
                let began = EmbassyClock.now();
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
                    &mut cases,
                ));
                let micros = u32::try_from(
                    EmbassyClock
                        .now()
                        .saturating_duration_since(began)
                        .as_micros(),
                )
                .unwrap_or(u32::MAX);
                match sent {
                    Ok(()) => {
                        inbox = answer(id, || service::Sent::Sent {
                            cases: cases.clone(),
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
            SenderCommand::Stop(_) => break (Stop::Asked(id), EmbassyClock.now()),
        }
    };
    let bank = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Masked::take(&mut mac_irq);
    let edge = ring.stop_walker(enabled);
    let mut down = stop_after_edge(questions, run, &bank, ring, edge, cycles).await;
    sender.retire(&mut down.mac, timer);
    // Both banks' guards end while the MAC's block is clocked: Wi-Fi goes off
    // once the MAC is home.
    drop((bank, down.power));
    questions.home.call(down.mac.into()).await;
    let micros = u32::try_from(
        EmbassyClock
            .now()
            .saturating_duration_since(began)
            .as_micros(),
    )
    .unwrap_or(u32::MAX);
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
