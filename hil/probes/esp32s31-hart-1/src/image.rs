//! The image: a staged boot, hart 0's executor with the HIL agent, and hart 1's own
//! executor. The program asks hart 1 something each period, and ends by its own word when
//! no answer came in time.

use core::{convert::Infallible, pin::pin, sync::atomic::AtomicU32, task::Context};

use oer_hil_agent::{Mount, Writer};
use oer_hil_services_hart_1::{
    self as service, Cross, Crossed, Hang, Hanging, Miss, Missed, Request, SILENT, STUCK,
};
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_records_diagnostics::name;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    secondary::launch_hart1,
    start::{Chip, First, Hart0Tasks, StartFault, Timer, program_fault},
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        software_interrupt::{FromCpu0Irq, FromCpu1, FromCpu1Irq},
        system_timer::{SystimerAlarm0, SystimerAlarm1},
        usb_serial_jtag::ConsoleInterrupt,
    },
    system::{cores::Cores, platform::Port},
};
use oer_soc_espressif_family_platform_executor::{
    AlarmGrant, Executor, Root, Tasks, alarm_interrupt, grant, task::PollToken, wake_handler,
};
use oer_soc_espressif_family_platform_runtime::{SecondaryHandoff, placed_static};

use crate::{
    harts::{self, Askings, Ends0, Ends1, Hung, Late, Shared, Wakes},
    usb,
};

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    /// Hart 1's executor's.
    wake1: Wake1Token = FromCpu1Irq => wake_handler::<Esp32s31, 1, FromCpu1Irq>, line 40, context app, hart 1, Hardware;
    alarm1: Alarm1Token = SystimerAlarm1 => alarm_interrupt::<Hart1Tasks, 1, SystimerAlarm1>, line 42, context app, hart 1, Hardware;
}

/// Hart 1's set of static tasks: none, since its tasks are its roots.
struct Hart1Tasks;

impl Tasks for Hart1Tasks {
    type Binding = Esp32s31;
    const EXECUTOR: u8 = 1;
    const COUNT: u8 = 0;
    fn poll(_: u8, _: &PollToken<Self>, _: &mut Context<'_>) {}
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// What the host asks, on its way to the future that asks hart 1, and what comes back.
type Orders = WakingSpscQueue<Order, 1, Notify, Notify>;
type Crossings = WakingSpscQueue<Crossed, 1, Notify, Notify>;
type Misses = WakingSpscQueue<Missed, 1, Notify, Notify>;
/// How a wait of either end is told: both run on hart 0.
type Notify = AtomicWaker;
static ORDERS: Place<Next<First>, Orders> = Place::new(WakingSpscQueue::new());
static CROSSINGS: Place<Next<Next<First>>, Crossings> = Place::new(WakingSpscQueue::new());
static MISSES: Place<Next<Next<Next<First>>>, Misses> = Place::new(WakingSpscQueue::new());

enum Order {
    Cross(u32),
    Miss(Miss),
    Hang,
}

placed_static! {
    /// What both harts write lies in SRAM.
    static TO_HART0: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static TO_HART1: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static SHARED: Place<Next<Next<Next<Next<First>>>>, Shared> = Place::new(Shared::new(&WAKES)), in critical_data "hart_exchange";
}

const WAKES: Wakes = Wakes {
    to_hart0: &TO_HART0,
    to_hart1: &TO_HART1,
};

/// What hart 1 is given at its launch.
struct Hart1Parts {
    line: FromCpu1,
    irq: FromCpu1Irq,
    wake: Wake1Token,
    alarm: AlarmGrant<Esp32s31, 1, Alarm1Token>,
    ends: Ends1,
}

oer_soc_espressif_esp32s31_composition::entry!(main);
oer_soc_espressif_family_platform_runtime::secondary_entry!(1, HART1: Port, Hart1Parts => hart1_main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        wake,
        console_usb,
        alarm,
        wake1,
        alarm1,
    } = irq;
    let timer = chip.system_timer;
    let mut time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm0)?;
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) =
        usb::open(&hart.on_hart(), hart.router(), console_usb).map_err(|error| error.reason())?;
    let (writer, rights) = chip.rights.next();
    let (orders, rights) = rights.next();
    let (crossings, rights) = rights.next();
    let (misses, rights) = rights.next();
    let (shared, _rights) = rights.next();
    let (order, ordered) = ORDERS.take(orders).split();
    let (crossed, crossing) = CROSSINGS.take(crossings).split();
    let (missed, missing) = MISSES.take(misses).split();
    let (Ends0 { asking, up }, ends) = SHARED.take(shared).split();

    let lines = chip.software_interrupts;
    let mut cores = chip.cores;
    let alarm1 = grant::<Esp32s31, 1, _>(&mut time, alarm1, timer.alarm1);
    let _hart1 = launch_hart1(
        &mut cores,
        chip.hart1,
        last.causes,
        &time,
        &HART1,
        Hart1Parts {
            line: lines.line1,
            irq: lines.irq1,
            wake: wake1,
            alarm: alarm1,
            ends,
        },
    )?;

    let mut ordering = Ordering {
        order,
        crossing,
        missing,
    };
    let mut observer = Observing;
    let serve = pin!(oer_hil_agent::serve::<Request, _, _>(
        &mut console,
        boot,
        &last,
        IMAGE,
        Mount {
            writer: WRITER.take(writer),
            observer: &mut observer,
            commander: &mut ordering,
        },
    ));
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    let host = pin!(async {
        serve.await;
    });
    let answers = pin!(async { harts::answer(up).await });
    let bench = Bench {
        ordered,
        crossed,
        missed,
        cache: chip.cache,
        timer: time.timer(),
        cores,
    };
    let asks = pin!(async { bench.run(asking).await });
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), (Root::new(answers), Root::new(asks))),
    )
}

/// Hart 1's main: its own interrupt context, its timer, and its executor with what it
/// answers and what it asks.
fn hart1_main(handoff: SecondaryHandoff<Port, 1>, parts: Hart1Parts) -> ! {
    let Hart1Parts {
        line,
        irq,
        wake,
        alarm,
        ends: Ends1 {
            down,
            job,
            up,
            poll,
        },
    } = parts;
    let adopted = handoff.adopt(InterruptTable);
    let (hart, router) = adopted.parts();
    let timer = alarm.bind(hart, router);
    let (router, hart) = adopted.enable_interrupts();
    let answers = pin!(async { harts::answer(down).await });
    let works = pin!(async { harts::work(job, up, timer).await });
    let polls = pin!(async { harts::poll(poll).await });
    Executor::<Esp32s31, 1>::new(line).run::<Hart1Tasks, _, _, _, 1, _>(
        &hart,
        &router,
        wake,
        irq,
        (Root::new(answers), (Root::new(works), Root::new(polls))),
        |_| {},
    )
}

/// How often the program asks hart 1 whether it lives, and how long it waits.
const PERIOD: Duration = Duration::from_millis(100);
const LIVES: Duration = Duration::from_millis(50);
/// How long a run of questions or of reads may take: far above its microseconds each.
const RUN: Duration = Duration::from_secs(8);

/// The future that asks hart 1, and has the owner of the cores, by which a program ends.
struct Bench<'t> {
    ordered: WakingSpscReceiver<'static, Order, 1, Notify, Notify>,
    crossed: WakingSpscSender<'static, Crossed, 1, Notify, Notify>,
    missed: WakingSpscSender<'static, Missed, 1, Notify, Notify>,
    /// The caches' device, whose arbitration a run of reads changes and puts back.
    cache: L1Cache,
    timer: Timer<'t>,
    cores: Cores,
}

impl Bench<'_> {
    async fn run(mut self, mut asking: Askings) -> ! {
        let hung = loop {
            match self.next().await {
                None => match asking.lives(&self.timer, self.after(LIVES)).await {
                    Ok(end) => asking = end,
                    Err(Late) => self.silent(),
                },
                Some(Order::Cross(rounds)) => {
                    let ran = asking
                        .cross(rounds, &WAKES, &self.timer, self.after(RUN))
                        .await;
                    match ran {
                        Ok((crossed, end)) => {
                            asking = end;
                            self.crossed.ready().await.send(crossed);
                        }
                        Err(Late) => {
                            const REASON: &str = STUCK;
                            program_fault(self.cores, name!(REASON; 32))
                        }
                    }
                }
                Some(Order::Miss(asked)) => {
                    let deadline = self.after(RUN);
                    let ran = asking
                        .miss(asked, &mut self.cache, &self.timer, deadline)
                        .await;
                    match ran {
                        Ok((missed, end)) => {
                            asking = end;
                            self.missed.ready().await.send(missed);
                        }
                        Err(Late) => {
                            const REASON: &str = STUCK;
                            program_fault(self.cores, name!(REASON; 32))
                        }
                    }
                }
                Some(Order::Hang) => break asking.hang(),
            }
        };
        self.watch(hung).await
    }

    /// Ask on until hart 1 does not answer.
    async fn watch(self, mut hung: Hung) -> ! {
        loop {
            self.timer.wait_until(self.after(PERIOD)).await;
            match hung.lives(&self.timer, self.after(LIVES)).await {
                Ok(end) => hung = end,
                Err(Late) => self.silent(),
            }
        }
    }

    /// The host's next order, or none within a period.
    async fn next(&mut self) -> Option<Order> {
        let period = self.after(PERIOD);
        harts::before(self.ordered.ready(), &self.timer, period).await;
        self.ordered.try_receive()
    }

    fn after(&self, time: Duration) -> Instant {
        self.timer.now().saturating_add(time)
    }

    /// Hart 1 did not answer, so the program ends.
    fn silent(self) -> ! {
        const REASON: &str = SILENT;
        program_fault(self.cores, name!(REASON; 32))
    }
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and hart 1.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// What the console answers at once: nothing; every request is a command.
struct Observing;
impl service::Observer for Observing {}

/// The host's end of what it asks.
struct Ordering {
    order: WakingSpscSender<'static, Order, 1, Notify, Notify>,
    crossing: WakingSpscReceiver<'static, Crossed, 1, Notify, Notify>,
    missing: WakingSpscReceiver<'static, Missed, 1, Notify, Notify>,
}

impl service::Commander for Ordering {
    async fn cross(&mut self, Cross { rounds }: Cross) -> Crossed {
        self.order.ready().await.send(Order::Cross(rounds));
        loop {
            if let Some(crossed) = self.crossing.try_receive() {
                return crossed;
            }
            self.crossing.ready().await;
        }
    }

    async fn miss(&mut self, asked: Miss) -> Missed {
        self.order.ready().await.send(Order::Miss(asked));
        loop {
            if let Some(missed) = self.missing.try_receive() {
                return missed;
            }
            self.missing.ready().await;
        }
    }

    async fn hang(&mut self, _: Hang) -> Hanging {
        self.order.ready().await.send(Order::Hang);
        Hanging
    }
}
