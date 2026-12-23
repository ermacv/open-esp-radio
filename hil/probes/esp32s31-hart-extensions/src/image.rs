//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1, which runs every case. The boot
//! hart's owner posts a case into the request slot and waits for hart 1's
//! answer by its executor's timer; hart 1 serves the slot in a loop, with
//! `mstatus.MIE` clear but inside the control case.

use core::{convert::Infallible, pin::pin};

use oer_hil_services_hart_extensions::{self as service, Case, Ran, Record, Refusal, Request};
use oer_portable_memory_hand_over::{InPlaceClient, InPlaceServer, RequestSlot};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_records_diagnostics::name;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31, reset_causes,
    secondary::launch_hart1,
    start::{self, Chip, Hart0Tasks, StartFault, Timer},
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::{
    FromCpu0Irq, FromCpu1, FromCpu1Irq,
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::{BOOT_HART, Port};
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_family_platform_executor::Root;
use oer_soc_espressif_family_platform_runtime::SecondaryHandoff;

use crate::usb;

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    /// The line the masked cases raise, on hart 1. It is raised only while
    /// `MIE` is clear and the probe's vectors stand, and lowered before
    /// `MIE` returns; hart 1 enables no interrupt outside a case: this
    /// handler is never entered.
    pended: PendedToken = FromCpu1Irq => pended, line 40, context app, hart 1, Hardware;
}

oer_soc_espressif_esp32s31_composition::entry!(main);
oer_soc_espressif_family_platform_runtime::secondary_entry!(1, HART1: Port, Hart1Parts => hart1_main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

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
    static SLOT: Place<SlotRight, RequestSlot<Exchange>> = Place::new(RequestSlot::new_in_place()), in critical_data "hart_exchange";
}

/// The right that opens the slot: the one after the console's.
type SlotRight = Next<start::First>;

/// What hart 1 takes at its launch: the line the masked cases raise, its
/// interrupt part and table token, and the server of the boot hart's cases.
struct Hart1Parts {
    line: FromCpu1,
    irq: FromCpu1Irq,
    token: PendedToken,
    server: InPlaceServer<Exchange>,
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let previous = chip.previous();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable, board::BootstrapPsram)?;
    let causes = reset_causes::read(chip.reset_cause);
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm0)?;
    let boot = start::identity(chip.entropy, chip.cycles)?;
    // The pads stay held by this frame, which lives as long as the program.
    let (console, _pads) =
        usb::open(hart.router(), irq.console_usb).map_err(|error| error.reason())?;
    let (writer, rights) = chip.rights.next();
    let (slot, _rights) = rights.next();
    let (client, server) = SLOT.take(slot).split();
    let mut cores = chip.cores;
    let lines = chip.software_interrupts;
    let _hart1 = launch_hart1(
        &mut cores,
        chip.hart1,
        causes,
        &time,
        &HART1,
        Hart1Parts {
            line: lines.line1,
            irq: lines.irq1,
            token: irq.pended,
            server,
        },
    )?;
    let mut host = Host {
        console,
        boot,
        records: oer_hil_agent::Records {
            reset_cause: causes.of(BOOT_HART),
            previous_panic: previous.panic,
            previous_exception: previous.exception,
        },
        writer: WRITER.take(writer),
        observing: Observing,
        commanding: Owner {
            client,
            timer: time.timer(),
        },
    };
    let host = pin!(serve(&mut host));
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        irq.wake,
        lines.irq0,
        Root::new(host),
    )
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
    let mut adopted = handoff.adopt(InterruptTable);
    let _pended = adopted.router().bind(token, irq);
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
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The boot hart's side of the cases: the client of hart 1's slot.
struct Owner<'t> {
    client: InPlaceClient<Exchange>,
    timer: Timer<'t>,
}

impl service::Commander for Owner<'_> {
    async fn run_case(&mut self, request: service::RunCase) -> Ran {
        // The answer of an earlier case, which came after its wait ended.
        let _late = self.client.try_take_if(|_| Ok::<(), Infallible>(()));
        // A case hart 1 still holds keeps the slot: hart 1 is held in it.
        if self.client.post(Exchange::Asked(request.case)).is_err() {
            return Ran::Refused(Refusal::Unanswered);
        }
        for _ in 0..ANSWER_WAITS {
            match self.client.try_take_if(|_| Ok::<(), Infallible>(())) {
                Some(Ok(Exchange::Answered(record))) => return Ran::Done(record),
                // Hart 1 answers every case it takes: an exchange taken
                // unanswered is no record.
                Some(Ok(Exchange::Asked(_))) => return Ran::Refused(Refusal::Unanswered),
                Some(Err(never)) => match never {},
                None => {}
            }
            let next = self.timer.now().saturating_add(Duration::from_millis(1));
            self.timer.wait_until(next).await;
        }
        Ran::Refused(Refusal::Unanswered)
    }
}

/// What the host's link takes at boot.
struct Host<'t> {
    console: usb::Console,
    boot: u64,
    records: oer_hil_agent::Records,
    writer: &'static mut oer_hil_agent::Writer,
    observing: Observing,
    commanding: Owner<'t>,
}

/// The application level's task: the HIL console, which runs each case on
/// hart 1 through the owner.
async fn serve(host: &mut Host<'_>) {
    let Err(Broken) = oer_hil_agent::serve::<_, Request, _, _, _>(
        &mut host.console,
        host.boot,
        &host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
        },
        Broken,
    )
    .await;
    // Without its console the probe serves nobody: the next boot says why.
    StartFault::from(name!("console"; 32)).record_and_reset()
}

/// The console's transport broke its contract.
struct Broken;
