//! The image: a staged boot, the boot hart's thread executor with the console
//! and the HIL agent, the timer whose handler spends its share, and the
//! sampler above all levels.

use oer_hil_services_profile::sampler as profile;
use oer_hil_services_profile_shares as shares;
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_ports_settle::{SettleCounter as _, SettleLimit};
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_values_time::Duration;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::FromCpu0Irq;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    Timg0AlarmInterrupt, Timg0AlarmParts,
};
use oer_soc_espressif_esp32s31_hal::peripherals::timg1_alarm::Timg1AlarmInterrupt;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::Root;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_esp32s31_platform_runtime::sampler::{Storage, Timer0};
use oer_soc_espressif_family_platform_executor::Executor;

use crate::spins::Spins;
use crate::usb;

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; spins: 2; sampler: 6; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    spin: SpinToken = Timg0AlarmInterrupt => crate::spins::interrupt, line 43, context spins, hart 0, Hardware;
    sample: SampleToken = Timg1AlarmInterrupt => crate::image::sample, line 44, context sampler, hart 0, Hardware;
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
    }
}
/// The samples that wait for the host: 85 ms at one in 250 us.
const SAMPLES: usize = 341;

oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLER: Storage<SampleToken, SAMPLES, Timer0> = Storage::new(), in critical_data "sampler";
}

/// The sampler's handler.
fn sample(part: &mut Timg1AlarmInterrupt) {
    SAMPLER.interrupt(part);
}

oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(main, Port);

fn main(handoff: oer_soc_espressif_family_platform_runtime::Handoff<Port>) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    let (
        (spin, sampled, timer, software, watchdogs, reset_causes, cycles, entropy),
        _psram,
        mut adopted,
    ) = match oer_soc_espressif_family_platform_runtime::adoption::run::<Esp32s31, _, _, _>(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |hardware| {
            let reset_causes = oer_soc_espressif_esp32s31_platform_runtime::reset_causes::read(
                hardware.reset_cause,
            );
            (
                hardware.timg0_alarm,
                hardware.timg1_alarm,
                hardware.system_timer,
                hardware.software_interrupts,
                hardware.watchdogs,
                reset_causes,
                hardware.cycles,
                hardware.entropy,
            )
        },
    ) {
        Ok(adopted) => adopted.into_parts(),
        Err(error) => fail(error.name()),
    };
    let Some(interrupts) = Interrupts::take() else {
        fail(name!("interrupts"; 32));
    };
    let _timers = oer_soc_espressif_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_soc_espressif_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.router(),
        interrupts.alarm,
        timer.alarm0,
    )
    .unwrap_or_else(|failure| failure.reset());
    let Some(micro) = SettleLimit::new(Duration::from_micros(1)) else {
        fail(name!("settle-limit"; 32));
    };
    let Timg0AlarmParts { program, interrupt } = spin;
    let bound = adopted
        .router()
        .bind(interrupts.spin, interrupt)
        .unwrap_or_else(|error| {
            oer_soc_espressif_family_platform_runtime::interrupts::reset_binding::<Port, _>(error)
        });
    let spins = Spins::new(program, bound, cycles.cycles(micro));
    let Some(opened) = SAMPLER.init(sampled, adopted.router(), interrupts.sample) else {
        fail(name!("sampler"; 32));
    };
    let mut rng =
        oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(entropy, cycles);
    let boot = match (rng.random(), rng.random()) {
        (Ok(high), Ok(low)) => (u64::from(high) << 32) | u64::from(low),
        _ => fail(name!("entropy"; 32)),
    };
    let records = oer_hil_agent::Records {
        reset_cause: reset_causes.of(oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART),
        previous_panic: None,
        previous_exception: None,
    };
    let (console, pads) = match usb::open(adopted.router(), interrupts.console_usb) {
        Ok(value) => value,
        Err(error) => fail(error.reason()),
    };
    // The pads stay held by `main`, which never returns.
    let _pads = pads;
    let Some(writer) = WRITER.try_take() else {
        fail(name!("writer"; 32));
    };
    let host = Host {
        console,
        boot,
        records,
        writer,
        spins,
        sampler: opened,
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
            move |spawner| {
                if AppTasks::watchdog(spawner, watchdogs.rtc).is_err()
                    || AppTasks::host(spawner, host).is_err()
                {
                    fail(name!("task"; 32));
                }
            },
        )
        .unwrap_or_else(|failure| failure.reset()) {}
}

pub(crate) fn fail<const B: usize>(reason: Name<B>) -> ! {
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<Port>(reason.as_str(), || {
        let _note = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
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

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module, the spins' request and the sampler's.
    KEYS = [profile::Request, shares::Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// The image's requests: the profile's, answered at once, and the spins'.
type Requests = oer_protocols_hil_agent::base::Either<profile::Request, shares::Request>;

/// What the console answers at once of the spins: nothing.
struct Observing;

impl shares::Observer for Observing {}

/// What commands of the profile: nothing.
struct NoCommand;

impl profile::Commander for NoCommand {}

impl shares::Commander for Spins {
    async fn spin(&mut self, request: shares::Spin) -> shares::Spun {
        Self::spin(self, request).await
    }
}

/// What the host's link takes at boot.
struct Host {
    console: usb::Console,
    boot: u64,
    records: oer_hil_agent::Records,
    writer: &'static mut oer_hil_agent::Writer,
    spins: Spins,
    sampler:
        oer_soc_espressif_esp32s31_platform_runtime::sampler::Opened<SampleToken, Timer0, SAMPLES>,
}

/// How the console's serving ends: its transport broke.
enum Ended {
    Console,
}

/// The application level's task: the HIL console, which runs each command.
async fn host_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Host>) {
    // Taken apart into the places the console serves from: the two values the
    // module's requests are answered by live as long as it does.
    let host = start.take();
    let mut observing = (oer_hil_agent::profile::served(host.sampler), Observing);
    let mut commanding = (NoCommand, host.spins);
    match oer_hil_agent::serve::<_, Requests, _, _, _>(
        host.console,
        host.boot,
        host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut observing,
            commander: &mut commanding,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}
