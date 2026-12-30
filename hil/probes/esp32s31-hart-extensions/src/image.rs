//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1, which runs every case. The boot
//! hart's owner asks hart 1 a case and waits for its record by its executor's
//! timer; hart 1 looks for a case in a loop, with `mstatus.MIE` clear but
//! inside the control case.

use core::convert::Infallible;

use oer_hil_services_hart_extensions::{
    self as service, AskBuffers, Buffers, Case, REGISTERS, Ran, Reach, ReadRegister, Record,
    Refusal, Request, Which,
};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
    exchange::{Answering, Asked, Asking, Exchange},
};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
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

/// What hart 1 is asked.
enum Asks {
    Case(Case),
    Read(Register),
    Reach(Reach),
}

/// A register of the service's table.
type Register = Index<{ REGISTERS.len() }>;

/// What the host orders.
enum Order {
    Case(Case),
    Read(Which, Register),
    Reach(Reach),
}

/// The bound of hart 1's answer: 100 waits of 1 ms, far above a case's
/// microseconds.
const ANSWER_WAITS: u32 = 100;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The boot hart's cases to hart 1 and their records.
    static CASES: Place<Next<start::First>, Exchange<Asks, Record>> = Place::new(Exchange::new()), in critical_data "hart_exchange";
}

/// The host's cases, on their way to the future that asks hart 1, and what became of
/// them on their way back: all of it on the boot hart.
static ORDERS: Place<Next<Next<start::First>>, WakingSpscQueue<Order, 1>> =
    Place::new(WakingSpscQueue::new());
static ENDS: Place<Next<Next<Next<start::First>>>, WakingSpscQueue<Ran, 1>> =
    Place::new(WakingSpscQueue::new());

/// What hart 1 is lent for its one run: the line the masked cases raise, the right to its
/// handler, and the end that answers the boot hart's cases.
struct Hart1Parts {
    line: FromCpu2,
    pended: Line<PendedToken>,
    cases: Answering<'static, Asks, Record>,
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
        observing: Observing(chip.cache_counters, chip.cache, chip.cores),
        commanding: Ordering { order, end },
    };
    pinned!(host = serve(&mut host));
    let owner = Owner {
        ordered,
        ran,
        timer: own.timer(),
    };
    pinned!(owner = async { owner.run(asking).await });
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
fn answer(mut cases: Answering<'static, Asks, Record>, pend: &Pend) -> ! {
    loop {
        if let Some(reply) = cases.try_next() {
            reply.answer(|case| {
                let record = match case {
                    Asks::Case(case) => crate::cases::run(case, pend),
                    Asks::Read(register) => crate::cases::read(register),
                    Asks::Reach(reach) => reached(reach),
                };
                (record, ())
            });
        }
    }
}

fn reached(
    Reach {
        access, at, look, ..
    }: Reach,
) -> Record {
    crate::cases::reach(access, at, look)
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
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once.
struct Observing(
    oer_soc_espressif_esp32s31_hal::peripherals::cache::CacheCounters,
    oer_soc_espressif_esp32s31_drivers_cache::L1Cache,
    oer_soc_espressif_esp32s31_hal::system::cores::Cores,
);

impl service::Observer for Observing {
    fn buffers(&mut self, _: AskBuffers) -> Buffers {
        crate::cases::buffers()
    }

    fn window(&mut self, asked: service::AskWindow) -> service::Window {
        crate::depth::window(&mut self.0, &mut self.1, &mut self.2, asked.kind)
    }
}

/// The host's end of its cases.
struct Ordering {
    order: WakingSpscSender<'static, Order, 1>,
    end: WakingSpscReceiver<'static, Ran, 1>,
}

impl service::Commander for Ordering {
    async fn run_case(&mut self, request: service::RunCase) -> Ran {
        self.order.ready().await.send(Order::Case(request.case));
        self.ended().await
    }

    async fn read_register(&mut self, ReadRegister { hart, at }: ReadRegister) -> Ran {
        let Ok(register) = Register::new(usize::from(at)) else {
            return Ran::Refused(Refusal::NoRegister);
        };
        self.order.ready().await.send(Order::Read(hart, register));
        self.ended().await
    }

    async fn reach(&mut self, reach: Reach) -> Ran {
        if reach.access.stores() && !crate::cases::is_ours(reach.at) {
            return Ran::Refused(Refusal::NotOurs);
        }
        self.order.ready().await.send(Order::Reach(reach));
        self.ended().await
    }
}

impl Ordering {
    async fn ended(&mut self) -> Ran {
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
    ordered: WakingSpscReceiver<'static, Order, 1>,
    ran: WakingSpscSender<'static, Ran, 1>,
    timer: Timer<'t>,
}

impl Owner<'_> {
    async fn run(mut self, mut asking: Asking<'static, Asks, Record>) -> ! {
        loop {
            self.ordered.ready().await;
            let asks = match self.ordered.try_receive() {
                None => continue,
                // Hart 1 has nothing to do: the end that asks it is here.
                Some(Order::Read(Which::Hart0, register)) => {
                    let record = crate::cases::read(register);
                    self.ran.ready().await.send(Ran::Done(record));
                    continue;
                }
                Some(Order::Read(Which::Hart1, register)) => Asks::Read(register),
                Some(Order::Reach(
                    reach @ Reach {
                        hart: Which::Hart0, ..
                    },
                )) => {
                    self.ran.ready().await.send(Ran::Done(reached(reach)));
                    continue;
                }
                Some(Order::Reach(reach)) => Asks::Reach(reach),
                Some(Order::Case(case)) => Asks::Case(case),
            };
            asking = match self.answered(asking.ask(asks)).await {
                Ok((Some(record), asking)) => {
                    self.ran.ready().await.send(Ran::Done(record));
                    asking
                }
                // It ran no case.
                Ok((None, asking)) => {
                    self.refuse().await;
                    asking
                }
                Err(held) => {
                    self.refuse().await;
                    self.held(held).await
                }
            };
        }
    }

    /// Hart 1's record, none where it ran no case; or its case still in work after the bound.
    async fn answered(
        &self,
        mut asked: Asked<'static, Asks, Record>,
    ) -> Result<(Option<Record>, Asking<'static, Asks, Record>), Asked<'static, Asks, Record>> {
        for _ in 0..ANSWER_WAITS {
            asked = match asked.try_answered() {
                Ok((came, asking)) => return Ok((came.ok(), asking)),
                Err(asked) => asked,
            };
            let next = self.timer.now().saturating_add(Duration::from_millis(1));
            self.timer.wait_until(next).await;
        }
        let (came, asking) = asked.try_answered()?;
        Ok((came.ok(), asking))
    }

    /// Refuse every case while hart 1 is held in `asked`. The record that comes late is
    /// let go, and the case that waits is run.
    async fn held(
        &mut self,
        mut asked: Asked<'static, Asks, Record>,
    ) -> Asking<'static, Asks, Record> {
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
    oer_hil_agent::serve::<Request, _, _>(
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
