//! The sender's boot and its radio session: Wi-Fi brought up over the radio
//! domain the probe holds (`radio`), the MAC started on the receive ring's
//! atoms over a small ring of its own, then each step the host's program
//! (`hil/scenarios/radio-pair`) asks for over the HIL protocol: the
//! receiver's address the host names (`target`), then case C's rounds
//! (`amsdu`) or cell E's (`ccmp`).
use crate::pair;
use crate::radio::{
    Cold, Failure, Identity, On, Placed, RadioTimer, Registered, SessionParts, TaskTimer, TunedIn,
    apart, begin, phase, place, prepare, register_observed, stop_after_edge, tune_in,
};
use crate::usb;
use core::mem::MaybeUninit;
use oer_hil_services_radio_pair::{self as service, Refusal, SenderCommand, SenderRequest};
use oer_portable_clock::{Clock, Timer};
use oer_portable_diagnostics::{Name, name};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_memory::arena::{Arena, Handle};
use oer_portable_mmio::LayoutWord;
use oer_portable_time::Duration;
use oer_protocols_ieee80211_contracts_port::GateNow;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    PoweredTemperature, SAR_I2C_RESET_SETTLE,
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
        client::{MacAtRest, UnresetMac, WifiOff},
        dma::{
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
            space::ChipDma,
        },
        registers::WifiRxDmaRegisters,
    },
    system::owner::{MacInterruptEnable, MacPowerInterruptRegisters, RadioAccess},
    system::root::Root,
};
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_family_platform_executor::{Executor, LevelLine, LevelNotify};

/// The sender's receive ring: eight descriptors, each buffer of 256
/// octets with the 64-octet header below its floor. The MAC's start takes
/// it; the sender serves no frame of it, and the counters report its state.
const RING: usize = 8;
/// The longest unit the sender serves of its ring: none.
const SERVED: usize = 0;
const SIZE: usize = 256;
const BUFFERS: usize = RING;
const BYTES: usize = BUFFERS * SIZE;

oer_portable_memory::arena! {
    /// The sender's receive buffers.
    pub(crate) SenderRx: window DmaWindow, count 8, size 256, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        as oer_soc_espressif_esp32s31_hal::system::memory::dma_static::DmaStatic
        in block "case_c_sender_rx";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "case_c_sender_rx_table";
}
type Ring = RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; radio_task: 2; radio_irq: 4; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_platform_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = SystimerAlarm1 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 1, SystimerAlarm1>, line 42, context app, hart 0, Hardware;
}

/// The radio level's pend: by TIMG0 T0's handler above it, or by the
/// owner's task below it.
pub type RadioPend = oer_soc_espressif_family_platform_interrupt_table::Pend<
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// TIMG0 T0's interrupt part with the radio level's pend its handler raises.
pub type RadioAlarmPart =
    oer_soc_espressif_family_platform_interrupt_table::WithPend<Timg0AlarmInterrupt, RadioPend>;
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
    parts: SessionParts,
    work: RadioWork,
    reset: u32,
    alarm: RadioAlarmProgram,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram =
    oer_soc_espressif_esp32s31_platform_runtime::level_alarm::Timg0LevelAlarm<RadioAlarm>;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: RadioStart, future: SessionRun, output: RadioStart,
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
    here: oer_soc_espressif_family_platform_interrupt_table::Here<'_, RadioAlarm>,
) {
    if alarm.part.acknowledge().pending {
        alarm.pend.from_handler(&here);
    }
}
oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog(watchdog: ArmedRtcWatchdog) = feed_watchdog;
        host(host: Host) = host_task;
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
    mut handoff: oer_soc_espressif_family_platform_runtime::Handoff<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >,
) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    // The boot hart's proof, from the identity its hand-off minted.
    let on_hart = handoff.pre_admission().hart().on_hart();
    let (
        (
            reset_cause,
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
        _psram,
        mut adopted,
    ) = match oer_soc_espressif_family_platform_runtime::adoption::run::<
        oer_soc_espressif_esp32s31_platform_runtime::Esp32s31,
        _,
        _,
        _,
    >(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |hardware| {
            let reset_causes = oer_soc_espressif_esp32s31_platform_runtime::reset_causes::read(
                hardware.reset_cause,
            );
            crate::diagnostic::report_previous();
            (
                reset_causes.of(oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART),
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
    let Some(interrupts) = Interrupts::take() else {
        fail(name!("interrupts"; 32));
    };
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
        adopted.router(),
        interrupts.app_alarm,
        timer.alarm1,
    )
    .unwrap_or_else(|failure| failure.reset());
    // No other executor binds an alarm: the readiness is not asked again.
    let _ = timer_ready;
    // No Wi-Fi interrupt consumer is installed: the session polls. No line
    // routes the MAC source, which is the authority of its enables; its
    // stale RAW is acknowledged once, and nothing reads the bank after.
    let oer_soc_espressif_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_enable: mut mac_masked,
        mut mac_events,
        power: mut power_irq,
    } = runtime_wifi_interrupts;
    mac_masked.mask_all_mac_interrupts();
    power_irq.mask_all_power_interrupts();
    let stale = mac_events.mac_interrupt_raw();
    mac_events.acknowledge_mac_interrupt_raw(stale);
    let Ok(mac_silent) = adopted
        .router()
        .silent::<oer_soc_espressif_esp32s31_hal::system::owner::MacInterruptEventRegisters>(
    ) else {
        fail(name!("wifi-silent"; 32));
    };
    let mac_irq = mac_masked.with_events(&mac_silent);
    let software = runtime_software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            adopted.router(),
            interrupts.radio,
        );
    let pend_lines = runtime_pend_lines;
    let Ok(alarm_bound) = adopted.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: runtime_timg0.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    ) else {
        fail(name!("radio-alarm"; 32));
    };
    let alarm = RadioAlarmProgram::new(runtime_timg0.program, alarm_bound);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let notifies = (
        RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>())),
        RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>())),
    );
    let mut rng = oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(
        runtime_entropy,
        runtime_cycles,
    );
    let (seed, boot) = match (rng.random(), rng.random(), rng.random()) {
        (Ok(seed), Ok(high), Ok(low)) => (seed, (u64::from(high) << 32) | u64::from(low)),
        _ => fail(name!("entropy"; 32)),
    };
    let parts = SessionParts {
        radio: runtime_radio,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
        cycles: runtime_cycles,
    };
    let (console, pads) = match usb::open(adopted.router(), interrupts.console_usb) {
        Ok(value) => value,
        Err(error) => fail(error.reason()),
    };
    // The pads stay held by `main`, which never returns, so that nothing
    // switches them off: `pads` lives to the end of `main`.
    // The owner's cold snapshot, read before the radio's parts go to the
    // radio level's task.
    let observing = Observing {
        cold: {
            let observed = parts.radio.observe_power();
            let platform = parts.radio.observe_platform_clocks(&observed.1);
            let agc_disable = pair::agc_disable(&parts.radio, &observed.1);
            pair::cold(
                reset_cause.code().get(),
                observed,
                parts.radio.observe_sensor_power_word(),
                agc_disable,
                platform,
                pads.received(),
                pair::debugger_attached(),
            )
        },
    };
    let Some(handover) = RADIO.try_init(crate::radio::handover(notifies.0, notifies.1)) else {
        fail(name!("radio-handover"; 32));
    };
    let (commands, work) = handover.split();
    // The acceptance point: the radio level's task started, its line
    // enabled; its first entry comes once interrupts are enabled.
    radio_line.start(
        resting,
        RadioStart {
            parts,
            work,
            reset: reset_cause.code().get(),
            alarm,
        },
        &on_hart,
    );
    let Some(writer) = WRITER.try_take() else {
        fail(name!("writer"; 32));
    };
    // The probe reads no previous boot's panic or exception record: its
    // diagnostic hook keeps its own (`diagnostic::report_previous`).
    let host = Host {
        console,
        boot,
        records: oer_hil_agent::Records {
            reset_cause,
            previous_panic: None,
            previous_exception: None,
        },
        writer,
        observing,
        owner: Owner {
            commands,
            radio: radio_line,
            pend,
            hart: on_hart,
        },
    };
    let (mut router, hart) = match adopted.enable_interrupts() {
        Ok(value) => value,
        Err(error) => fail(error.name()),
    };
    match Executor::<Esp32s31, 0>::new(software.line0)
        .run(
            &hart,
            &mut router,
            interrupts.wake,
            software.irq0,
            (),
            (),
            move |spawner| {
                if AppTasks::watchdog(spawner, runtime_watchdogs.rtc).is_err()
                    || AppTasks::host(spawner, host).is_err()
                {
                    fail(name!("task"; 32));
                }
            },
        )
        .unwrap_or_else(|failure| failure.reset()) {}
}

fn fail<const B: usize>(reason: Name<B>) -> ! {
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >(reason.as_str(), || {
        let _ = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(watchdog: ArmedRtcWatchdog) {
    match feed_every(watchdog, &EmbassyClock, RTC_WATCHDOG_FEED_PERIOD).await {}
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The sender: the base module and the sender's requests.
    KEYS = [SenderRequest]
}

/// What the sender announces in its Hello.
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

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
    Streamed(service::Streamed),
    QueueBank(service::QueueBank),
    QueueRan(service::QueueRan),
}

impl From<service::QueueBank> for Answer {
    fn from(answer: service::QueueBank) -> Self {
        Self::QueueBank(answer)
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
            Self::KeyedSent(answer) => frame.write(answer),
            Self::Streamed(answer) => frame.write(answer),
            Self::QueueBank(answer) => frame.write(answer),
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
    /// The radio level's line, in the owner's place for the image's life.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_riscv::OnHart<0>,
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
        // owner, so the command's place is free.
        owner.commands.hand(self).map_err(|_| Unanswered)?;
        match owner.commands.answered().await {
            oer_portable_memory::Answered::Given(Outcome::Answer(answer)) => {
                Ok((answer, After::Nothing))
            }
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            oer_portable_memory::Answered::Given(Outcome::Ending) => {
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
            // The radio level's task dropped its permit.
            oer_portable_memory::Answered::Unanswered => Err(Unanswered),
        }
    }
}

/// What the radio's owner gives at once: its cold snapshot, read at the
/// composition before the radio's parts went to the radio level's task.
pub(crate) struct Observing {
    cold: pair::Readings,
}

impl service::SenderObserver for Observing {
    fn snapshot_cold(&mut self, request: service::SnapshotCold) -> service::SnapshotPage {
        pair::page(&self.cold, request.page)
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
    pub(crate) records: oer_hil_agent::Records,
    pub(crate) writer: &'static mut oer_hil_agent::Writer,
    pub(crate) observing: Observing,
    pub(crate) owner: Owner,
}

/// How the sender's serving ends: the console's transport broke.
enum Ended {
    Console,
}

/// The application level's task: the HIL console, which hands each request
/// to the radio level's worker through the mailbox and writes the worker's
/// answers. Its own worker never ends: the sender's work is the radio
/// level's.
async fn host_task(host: Host) {
    let Host {
        console,
        boot,
        records,
        writer,
        mut observing,
        mut owner,
    } = host;
    match oer_hil_agent::serve::<_, SenderRequest, _, _, _>(
        console,
        boot,
        records,
        IMAGE,
        oer_hil_agent::Mount {
            writer,
            observer: &mut observing,
            commander: &mut owner,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}

mod amsdu;
#[cfg(feature = "ccmp")]
mod ccmp;
mod installed;
mod queues;
mod rates;
mod stream;
mod transmit;

type SessionRun = impl core::future::Future<Output = RadioStart>;

/// The radio level's one task: the worker that drives the radio, each step
/// as the host asks for it, under its timer's driver, its polls counted.
/// Ended before its bring-up by a restart, it gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future(
    start: RadioStart,
    _own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun {
    async move {
        let RadioStart {
            parts,
            work,
            reset,
            mut alarm,
        } = start;
        let timer = TaskTimer::new(EmbassyClock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let worked = {
            // The transmit side's installation is the worker's life: its
            // brand names the rates and the gate of this run alone.
            let body = core::pin::pin!(oer_protocols_radio_port::branded(async |mint, _grant| {
                let installed = installed::Installed::new(mint);
                core::pin::pin!(worker(parts, work, reset, &timer, installed)).await
            }));
            let mut driven = core::pin::pin!(
                oer_soc_espressif_family_platform_executor::level::drive(&timer, &mut alarm, body,)
            );
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        match worked {
            Ok((parts, work)) => RadioStart {
                parts,
                work,
                reset,
                alarm,
            },
            Err(Ended::Console) => fail(name!("console"; 32)),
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
/// lie here, once, not in a slot of each arm of the caller's `match`
/// (tasks/676).
#[inline(never)]
fn answer<'e, B: Into<Answer>>(done: Reply<'e>, body: impl FnOnce() -> B) -> &'e mut RadioWork {
    done.answer(Outcome::Answer(body().into()))
}

/// Answer `request` with its endpoint's refusal. The registration's waits
/// are never refused: `book` answers them.
fn refuse<'e>(
    identity: Reply<'e>,
    request: SenderCommand,
    refusal: Refusal,
    book: &crate::radio::WaitBook,
) -> &'e mut RadioWork {
    match request {
        SenderCommand::RegistrationWaits(_) => answer(identity, || book.registration()),
        SenderCommand::PhySearches(_) => answer(identity, || service::Searches::Refused(refusal)),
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
        SenderCommand::Keyed(_) => answer(identity, || service::KeyedSent::Refused(refusal)),
        SenderCommand::Stream(_) => answer(identity, || {
            service::Streamed::of(service::StreamEnded::Refused(refusal))
        }),
        SenderCommand::QueueWords(_) => answer(identity, || service::QueueBank::Refused(refusal)),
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
    reason = "every step is refused until the next boot; the task's type is `Result<Infallible, Ended>`"
)]
async fn down(
    mut inbox: &mut RadioWork,
    book: &crate::radio::WaitBook,
) -> Result<core::convert::Infallible, Ended> {
    loop {
        let (request, identity) = inbox.next().await;
        inbox = refuse(identity, request, Refusal::Down, book);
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
/// A restart asked before the bring-up ends it, the session's parts and the
/// hand-over's end given back.
async fn worker(
    parts: SessionParts,
    mut inbox: RadioWork,
    reset: u32,
    waits: &TaskTimer,
    installed: installed::Installed<'_>,
) -> Result<(SessionParts, RadioWork), Ended> {
    let cycles = parts.cycles;
    let book = crate::radio::WaitBook::default();
    let bring = loop {
        let (request, id) = inbox.next().await;
        match request {
            SenderCommand::BringUp(_) => break id,
            // Before the bring-up: the end, answered before the task returns.
            SenderCommand::LevelRestart(_) => {
                id.answer(Outcome::Ending);
                return Ok((parts, inbox));
            }
            other => {
                refuse(id, other, Refusal::NotUp, &book);
            }
        }
    };
    let timer = RadioTimer::counted(waits, cycles, &book);
    let mut radio_memory = MaybeUninit::uninit();
    let mut phy_memory = MaybeUninit::uninit();
    let mut air = MaybeUninit::uninit();
    let installed::Installed { port, mut gate } = installed;
    let Placed {
        mut radio,
        mut right,
        mut bus,
        mut sensor,
        rest,
        mut power_irq,
    } = place(parts, &mut radio_memory);
    // The PHY's one place, in this frame: its take, before any request.
    let phy = crate::radio::Place::place(&mut phy_memory, &mut radio, &mut right, &mut bus, &timer);
    // The temperature sensor and the SAR's analog I2C powered before the
    // registration, as ESP-IDF's override powers them at the vendor's
    // `phy_tsens_read_init`, and lent powered to the PHY's operations for
    // the run; its drop, after RF's guard, switches it off.
    let powered = sensor.power_on_for_registration(|| {
        oer_soc_espressif_esp32s31_drivers_radio_phy::wait::short_settle(
            &timer,
            SAR_I2C_RESET_SETTLE,
        );
    });
    let crate::radio::Rest {
        wifi,
        mac_irq,
        identity,
    } = rest;
    // What can fail before Wi-Fi is on, and the memory of the whole life.
    let registered = async {
        let mut registered =
            register_observed(&timer, phy, &powered, &mut crate::radio::Unobserved).await?;
        let mut cold = Cold::of(&mut registered.phy, identity)?;
        let claims = Claims::claim(&mut cold.sources)?;
        Ok((registered, cold, claims))
    };
    let (
        Registered {
            mut phy,
            polls: register_polls,
            micros: register_micros,
        },
        cold,
        claims,
    ) = match registered.await {
        Ok(registered) => registered,
        Err((phase, index)) => {
            let inbox = answer(bring, || {
                service::BroughtUp::Failed(service::Failure { phase, index })
            });
            return down(inbox, &book).await.map(|never| match never {});
        }
    };
    let (wifi, walker) = WifiOff::from_partition(wifi);
    // Pinned where it is made: a life's future is never moved.
    let (_wifi, left) = apart!(wifi.on(&mut phy, async |on, mac| {
        apart!(serving(
            on,
            mac,
            Serving {
                bring,
                timer: &timer,
                book: &book,
                powered: &powered,
                identity,
                cold,
                claims,
                mac_irq,
                power_irq: &mut power_irq,
                walker,
                air: &mut air,
                port,
                gate: &mut gate,
                cycles,
                reset,
                register_polls,
                register_micros,
            },
        ))
    }));
    // Wi-Fi is off; the PHY goes down, then the sensor.
    drop(phy);
    drop(powered);
    let inbox = match left {
        Left::Failed(bring, (phase, index)) => answer(bring, || {
            service::BroughtUp::Failed(service::Failure { phase, index })
        }),
        Left::Stopped(id, micros) => answer(id, || service::Stopped::Stopped {
            micros,
            keeper: None,
        }),
    };
    down(inbox, &book).await.map(|never| match never {})
}

/// How the sender's life under Wi-Fi ended, its answer owed.
enum Left<'e> {
    /// The bring-up failed at its step, the MAC at rest.
    Failed(Reply<'e>, Failure),
    /// Stopped as asked, in so many microseconds.
    Stopped(Reply<'e>, u32),
}

/// What the sender's life under Wi-Fi works with.
struct Serving<'e, 'a, 't, 'p, 'id> {
    /// The bring-up, answered once the MAC runs.
    bring: Reply<'e>,
    timer: &'a RadioTimer<'t>,
    book: &'a crate::radio::WaitBook,
    powered: &'a PoweredTemperature<'a>,
    identity: Identity,
    cold: Cold,
    claims: Claims,
    mac_irq: MacInterruptEnable,
    power_irq: &'a mut MacPowerInterruptRegisters,
    walker: WifiRxDmaRegisters,
    air: &'p mut MaybeUninit<transmit::Air<'id>>,
    port: installed::ProbeRadio<'id>,
    gate: &'a mut oer_protocols_ieee80211_contracts_port::TransmitGate<'id>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    reset: u32,
    register_polls: u32,
    register_micros: u32,
}

/// The memory the sender's life takes, claimed before Wi-Fi is on, so that
/// nothing after the MAC's start can fail.
struct Claims {
    table: RxTable<RING>,
    arena: Arena<SenderRx, BYTES>,
    ring: [Handle<SenderRx>; RING],
    place: &'static mut MaybeUninit<RxRing<SenderRx, BYTES, RING, WifiRxDmaRegisters>>,
    transmit: transmit::Claimed,
    msdu: &'static mut stream::Msdu,
    frames: queues::Frames,
}

impl Claims {
    fn claim(sources: &mut crate::radio::Sources) -> Result<Self, Failure> {
        let table = RX_TABLE.take().ok_or((phase::RING, 0))?;
        let table = RxTable::place::<ChipDma>(table).map_err(|_| (phase::RING, 1))?;
        let (arena, mut fresh) = Arena::<SenderRx, BYTES>::claim().ok_or((phase::RING, 2))?;
        let ring: [Handle<SenderRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let place = RING_PLACE
            .try_init(MaybeUninit::uninit())
            .ok_or((phase::RING, 5))?;
        Ok(Self {
            table,
            arena,
            ring,
            place,
            transmit: transmit::claim(sources)?,
            msdu: stream::msdu()?,
            frames: queues::Frames::claim()?,
        })
    }
}

/// The sender's life under Wi-Fi: the bring-up's rest, then each step the host
/// asks for, until its stop. Every way out gives the MAC back at rest: before
/// its start as it is, after it through the one stop.
async fn serving<'e>(
    on: &mut On<'_, '_, '_, '_>,
    mac: UnresetMac,
    with: Serving<'e, '_, '_, '_, '_>,
) -> (MacAtRest, Left<'e>) {
    let Serving {
        bring,
        timer,
        book,
        powered,
        identity,
        mut cold,
        claims,
        mut mac_irq,
        power_irq,
        mut walker,
        air,
        port,
        gate,
        cycles,
        reset,
        register_polls,
        register_micros,
    } = with;
    let (station, ap) = (identity.station, identity.ap);
    // The sender's frame number, one a frame it sends to the receiver or
    // broadcasts, so that each frame is told apart.
    let mut sequence: u16 = 0;
    let mut words = pair::PowerReadings::new();
    let mut unobserved = crate::radio::Unobserved;
    let tuned = apart!(tune_in(on, timer, powered, &mut unobserved, &mut words,));
    let TunedIn {
        channel_micros,
        temperature_dac,
    } = match tuned {
        Ok(tuned) => tuned,
        Err(failure) => return (mac.into(), Left::Failed(bring, failure)),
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
    // S4 to S10: the first reset, the cold preparation and the channel, the
    // core, the publication, the walker, the MAC's receive. The preparation's
    // channel is the bring-up's second; its time and DAC are not reported.
    let mac = on.first_reset(mac, crate::radio::WIDTH);
    let dac = crate::radio::FirstDac::default();
    let prepared = apart!(prepare(
        on,
        mac,
        &mut walker,
        &mut cold,
        timer,
        powered,
        &dac
    ));
    let prepared = match prepared {
        Ok((prepared, _channel_micros)) => prepared,
        Err((mac, failure)) => return (mac, Left::Failed(bring, failure)),
    };
    let parts = RxRingParts {
        table,
        walker,
        arena,
        ring,
    };
    mac_irq.mask_all_mac_interrupts();
    let (mut run, mut ring, enabled, queues) = begin::<_, BYTES, RING, SERVED>(
        prepared,
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Masked::take(power_irq),
        place,
        parts,
    );
    // No line routes the sender's MAC source: its mask is published
    // with the router's proof that none does.
    mac_irq.publish_mac_interrupt_mask(
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK,
    );
    let mut sender = transmit::begin(claimed, queues, port, air);
    let mut inbox = answer(bring, || service::BroughtUp::Up {
        station,
        ap,
        register_micros,
        register_polls,
        channel_micros,
        temperature_dac,
        record: crate::radio::phy_record_of(on.over().state().record()),
    });
    let mut up = pair::Readings::new();
    pair::up(&mut up, reset, on.over(), powered);
    // The receiver the host named, absent until its `target`.
    let mut receiver = None;
    // The last round's ends, written by the rounds where they are kept.
    let mut cases = heapless::Vec::new();
    // The last stream's answer, written by the stream where it is kept.
    let mut streamed = service::Streamed::of(service::StreamEnded::Sent);
    let mut steps = Steps::Open;
    loop {
        let (request, id) = inbox.next().await;
        match request {
            SenderCommand::SnapshotUp(request) => {
                let power = transmit::queue_power(run.access());
                inbox = answer(id, || pair::page_with(&up, &power, request.page));
            }
            SenderCommand::RegistrationWaits(_) => inbox = answer(id, || book.registration()),
            SenderCommand::PhySearches(_) => {
                inbox = answer(id, || crate::radio::searches_of(on.over().state().record()));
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
            SenderCommand::QueueWords(request) => {
                inbox = answer(id, || {
                    match oer_portable_bounded::Index::new(usize::from(request.queue)) {
                        Ok(queue) => {
                            let (bank, shared) = queues::words(queue);
                            service::QueueBank::Read { bank, shared }
                        }
                        Err(_) => service::QueueBank::Refused(Refusal::NoSuchQueue),
                    }
                })
            }
            SenderCommand::QueueRun(request) => {
                let lanes = match crate::lanes::lanes(&request) {
                    Ok(lanes) => lanes,
                    Err(refusal) => {
                        inbox = answer(id, || service::QueueRan::Refused(refusal));
                        continue;
                    }
                };
                let ran = apart!(frames.run(
                    run.access(),
                    timer,
                    &mut sender,
                    station,
                    (&request, lanes),
                ));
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
                    run.access(),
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
                    run.access(),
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
                                    run.access(),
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
                                    run.access(),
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
                        run.access(),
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
                // written into the task's place (tasks/676).
                let sent = apart!(amsdu::series(
                    amsdu::AmsduParts {
                        sender: &mut sender,
                        station,
                        peer,
                        rounds: request.rounds,
                    },
                    run.access(),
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
                                queue: transmit::queue_state(run.access()),
                            })
                        });
                        // The frame may still be the hardware's: no round
                        // runs again; the counters, the snapshots and the
                        // stop still answer.
                        steps = Steps::Failed;
                    }
                }
            }
            SenderCommand::Stop(_) => {
                let began = EmbassyClock.now();
                let bank = oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Masked::take(
                    &mut mac_irq,
                );
                let edge = ring.stop_walker(enabled);
                let mut stopped = stop_after_edge(on, run, &bank, ring, edge, cycles);
                sender.retire(stopped.mac.access(), timer, stopped.transmit);
                let micros = u32::try_from(
                    EmbassyClock
                        .now()
                        .saturating_duration_since(began)
                        .as_micros(),
                )
                .unwrap_or(u32::MAX);
                return (stopped.mac.into(), Left::Stopped(id, micros));
            }
        }
    }
}
