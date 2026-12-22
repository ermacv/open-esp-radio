//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1, which runs every case. The boot
//! hart's owner posts a case into the request slot and waits for hart 1's
//! answer by its executor's timer; hart 1 serves the slot in a loop, with
//! `mstatus.MIE` clear but inside the control case.

use oer_hil_services_hart_extensions::{self as service, Case, Ran, Record, Refusal, Request};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_memory_hand_over::{InPlaceClient, InPlaceServer, RequestSlot};
use oer_portable_ports_clock::Timer as _;
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_values_time::Duration;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::{
    FromCpu0Irq, FromCpu1, FromCpu1Irq,
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::cores::Cores;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::Root;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_family_platform_executor::Executor;
use oer_soc_espressif_family_platform_runtime::SecondaryHandoff;

use crate::usb;

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    /// The line the masked cases raise, on hart 1. It is raised only while
    /// `MIE` is clear and the probe's vectors stand, and lowered before
    /// `MIE` returns; hart 1 enables no interrupt outside a case: this
    /// handler is never entered.
    pended: PendedToken = FromCpu1Irq => pended, line 40, context app, hart 1, Hardware;
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
    }
}
oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(main, Port);
oer_soc_espressif_family_platform_runtime::secondary_entry!(1, HART1: Port, Hart1Parts => hart1_main);

/// The bound of hart 1's answer: 100 waits of 1 ms, far above a case's
/// microseconds.
const ANSWER_WAITS: u32 = 100;

/// One case between the harts: asked by the boot hart, answered in place
/// by hart 1.
#[derive(Clone, Copy)]
enum Exchange {
    Asked(Case),
    Answered(Record),
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The boot hart's cases to hart 1 and their records.
    static SLOT: RequestSlot<Exchange> = RequestSlot::new_in_place(), in critical_data "hart_exchange";
}

/// What hart 1 takes at its launch: the line the masked cases raise, its
/// interrupt part and table token, and the server of the boot hart's cases.
struct Hart1Parts {
    line: FromCpu1,
    irq: FromCpu1Irq,
    token: PendedToken,
    server: InPlaceServer<Exchange>,
}

fn main(handoff: oer_soc_espressif_family_platform_runtime::Handoff<Port>) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    let ((timer, software, watchdogs, reset_causes, hart1, cycles, entropy), _psram, mut adopted) =
        match oer_soc_espressif_family_platform_runtime::adoption::run::<Esp32s31, _, _, _>(
            handoff,
            root.into_runtime(),
            InterruptTable,
            board::BootstrapPsram,
            |hardware| {
                let reset_causes = oer_soc_espressif_esp32s31_platform_runtime::reset_causes::read(
                    hardware.reset_cause,
                );
                (
                    hardware.system_timer,
                    hardware.software_interrupts,
                    hardware.watchdogs,
                    reset_causes,
                    hardware.hart1,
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
    let timers = oer_soc_espressif_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_soc_espressif_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.router(),
        interrupts.alarm,
        timer.alarm0,
    )
    .unwrap_or_else(|failure| failure.reset());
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
    let Some((client, server)) = SLOT.claim_in_place() else {
        fail(name!("slot"; 32));
    };
    let Ok(Some(mut cores)) = Cores::take() else {
        fail(name!("cores"; 32));
    };
    let _hart1 = oer_soc_espressif_esp32s31_platform_runtime::secondary::launch_hart1(
        &mut cores,
        hart1,
        reset_causes,
        &timers,
        &HART1,
        Hart1Parts {
            line: software.line1,
            irq: software.irq1,
            token: interrupts.pended,
            server,
        },
    )
    .unwrap_or_else(|failure| failure.reset());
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
        owner: Owner { client },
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

fn fail<const B: usize>(reason: Name<B>) -> ! {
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

// ---------------------------------------------------------------- hart 1

/// Hart 1: bind the line the masked cases raise and serve the boot hart's
/// cases for good. It never enables its interrupts (`mstatus.MIE`): only
/// the control case sets `MIE`, for two instructions under the probe's
/// vectors. Adoption set its CLIC threshold to admit every level.
fn hart1_main(handoff: SecondaryHandoff<Port, 1>, parts: Hart1Parts) -> ! {
    let Hart1Parts {
        line,
        irq,
        token,
        mut server,
    } = parts;
    let mut adopted = match handoff.adopt(InterruptTable) {
        Ok(adopted) => adopted,
        Err(error) => fail(error.name()),
    };
    let _pended = adopted.router().bind(token, irq).unwrap_or_else(|error| {
        oer_soc_espressif_family_platform_runtime::interrupts::reset_binding::<Port, _>(error)
    });
    let pend = Pend(line);
    loop {
        let _served = server.service(|exchange| {
            if let Exchange::Asked(case) = *exchange {
                *exchange = Exchange::Answered(crate::cases::run(case, &pend));
            }
        });
    }
}

/// The handler of the line the masked cases raise: never entered (see the
/// table).
fn pended(_part: &mut FromCpu1Irq) {}

/// The raised line, as the cases see it.
struct Pend(FromCpu1);

impl crate::cases::Line for Pend {
    fn raise(&self) {
        self.0.raise();
    }

    fn raised(&self) -> bool {
        self.0.raised()
    }

    fn lower(&self) {
        self.0.lower();
    }
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the hart extensions' requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The boot hart's side of the cases: the client of hart 1's slot.
struct Owner {
    client: InPlaceClient<Exchange>,
}

impl service::Commander for Owner {
    async fn run_case(&mut self, request: service::RunCase) -> Ran {
        // An earlier case still held by hart 1 keeps the slot: hart 1 is
        // held in it.
        if self.client.post(Exchange::Asked(request.case)).is_err() {
            return Ran::Refused(Refusal::Unanswered);
        }
        for _ in 0..ANSWER_WAITS {
            match self
                .client
                .try_take_if(|_| Ok::<(), core::convert::Infallible>(()))
            {
                Some(Ok(Exchange::Answered(record))) => return Ran::Done(record),
                // Hart 1 answers every case it takes: an exchange taken
                // unanswered is no record.
                Some(Ok(Exchange::Asked(_))) => return Ran::Refused(Refusal::Unanswered),
                Some(Err(never)) => match never {},
                None => {}
            }
            if EmbassyClock
                .wait_for(Duration::from_millis(1))
                .await
                .is_err()
            {
                break;
            }
        }
        Ran::Refused(Refusal::Unanswered)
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

/// The application level's task: the HIL console, which runs each case on
/// hart 1 through the owner.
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
