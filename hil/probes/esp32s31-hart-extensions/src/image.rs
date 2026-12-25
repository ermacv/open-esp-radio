//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1, which runs every case. The boot
//! hart's owner asks hart 1 a case and waits for its record by its executor's
//! timer; hart 1 looks for a case in a loop, with `mstatus.MIE` clear but
//! inside the control case.

use core::{convert::Infallible, pin::pin};

use oer_hil_services_hart_extensions::{self as service, Case, Ran, Record, Refusal, Request};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
    exchange::{Answering, Asked, Asking, Exchange},
};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::console::{Binding, Device};
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    second,
    secondary::{OnHart1, Wake1},
    start::{self, Alarm0, Chip, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::{FromCpu2, FromCpu2Irq};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_family_interrupt_table::{Leaves, Line};
use oer_soc_espressif_family_platform_executor::{Root, Waits};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
    /// The line the masked cases raise, on hart 1. It is raised only while
    /// `MIE` is clear and the probe's vectors stand, and lowered before
    /// `MIE` returns; hart 1 enables no interrupt outside a case: this
    /// handler is never entered.
    pended: PendedToken = FromCpu2Irq => pended, line 41, context app, hart 1, Hardware;
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

oer_soc_espressif_esp32s31_composition::entry!(main);
second!(Second: Hart1Parts => second, table InterruptTable);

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

/// What hart 1 is lent for its one run: the line the masked cases raise, the right to its
/// handler, and the end that answers the boot hart's cases.
struct Hart1Parts {
    line: FromCpu2,
    pended: Line<PendedToken>,
    cases: Answering<'static, Case, Record>,
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        pended,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (_clocks, shares) = chip.clocks.running();
    let console = CONSOLE.device(hart.router(), chip.console, console_usb, shares.console);
    let (writer, rights) = chip.rights.next();
    let (cases, rights) = rights.next();
    let (orders, rights) = rights.next();
    let (ends, _rights) = rights.next();
    let (asking, cases) = CASES.take(cases).split();
    let (order, ordered) = ORDERS.take(orders).split();
    let (ran, end) = ENDS.take(ends).split();
    let lines = chip.software_interrupts;
    let pended = hart1.rows().bind(pended, lines.irq2);
    // The run does not end: hart 1 answers for the program's life.
    let _running = hart1.run(Hart1Parts {
        line: lines.line2,
        pended,
        cases,
    });
    let mut host = Host {
        console,
        hart: hart.on_hart(),
        timer: own.timer(),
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
        timer: own.timer(),
    };
    let owner = pin!(async { owner.run(asking).await });
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), Root::new(owner)),
    )
}

// ---------------------------------------------------------------- hart 1

/// Hart 1: open the line the masked cases raise and serve the boot hart's
/// cases for good. Its interrupts stay masked (`mstatus.MIE`), as a run begins: only
/// the control case sets `MIE`, for two instructions under the probe's
/// vectors. Adoption set its CLIC threshold to admit every level.
fn second(hart: &mut OnHart1<'_, Second>, parts: Hart1Parts) -> Hart1Parts {
    let Hart1Parts {
        line,
        pended,
        cases,
    } = parts;
    pended.open_for_good(&hart.on_hart());
    answer(cases, &Pend(line))
}

/// Run every case that is asked for.
fn answer(mut cases: Answering<'static, Case, Record>, pend: &Pend) -> ! {
    loop {
        if let Some((case, reply)) = cases.try_next() {
            reply.answer(crate::cases::run(case, pend));
        }
    }
}

/// The handler of the line the masked cases raise: never entered (see the
/// table).
fn pended(_part: &mut FromCpu2Irq) -> Leaves {
    Leaves::Over
}

/// The raised line, as the cases see it.
struct Pend(FromCpu2);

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

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Agent,
};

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
struct Host<'t> {
    console: Device<ConsoleUsb>,
    hart: OnHart<0>,
    timer: Timer<'t>,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    observing: Observing,
    commanding: Ordering,
}

/// The application level's task: the HIL console, which runs each case on
/// hart 1 through the owner.
async fn serve(host: &mut Host<'_>) {
    let mut console = host.console.on(&host.hart, &host.timer).await;
    oer_hil_agent::serve::<Request, _, _, _, _>(
        console.stream(),
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
            lanes: &mut oer_hil_agent::lanes::Lanes::none(),
        },
    )
    .await
}
