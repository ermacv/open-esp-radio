//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1, which runs every case. The boot
//! hart's owner asks hart 1 a case and waits for its record by its executor's
//! timer; hart 1 looks for a case in a loop, with `mstatus.MIE` clear but
//! inside the control case.

use core::{convert::Infallible, pin::pin};

use oer_hil_services_hart_extensions::{self as service, Case, Ran, Record, Refusal, Request};
use oer_portable_memory_hand_over::{
    WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
    exchange::{Answering, Asked, Asking, Exchange},
};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    secondary::launch_hart1,
    start::{self, Chip, Hart0Tasks, Last, StartFault, Timer},
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::{
    FromCpu0Irq, FromCpu1, FromCpu1Irq,
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::Root;
use oer_soc_espressif_family_platform_runtime::SecondaryHandoff;

use crate::usb;

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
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

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The boot hart's cases to hart 1 and their records.
    static CASES: Place<Next<start::First>, Exchange<Case, Record>> = Place::new(Exchange::new()), in critical_data "hart_exchange";
}

/// The host's cases, on their way to the future that asks hart 1, and what became of
/// them on their way back: all of it on the boot hart.
static ORDERS: Place<Next<Next<start::First>>, WakingSpscQueue<Case, 1>> =
    Place::new(WakingSpscQueue::new());
static ENDS: Place<Next<Next<Next<start::First>>>, WakingSpscQueue<Ran, 1>> =
    Place::new(WakingSpscQueue::new());

/// What hart 1 takes at its launch: the line the masked cases raise, its
/// interrupt part and table token, and the end that answers the boot hart's cases.
struct Hart1Parts {
    line: FromCpu1,
    irq: FromCpu1Irq,
    token: PendedToken,
    cases: Answering<'static, Case, Record>,
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        pended,
        wake,
    } = irq;
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm0)?;
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    // The pads stay held by this frame, which lives as long as the program.
    let (console, _pads) =
        usb::open(&hart.on_hart(), hart.router(), console_usb).map_err(|error| error.reason())?;
    let (writer, rights) = chip.rights.next();
    let (cases, rights) = rights.next();
    let (orders, rights) = rights.next();
    let (ends, _rights) = rights.next();
    let (asking, cases) = CASES.take(cases).split();
    let (order, ordered) = ORDERS.take(orders).split();
    let (ran, end) = ENDS.take(ends).split();
    let mut cores = chip.cores;
    let lines = chip.software_interrupts;
    let _hart1 = launch_hart1(
        &mut cores,
        chip.hart1,
        last.causes,
        &time,
        &HART1,
        Hart1Parts {
            line: lines.line1,
            irq: lines.irq1,
            token: pended,
            cases,
        },
    )?;
    let mut host = Host {
        console,
        boot,
        last,
        writer: WRITER.take(writer),
        observing: Observing,
        commanding: Ordering { order, end },
    };
    let host = pin!(serve(&mut host));
    let owner = Owner {
        ordered,
        ran,
        timer: time.timer(),
    };
    let owner = pin!(async { owner.run(asking).await });
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), Root::new(owner)),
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
        mut cases,
    } = parts;
    let adopted = handoff.adopt(InterruptTable);
    let (hart, router) = adopted.parts();
    router.bind(token, irq).open_for_good(&hart.on_hart());
    let pend = Pend(line);
    loop {
        if let Some((case, reply)) = cases.try_next() {
            reply.answer(crate::cases::run(case, &pend));
        }
    }
}

/// The handler of the line the masked cases raise: never entered (see the
/// table).
fn pended(_part: &mut FromCpu1Irq) -> Leaves {
    Leaves::Over
}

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

/// The host's end of its cases.
struct Ordering {
    order: WakingSpscSender<'static, Case, 1>,
    end: WakingSpscReceiver<'static, Ran, 1>,
}

impl service::Commander for Ordering {
    async fn run_case(&mut self, request: service::RunCase) -> Ran {
        self.order.ready().await.send(request.case);
        loop {
            if let Some(ran) = self.end.try_receive() {
                return ran;
            }
            self.end.ready().await;
        }
    }
}

/// The boot hart's side of the cases: it asks hart 1 what the host orders.
struct Owner<'t> {
    ordered: WakingSpscReceiver<'static, Case, 1>,
    ran: WakingSpscSender<'static, Ran, 1>,
    timer: Timer<'t>,
}

impl Owner<'_> {
    async fn run(mut self, mut asking: Asking<'static, Case, Record>) -> ! {
        loop {
            self.ordered.ready().await;
            let Some(case) = self.ordered.try_receive() else {
                continue;
            };
            asking = match self.answered(asking.ask(case)).await {
                Ok((record, asking)) => {
                    self.ran.ready().await.send(Ran::Done(record));
                    asking
                }
                Err(held) => {
                    self.refuse().await;
                    self.held(held).await
                }
            };
        }
    }

    /// Hart 1's record, or its case still in work after the bound.
    async fn answered(
        &self,
        mut asked: Asked<'static, Case, Record>,
    ) -> Result<(Record, Asking<'static, Case, Record>), Asked<'static, Case, Record>> {
        for _ in 0..ANSWER_WAITS {
            asked = match asked.try_answered() {
                Ok(given) => return Ok(given),
                Err(asked) => asked,
            };
            let next = self.timer.now().saturating_add(Duration::from_millis(1));
            self.timer.wait_until(next).await;
        }
        asked.try_answered()
    }

    /// Refuse every case while hart 1 is held in `asked`. The record that comes late is
    /// let go, and the case that waits is run.
    async fn held(
        &mut self,
        mut asked: Asked<'static, Case, Record>,
    ) -> Asking<'static, Case, Record> {
        loop {
            self.ordered.ready().await;
            asked = match asked.try_answered() {
                Ok((_late, asking)) => return asking,
                Err(asked) => asked,
            };
            if self.ordered.try_receive().is_some() {
                self.refuse().await;
            }
        }
    }

    async fn refuse(&mut self) {
        self.ran
            .ready()
            .await
            .send(Ran::Refused(Refusal::Unanswered));
    }
}

/// What the host's link takes at boot.
struct Host {
    console: usb::Console,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    observing: Observing,
    commanding: Ordering,
}

/// The application level's task: the HIL console, which runs each case on
/// hart 1 through the owner.
async fn serve(host: &mut Host) {
    oer_hil_agent::serve::<Request, _, _>(
        &mut host.console,
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
        },
    )
    .await
}
