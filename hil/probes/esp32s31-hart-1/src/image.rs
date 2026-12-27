//! The image: a staged boot, hart 0's executor with the HIL agent, and hart 1's runs. Hart
//! 1 serves but where an order ends that run and begins others. The program asks it
//! something each period, and ends by its own word when no answer came in time.

use core::{
    convert::Infallible,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

use oer_hil_agent::{Mount, Writer};
use oer_hil_services_hart_1::{
    self as service, Clock, Clocked, Copied, Copy, Cross, Crossed, Hang, Hanging, Kept, Lock,
    Locking, Looked, Looks, Miss, Missed, Ran, Request, Runs, SILENT, STUCK, Stray, Strayed,
    TrapBoth, Trapping, Upkeep, Wait, Waited, Walk, Walked, Which, Whole, Wrote,
};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::console::Binding;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    second,
    secondary::{Alarm1, Hart1, Hart1Running, OnHart1, Wake1},
    start::{
        Alarm0, Beside, Chip, Claim, First, Observe, StartFault, Stopped, SystemClock, Time, Timer,
        TrapFrame, Wake0, program_fault,
    },
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_hal::peripherals::{
    software_interrupt::FromCpu3,
    system_timer::{SystimerAlarm0, SystimerAlarm1},
    usb_serial_jtag::ConsoleInterrupt,
};
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::{HartAlarm, Root, Waits};
use oer_soc_espressif_family_platform_runtime::placed_static;
use oer_soc_espressif_family_platform_runtime::{Name, name};

use crate::{
    clock::Seen,
    copies::{self, Controller},
    harts::{self, Askings, AtOnce, Ends0, Ends1, Hung, Late, Shared, Wakes},
    stray,
    words::{Differs, Own, Words},
};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
    alarm1: Alarm1Token = Alarm1<SystimerAlarm1> => Alarm1::enter, line 42, context app, hart 1, Hardware;
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// What the host asks, on its way to the future that asks hart 1, and what comes back.
type Orders = WakingSpscQueue<Order, 1, Notify, Notify>;
type Crossings = WakingSpscQueue<Crossed, 1, Notify, Notify>;
type Misses = WakingSpscQueue<Missed, 1, Notify, Notify>;
type Rans = WakingSpscQueue<Ran, 1, Notify, Notify>;
type Lookeds = WakingSpscQueue<Looked, 1, Notify, Notify>;
type Strayeds = WakingSpscQueue<Strayed, 1, Notify, Notify>;
type Clockeds = WakingSpscQueue<Clocked, 1, Notify, Notify>;
type Waiteds = WakingSpscQueue<Waited, 1, Notify, Notify>;
type Walkeds = WakingSpscQueue<Walked, 1, Notify, Notify>;
type Wrotes = WakingSpscQueue<Wrote, 1, Notify, Notify>;
type Copieds = WakingSpscQueue<Copied, 1, Notify, Notify>;
type Kepts = WakingSpscQueue<Kept, 1, Notify, Notify>;
/// How a wait of either end is told: both run on hart 0.
type Notify = AtomicWaker;
static ORDERS: Place<Next<First>, Orders> = Place::new(WakingSpscQueue::new());
static CROSSINGS: Place<Next<Next<First>>, Crossings> = Place::new(WakingSpscQueue::new());
static MISSES: Place<Next<Next<Next<First>>>, Misses> = Place::new(WakingSpscQueue::new());
type FromShared = Next<Next<Next<Next<First>>>>;
static RANS: Place<Next<FromShared>, Rans> = Place::new(WakingSpscQueue::new());
static LOOKEDS: Place<Next<Next<FromShared>>, Lookeds> = Place::new(WakingSpscQueue::new());
type FromStrayeds = Next<Next<Next<Next<FromShared>>>>;
static STRAYEDS: Place<FromStrayeds, Strayeds> = Place::new(WakingSpscQueue::new());
static CLOCKEDS: Place<Next<FromStrayeds>, Clockeds> = Place::new(WakingSpscQueue::new());
static WALKEDS: Place<Next<Next<FromStrayeds>>, Walkeds> = Place::new(WakingSpscQueue::new());
type FromWrotes = Next<Next<Next<FromStrayeds>>>;
static WROTES: Place<FromWrotes, Wrotes> = Place::new(WakingSpscQueue::new());
static WAITEDS: Place<Next<FromWrotes>, Waiteds> = Place::new(WakingSpscQueue::new());
static COPIEDS: Place<Next<Next<FromWrotes>>, Copieds> = Place::new(WakingSpscQueue::new());
static KEPTS: Place<Next<Next<Next<FromWrotes>>>, Kepts> = Place::new(WakingSpscQueue::new());
/// The right that opens the DMA controller's nodes.
pub type ForCopies = Next<Next<Next<Next<FromWrotes>>>>;
/// What hart 1 is lent for each of its runs.
static PARTS: Place<Next<Next<Next<FromShared>>>, MaybeUninit<Parts>> =
    Place::new(MaybeUninit::uninit());

enum Order {
    Cross(u32),
    Miss(Miss),
    Runs(u32),
    Looks(u32),
    Clock(u32),
    Walk(Walk),
    Whole(Whole),
    Wait(Wait),
    Copy(Copy),
    Upkeep(Upkeep),
    Stray(Which),
    Trap,
    Lock,
    Hang,
}

placed_static! {
    /// What both harts write lies in SRAM.
    static TO_HART0: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static TO_HART1: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static BY_HART0: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static BY_HART1: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    static OVER: AtomicBool = AtomicBool::new(false), in critical_data "hart_exchange";
    static SHARED: Place<FromShared, Shared> = Place::new(Shared::new(&WAKES)), in critical_data "hart_exchange";
}

const WAKES: Wakes = Wakes {
    to_hart0: &TO_HART0,
    to_hart1: &TO_HART1,
};

const AT_ONCE: AtOnce = AtOnce {
    seen: Seen {
        by_hart0: &BY_HART0,
        by_hart1: &BY_HART1,
    },
    over: &OVER,
};

/// What a run finds in its place.
struct Parts {
    does: Does,
    ends: Ends1,
    /// Its own words before the first run opened a line.
    before: Words,
    /// How many of them were not so after the last run, and the first of those.
    differing: (u32, Option<Differs>),
}

/// What hart 1 is lent for a run.
struct Lent {
    alarm: HartAlarm<Esp32s31, 1, Alarm1Token>,
    clock: SystemClock,
    parts: &'static mut Parts,
}

/// What a run does.
enum Does {
    /// The first run: it reads the hart's own words, then serves.
    First,
    /// It serves hart 0's questions until it is told to end.
    Serve,
    /// It ends.
    Nothing,
}

oer_soc_espressif_esp32s31_composition::entry!(main);
second!(Second: Lent => second, table InterruptTable);

placed_static! {
    /// Whether the next exception's hook raises another.
    static AGAIN: AtomicBool = AtomicBool::new(false), in critical_data "hart_1_again";
}

/// What this program does at its own exception: where it was asked, another inside the
/// handler, which has stopped the other hart by then.
struct Twice;

impl Observe for Twice {
    #[inline(always)]
    fn exception(_: &Claim<'_>, _: &TrapFrame, _: Stopped<'_, '_>, _: &mut Beside<'_>) {
        // ORDERING: Relaxed: hart 0 stored it before the question that has hart 1 trap, and
        // the hand-over of a question orders what came before it.
        if AGAIN.load(Relaxed) {
            oer_portable_machine_riscv::illegal_instruction()
        }
    }
}

fn main(chip: Chip<Twice>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip<Twice>) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        wake,
        console_usb,
        alarm,
        alarm1,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (_clocks, shares) = chip.clocks.running();
    let mut console = CONSOLE.device(hart.router(), chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let (writer, rights) = chip.rights.next();
    let (orders, rights) = rights.next();
    let (crossings, rights) = rights.next();
    let (misses, rights) = rights.next();
    let (shared, rights) = rights.next();
    let (rans, rights) = rights.next();
    let (lookeds, rights) = rights.next();
    let (parts, rights) = rights.next();
    let (strayeds, rights) = rights.next();
    let (clockeds, rights) = rights.next();
    let (walkeds, rights) = rights.next();
    let (wrotes, rights) = rights.next();
    let (waiteds, rights) = rights.next();
    let (copieds, rights) = rights.next();
    let (kepts, rights) = rights.next();
    let (nodes, _rights) = rights.next();
    let (order, ordered) = ORDERS.take(orders).split();
    let (crossed, crossing) = CROSSINGS.take(crossings).split();
    let (missed, missing) = MISSES.take(misses).split();
    let (ran, running) = RANS.take(rans).split();
    let (looked, looking) = LOOKEDS.take(lookeds).split();
    let (strayed, straying) = STRAYEDS.take(strayeds).split();
    let (clocked, clocking) = CLOCKEDS.take(clockeds).split();
    let (walked, walking) = WALKEDS.take(walkeds).split();
    let (wrote, writing) = WROTES.take(wrotes).split();
    let (waited, waiting) = WAITEDS.take(waiteds).split();
    let (copied, copying) = COPIEDS.take(copieds).split();
    let (kept, keeping) = KEPTS.take(kepts).split();
    let (Ends0 { asking, up }, ends) = SHARED.take(shared).split();

    let lines = chip.software_interrupts;
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm1);
    let parts = PARTS.take(parts).write(Parts {
        does: Does::First,
        ends,
        before: Words::unread(),
        differing: (0, None),
    });
    let serving = Serving {
        running: hart1.run(Lent {
            alarm,
            clock: time.clock,
            parts,
        }),
        asking,
    };

    let mut ordering = Ordering {
        order,
        crossing,
        missing,
        running,
        looking,
        straying,
        clocking,
        walking,
        writing,
        waiting,
        copying,
        keeping,
    };
    let mut observer = Observing;
    let console_timer = own.timer();
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            oer_hil_agent::serve::<Request, _, _>(
                console.stream(),
                boot,
                &last,
                IMAGE,
                Mount {
                    writer: WRITER.take(writer),
                    observer: &mut observer,
                    commander: &mut ordering,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    let mut up = up;
    pinned!(answers = harts::answer(&mut up));
    let mut bench = Bench {
        ordered,
        crossed,
        missed,
        ran,
        looked,
        strayed,
        clocked,
        walked,
        wrote,
        waited,
        copied,
        kept,
        controller: Controller::claim(nodes),
        stands: lines.line3,
        on: hart.on_hart(),
        cache: chip.cache,
        timer: own.timer(),
        clock: time.clock,
    };
    pinned!(
        asks = async {
            let reason = bench.run(serving).await;
            program_fault(chip.cores, reason)
        }
    );
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), (Root::new(answers), Root::new(asks))),
    )
}

/// A run on hart 1. Whatever it opens it closes, and what it was lent it gives back.
fn second(hart: &mut OnHart1<'_, Second>, lent: Lent) -> Lent {
    let Lent {
        alarm,
        clock,
        parts,
    } = lent;
    let words = Own::claim();
    match parts.does {
        Does::First => parts.before.read(&words),
        Does::Serve => {}
        Does::Nothing => {
            return Lent {
                alarm,
                clock,
                parts,
            };
        }
    }
    let on = hart.on_hart();
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let alarm = {
        let ends = &mut parts.ends;
        pinned!(answers = harts::answer(&mut ends.down));
        pinned!(works = harts::work(&mut ends.job, &mut ends.up, own.timer(), &on,));
        pinned!(polls = harts::beside(&mut ends.beside, &AT_ONCE, own.timer(), clock));
        hart.run(
            own,
            (Root::new(answers), (Root::new(works), Root::new(polls))),
        )
    };
    parts.differing = parts.before.compare(&words);
    Lent {
        alarm,
        clock,
        parts,
    }
}

/// Hart 1 in the run that serves, and what hart 0 asks it by.
struct Serving {
    running: Hart1Running<Second>,
    asking: Askings,
}

/// Hart 1 at rest, with what its next run is lent.
struct Resting {
    hart1: Hart1<Second>,
    lent: Lent,
    asking: Askings,
}

impl Resting {
    fn serve(self) -> Serving {
        let Self {
            hart1,
            lent,
            asking,
        } = self;
        lent.parts.does = Does::Serve;
        Serving {
            running: hart1.run(lent),
            asking,
        }
    }
}

impl Serving {
    /// Tell the run to end, and wait for it.
    ///
    /// # Errors
    /// It did not end before `deadline`.
    async fn end(self, timer: &Timer<'_>, deadline: Instant) -> Result<Resting, Late> {
        let Self {
            mut running,
            asking,
        } = self;
        let asking = asking.end(timer, deadline).await?;
        {
            pinned!(arrived = running.arrived());
            harts::before(arrived, timer, deadline).await;
        }
        let (hart1, lent) = running.try_ended().map_err(|_running| Late)?;
        Ok(Resting {
            hart1,
            lent,
            asking,
        })
    }
}

/// How often the program asks hart 1 whether it lives, and how long it waits.
const PERIOD: Duration = Duration::from_millis(100);
const LIVES: Duration = Duration::from_millis(50);
/// How long a run of questions or of reads may take: far above its microseconds each.
const RUN: Duration = Duration::from_secs(8);

/// What the future that asks hart 1 works with. It lies in the start, and the future is lent
/// it.
struct Bench<'t> {
    ordered: WakingSpscReceiver<'static, Order, 1, Notify, Notify>,
    crossed: WakingSpscSender<'static, Crossed, 1, Notify, Notify>,
    missed: WakingSpscSender<'static, Missed, 1, Notify, Notify>,
    ran: WakingSpscSender<'static, Ran, 1, Notify, Notify>,
    looked: WakingSpscSender<'static, Looked, 1, Notify, Notify>,
    strayed: WakingSpscSender<'static, Strayed, 1, Notify, Notify>,
    clocked: WakingSpscSender<'static, Clocked, 1, Notify, Notify>,
    walked: WakingSpscSender<'static, Walked, 1, Notify, Notify>,
    wrote: WakingSpscSender<'static, Wrote, 1, Notify, Notify>,
    waited: WakingSpscSender<'static, Waited, 1, Notify, Notify>,
    copied: WakingSpscSender<'static, Copied, 1, Notify, Notify>,
    kept: WakingSpscSender<'static, Kept, 1, Notify, Notify>,
    controller: Controller,
    /// The source that stands while a line without a row is open.
    stands: FromCpu3,
    on: OnHart<0>,
    /// The caches' device, whose arbitration a run of reads changes and puts back.
    cache: L1Cache,
    timer: Timer<'t>,
    clock: SystemClock,
}

impl Bench<'_> {
    /// Ask hart 1 what the host asks, until it does not answer: why the program ends.
    async fn run(&mut self, serving: Serving) -> Name<32> {
        let Serving {
            mut running,
            mut asking,
        } = serving;
        let hung = loop {
            let Some(order) = self.next().await else {
                match asking.lives(&self.timer, self.after(LIVES)).await {
                    Ok(end) => asking = end,
                    Err(Late) => return silent(),
                }
                continue;
            };
            let deadline = self.after(RUN);
            match order {
                Order::Cross(rounds) => {
                    match asking.cross(rounds, &WAKES, &self.timer, deadline).await {
                        Ok((crossed, end)) => {
                            asking = end;
                            self.crossed.ready().await.send(crossed);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Miss(asked) => {
                    let ran = asking
                        .miss(asked, &mut self.cache, &self.timer, deadline)
                        .await;
                    match ran {
                        Ok((missed, end)) => {
                            asking = end;
                            self.missed.ready().await.send(missed);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Clock(reads) => {
                    match asking
                        .clock(reads, &AT_ONCE, self.clock.latch(), &self.timer, deadline)
                        .await
                    {
                        Ok((clocked, end)) => {
                            asking = end;
                            self.clocked.ready().await.send(clocked);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Whole(asked) => match asking.whole(asked, &self.timer, deadline).await {
                    Ok((wrote, end)) => {
                        asking = end;
                        self.wrote.ready().await.send(wrote);
                    }
                    Err(Late) => return stuck(),
                },
                Order::Copy(asked) => {
                    let by_whom = (&mut self.controller, &mut self.cache);
                    match asking
                        .copy(asked, by_whom, &AT_ONCE, &self.timer, deadline)
                        .await
                    {
                        Ok((copied, end)) => {
                            asking = end;
                            self.copied.ready().await.send(copied);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Upkeep(Upkeep {
                    work,
                    octets,
                    hart0,
                }) => {
                    let kept = copies::upkeep(&mut self.cache, work, octets, hart0);
                    self.kept.ready().await.send(kept);
                }
                Order::Walk(asked) => {
                    match asking.walk(asked, &AT_ONCE, &self.timer, deadline).await {
                        Ok((walked, end)) => {
                            asking = end;
                            self.walked.ready().await.send(walked);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Wait(asked) => match asking.wait(asked, &self.timer, deadline).await {
                    Ok((waited, end)) => {
                        asking = end;
                        self.waited.ready().await.send(waited);
                    }
                    Err(Late) => return stuck(),
                },
                Order::Runs(rounds) => {
                    let serving = Serving { running, asking };
                    match runs(rounds, serving, &self.timer, deadline).await {
                        Ok((ran, serving)) => {
                            Serving { running, asking } = serving;
                            self.ran.ready().await.send(ran);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Looks(rounds) => {
                    let serving = Serving { running, asking };
                    match looks(rounds, serving, &self.timer, deadline).await {
                        Ok((looked, serving)) => {
                            Serving { running, asking } = serving;
                            self.looked.ready().await.send(looked);
                        }
                        Err(Late) => return stuck(),
                    }
                }
                Order::Stray(which) => {
                    self.stands.raise();
                    let strayed = match which {
                        Which::Hart0 => stray::on_hart0(&self.on),
                        Which::Hart1 => match asking.stray(&self.timer, deadline).await {
                            Ok((strayed, end)) => {
                                asking = end;
                                strayed
                            }
                            Err(Late) => return stuck(),
                        },
                    };
                    self.stands.lower();
                    self.strayed.ready().await.send(strayed);
                }
                Order::Trap => {
                    // The answer goes out before it, and hart 1 is at its loop.
                    let at = self.after(Duration::from_millis(20));
                    asking.trap(at);
                    self.timer
                        .wait_until(self.after(Duration::from_millis(19)))
                        .await;
                    harts::trap(&self.timer, at)
                }
                Order::Lock => {
                    // The answer goes out before it. Hart 0 waits, and is stopped so.
                    let at = self.after(Duration::from_millis(100));
                    // ORDERING: Relaxed: the question to hart 1 orders it, as the hook says.
                    AGAIN.store(true, Relaxed);
                    asking.trap(at);
                    self.wait_on().await
                }
                Order::Hang => break asking.hang(),
            }
        };
        self.watch(hung).await
    }

    /// Ask on until hart 1 does not answer.
    async fn watch(&mut self, mut hung: Hung) -> Name<32> {
        loop {
            self.timer.wait_until(self.after(PERIOD)).await;
            match hung.lives(&self.timer, self.after(LIVES)).await {
                Ok(end) => hung = end,
                Err(Late) => return silent(),
            }
        }
    }

    /// Wait by the timer until something else ends the program.
    async fn wait_on(&self) -> ! {
        loop {
            self.timer.wait_until(self.after(PERIOD)).await;
        }
    }

    /// The host's next order, or none within a period.
    async fn next(&mut self) -> Option<Order> {
        let period = self.after(PERIOD);
        {
            pinned!(ready = self.ordered.ready());
            harts::before(ready, &self.timer, period).await;
        }
        self.ordered.try_receive()
    }

    fn after(&self, time: Duration) -> Instant {
        self.timer.now().saturating_add(time)
    }
}

/// A run did not end in time, so the program ends.
const fn stuck() -> Name<32> {
    const REASON: &str = STUCK;
    name!(REASON; 32)
}

/// Hart 1 did not answer, so the program ends.
const fn silent() -> Name<32> {
    const REASON: &str = SILENT;
    name!(REASON; 32)
}

/// End hart 1's run and begin the next, `rounds` times. Each run answers a question, asks
/// some and waits by its timer before it is told to end.
async fn runs(
    rounds: u32,
    mut serving: Serving,
    timer: &Timer<'_>,
    deadline: Instant,
) -> Result<(Ran, Serving), Late> {
    let mut ran = Ran {
        rounds: 0,
        wrong: 0,
        set: 0,
        differing: 0,
        words: 0,
        at: 0,
        was: 0,
        is: 0,
        slowest_micros: 0,
        took_micros: 0,
    };
    let began = timer.now();
    let mut slowest = Duration::ZERO;
    for _ in 0..rounds {
        let run = timer.now();
        let Serving { running, asking } = serving;
        let (crossed, asking) = asking.cross(QUESTIONS, &WAKES, timer, deadline).await?;
        ran.wrong = ran.wrong.saturating_add(crossed.wrong);
        let resting = Serving { running, asking }.end(timer, deadline).await?;
        ran.set = resting.lent.parts.before.set();
        if let (words, Some(first)) = resting.lent.parts.differing {
            if ran.differing == 0 {
                (ran.words, ran.at, ran.was, ran.is) = (words, first.at, first.was, first.is);
            }
            ran.differing = ran.differing.saturating_add(1);
        }
        serving = resting.serve();
        ran.rounds = ran.rounds.saturating_add(1);
        slowest = slowest.max(timer.now().saturating_duration_since(run));
    }
    ran.slowest_micros = harts::micros(slowest);
    ran.took_micros = harts::micros(timer.now().saturating_duration_since(began));
    Ok((ran, serving))
}

/// The questions of each run of [`runs`].
const QUESTIONS: u32 = 10;

/// End hart 1's run, give it `rounds` that do nothing and look for the end of each without
/// rest, then have it serve again.
async fn looks(
    rounds: u32,
    serving: Serving,
    timer: &Timer<'_>,
    deadline: Instant,
) -> Result<(Looked, Serving), Late> {
    let mut resting = serving.end(timer, deadline).await?;
    let began = timer.now();
    let (mut looks, mut slowest) = (0_u64, Duration::ZERO);
    for _ in 0..rounds {
        let Resting {
            hart1,
            lent,
            asking,
        } = resting;
        lent.parts.does = Does::Nothing;
        let run = timer.now();
        let mut running = hart1.run(lent);
        let (hart1, lent) = loop {
            looks = looks.saturating_add(1);
            running = match running.try_ended() {
                Ok(ended) => break ended,
                Err(running) => running,
            };
            if timer.now() >= deadline {
                return Err(Late);
            }
        };
        slowest = slowest.max(timer.now().saturating_duration_since(run));
        resting = Resting {
            hart1,
            lent,
            asking,
        };
    }
    let looked = Looked {
        rounds,
        looks,
        slowest_micros: harts::micros(slowest),
        took_micros: harts::micros(timer.now().saturating_duration_since(began)),
    };
    Ok((looked, resting.serve()))
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and hart 1.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// What the console answers at once: nothing; every request is a command.
struct Observing;
impl service::Observer for Observing {}

/// The host's end of what it asks.
struct Ordering {
    order: WakingSpscSender<'static, Order, 1, Notify, Notify>,
    crossing: WakingSpscReceiver<'static, Crossed, 1, Notify, Notify>,
    missing: WakingSpscReceiver<'static, Missed, 1, Notify, Notify>,
    running: WakingSpscReceiver<'static, Ran, 1, Notify, Notify>,
    looking: WakingSpscReceiver<'static, Looked, 1, Notify, Notify>,
    straying: WakingSpscReceiver<'static, Strayed, 1, Notify, Notify>,
    clocking: WakingSpscReceiver<'static, Clocked, 1, Notify, Notify>,
    walking: WakingSpscReceiver<'static, Walked, 1, Notify, Notify>,
    writing: WakingSpscReceiver<'static, Wrote, 1, Notify, Notify>,
    waiting: WakingSpscReceiver<'static, Waited, 1, Notify, Notify>,
    copying: WakingSpscReceiver<'static, Copied, 1, Notify, Notify>,
    keeping: WakingSpscReceiver<'static, Kept, 1, Notify, Notify>,
}

/// The one value that comes back by `end`.
async fn back<T>(end: &mut WakingSpscReceiver<'static, T, 1, Notify, Notify>) -> T {
    loop {
        if let Some(value) = end.try_receive() {
            return value;
        }
        end.ready().await;
    }
}

impl service::Commander for Ordering {
    async fn cross(&mut self, Cross { rounds }: Cross) -> Crossed {
        self.order.ready().await.send(Order::Cross(rounds));
        back(&mut self.crossing).await
    }

    async fn miss(&mut self, asked: Miss) -> Missed {
        self.order.ready().await.send(Order::Miss(asked));
        back(&mut self.missing).await
    }

    async fn clock(&mut self, Clock { reads }: Clock) -> Clocked {
        self.order.ready().await.send(Order::Clock(reads));
        back(&mut self.clocking).await
    }

    async fn whole(&mut self, asked: Whole) -> Wrote {
        self.order.ready().await.send(Order::Whole(asked));
        back(&mut self.writing).await
    }

    async fn copy(&mut self, asked: Copy) -> Copied {
        self.order.ready().await.send(Order::Copy(asked));
        back(&mut self.copying).await
    }

    async fn upkeep(&mut self, asked: Upkeep) -> Kept {
        self.order.ready().await.send(Order::Upkeep(asked));
        back(&mut self.keeping).await
    }

    async fn walk(&mut self, asked: Walk) -> Walked {
        self.order.ready().await.send(Order::Walk(asked));
        back(&mut self.walking).await
    }

    async fn wait(&mut self, asked: Wait) -> Waited {
        self.order.ready().await.send(Order::Wait(asked));
        back(&mut self.waiting).await
    }

    async fn runs(&mut self, Runs { rounds }: Runs) -> Ran {
        self.order.ready().await.send(Order::Runs(rounds));
        back(&mut self.running).await
    }

    async fn looks(&mut self, Looks { rounds }: Looks) -> Looked {
        self.order.ready().await.send(Order::Looks(rounds));
        back(&mut self.looking).await
    }

    async fn stray(&mut self, Stray { hart }: Stray) -> Strayed {
        self.order.ready().await.send(Order::Stray(hart));
        back(&mut self.straying).await
    }

    async fn trap(&mut self, _: TrapBoth) -> Trapping {
        self.order.ready().await.send(Order::Trap);
        Trapping
    }

    async fn lock(&mut self, _: Lock) -> Locking {
        self.order.ready().await.send(Order::Lock);
        Locking
    }

    async fn hang(&mut self, _: Hang) -> Hanging {
        self.order.ready().await.send(Order::Hang);
        Hanging
    }
}
