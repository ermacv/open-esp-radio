//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent. Every calculation runs in the console's
//! command on the boot hart's thread context.

use oer_hil_services_ecc_facts::{self as service, Request};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_ports_settle::{SettleCounter as _, SettleLimit};
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_values_time::Duration;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::aes::AesInterrupt;
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{Done, EccPlacement};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::FromCpu0Irq;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::Root;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_family_platform_executor::Executor;

use crate::bench::{Bench, Crypto};
use crate::usb;

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    ecc: EccDone = Done<'static, EccPlacement> => crate::bench::interrupt, line 43, context app, hart 0, Hardware;
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
    }
}
oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(main, Port);

fn main(handoff: oer_soc_espressif_family_platform_runtime::Handoff<Port>) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    let (
        (
            aes,
            ecc,
            crypto_clocks,
            reference_240,
            timer,
            software,
            watchdogs,
            reset_causes,
            cycles,
            entropy,
        ),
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
                hardware.aes,
                hardware.ecc,
                hardware.crypto_clocks,
                hardware.reference_240,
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
    // No entry of the table binds the AES interrupt: its blocks are polled.
    let Ok(silent) = adopted.router().silent::<AesInterrupt>() else {
        fail(name!("aes-silent"; 32));
    };
    let Some((bench, done)) = Bench::new(
        Crypto {
            ecc,
            aes: aes.into_polled(silent),
            clocks: crypto_clocks,
            reference: reference_240,
        },
        cycles,
        cycles.cycles(micro),
    ) else {
        fail(name!("status"; 32));
    };
    let _bound = adopted
        .router()
        .bind(interrupts.ecc, done)
        .unwrap_or_else(|error| {
            oer_soc_espressif_family_platform_runtime::interrupts::reset_binding::<Port, _>(error)
        });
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
        owner: Owner(bench),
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
    /// The probe: the base module and the ECC facts' requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The accelerators' owner on the boot hart.
struct Owner(Bench);

impl service::Commander for Owner {
    async fn find(&mut self, _request: service::Find) -> service::Found {
        self.0.found()
    }

    async fn calculate(&mut self, request: service::Calculate) -> service::Calculated {
        self.0.calculate(&request)
    }

    fn operate(&mut self, request: service::Operate) -> impl Future<Output = service::Operated> {
        // The request lies in the future once: an `async fn` holds its
        // argument twice.
        let bench = &mut self.0;
        async move { bench.operate(&request).await }
    }

    async fn chain(&mut self, request: service::Chain) -> service::Chained {
        self.0.chain(&request)
    }

    async fn compute(&mut self, request: service::Compute) -> service::Computed {
        oer_portable_machine_riscv::interrupt_free(|| {
            crate::software::compute(&request, || self.0.sample())
        })
    }

    async fn encrypt(&mut self, request: service::Encrypt) -> service::Encrypted {
        self.0.encrypt(&request)
    }
}

/// What the host's link takes at boot.
struct Host {
    console: usb::Console,
    boot: u64,
    records: oer_hil_agent::Records,
    writer: &'static mut oer_hil_agent::Writer,
    owner: Owner,
}

/// How the console's serving ends: its transport broke.
enum Ended {
    Console,
}

/// The application level's task: the HIL console, which runs each command
/// on the accelerators' owner.
async fn host_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Host>) {
    // Kept whole where it lies between the waits: taken apart here, it would
    // cross this poll's frame.
    let mut host = start.take();
    let mut observing = Observing;
    match oer_hil_agent::serve::<_, Request, _, _, _>(
        host.console,
        host.boot,
        host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut observing,
            commander: &mut host.owner,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}
