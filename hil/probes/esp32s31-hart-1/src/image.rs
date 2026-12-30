//! The image: a staged boot, hart 0's executor with the HIL agent, and hart 1's runs. Hart
//! 1 serves but where an order ends that run and begins others. The program asks it
//! something each period, and ends by its own word when no answer came in time.

use core::{
    convert::Infallible,
    future::Future,
    mem::MaybeUninit,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU32},
    task::{Context, Poll},
};

use oer_hil_agent::{Mount, Writer};
use oer_hil_services_hart_1::{
    self as service, Clock, Clocked, Copied, Copy, Crash, Crashing, Cross, Crossed, Entered, Hang,
    Hanging, Held, Hold, Holding, Kept, Level, Lock, Locking, Looked, Looks, MOST_APART_MICROS,
    Miss, Missed, NOT_HELD, Peer, REST_STALLED, REST_STALLED_WHEN_RUNG, REST_UNTOLD, REST_WENT_ON,
    RUNG_LATER, RUNG_NEVER, RUNG_PASSED, Ran, Request, Ring, RingBoth, Rung, RungBoth, Runs,
    SILENT, STUCK, State, Stop, Stray, Strayed, Text, TextRan, Then, TrapBoth, Trapping, Upkeep,
    Wait, Waited, Walk, Walked, Which, Whole, Window, Windowed, Wrote,
};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Occupied, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::console::Binding;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    second,
    secondary::{Alarm1, Hart1, Hart1Running, OnHart1, Wake1},
    start::{Alarm0, Chip, First, StartFault, SystemClock, Time, Timer, Wake0, program_fault},
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_hal::peripherals::{
    software_interrupt::FromCpu3,
    system_timer::{SystimerAlarm0, SystimerAlarm1},
    usb_serial_jtag::ConsoleInterrupt,
};
use oer_soc_espressif_esp32s31_hal::system::{
    cores::{Cores, CoresError},
    platform::{Hart, Port, SecondaryHart},
};
use oer_soc_espressif_family_interrupt_table::{Leaves, TaskPart};
use oer_soc_espressif_family_platform_executor::{
    self as executor, HartAlarm, Root, Waits, level::OwnLevel,
};
use oer_soc_espressif_family_platform_runtime::placed_static;
use oer_soc_espressif_family_platform_runtime::{Handoff, Name, name};

use crate::{
    clock::Seen,
    copies::{self, Controller},
    doors::{self, Bell, Below, Beside, ByFromCpu, ByMsip, ByPend},
    harts::{
        self, Askings, AtOnce, Besides, Came, Crossing, Downs, Ends0, Ends1, HasCrossed, Jobs,
        Late, Part, Shared, Wakes,
    },
    stray, texts,
    words::{Differs, Own, Words},
};

// The runtime's own macro but for the first line: `msip` enters on line 3, which no source can
// be routed to, and which no table of a program has.
oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_interrupt_table::Lines {
        first: 3,
        ..oer_soc_espressif_family_platform_runtime::interrupts::LINES
    },
    handler_attributes: [];
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; door: 2; beside: 3; level: 4; }
    /// The task that hart 1 wakes.
    level: LevelToken = TaskPart => LevelTask, line 20, context level, hart 0, Task;
    /// The doors between the harts (`doors.rs`): on each hart, a line below them, theirs and one
    /// above.
    below0: Below0Token = Below<0> => Below::<0>::enter, line 16, context app, hart 0, Hardware;
    msip0: Msip0Token = Bell<0, ByMsip> => Bell::<0, ByMsip>::enter, line 3, context door, hart 0, Hardware;
    pend0: Pend0Token = Bell<0, ByPend> => Bell::<0, ByPend>::enter, line 17, context door, hart 0, Hardware;
    cpu0: Cpu0Token = Bell<0, ByFromCpu> => Bell::<0, ByFromCpu>::enter, line 19, context door, hart 0, Hardware;
    beside0: Beside0Token = Beside<0> => Beside::<0>::enter, line 18, context beside, hart 0, Hardware;
    below1: Below1Token = Below<1> => Below::<1>::enter, line 16, context app, hart 1, Hardware;
    msip1: Msip1Token = Bell<1, ByMsip> => Bell::<1, ByMsip>::enter, line 3, context door, hart 1, Hardware;
    pend1: Pend1Token = Bell<1, ByPend> => Bell::<1, ByPend>::enter, line 17, context door, hart 1, Hardware;
    cpu1: Cpu1Token = Bell<1, ByFromCpu> => Bell::<1, ByFromCpu>::enter, line 19, context door, hart 1, Hardware;
    beside1: Beside1Token = Beside<1> => Beside::<1>::enter, line 18, context beside, hart 1, Hardware;
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
    alarm1: Alarm1Token = Alarm1<SystimerAlarm1> => Alarm1::enter, line 42, context app, hart 1, Hardware;
}

#[expect(
    unsafe_code,
    reason = "the harts' vector tables, as the runtime's macro places them"
)]
const _: () = {
    // The export and the section are the runtime's own, for the one immutable table of its
    // constructor's type; `_runtime_start` copies the section into SRAM before it writes `mtvt`.
    #[unsafe(export_name = "_runtime_mtvt")]
    #[unsafe(link_section = oer_soc_espressif_family_platform_runtime::section!(".trap", "mtvt"))]
    static VECTORS: oer_soc_espressif_family_platform_runtime::interrupts::VectorTables =
        oer_soc_espressif_family_platform_runtime::interrupts::vector_tables(
            <InterruptTable as oer_soc_espressif_family_interrupt_table::Table>::DECLARED,
        );
};

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

oer_soc_espressif_family_platform_executor::level_task! {
    LevelTask: LevelToken, Esp32s31 {
        start: LevelStart, future: LevelFuture, output: (),
    } = level_future;
}

type LevelStart = Occupied<'static, harts::LevelStart>;
/// The future of the level's task.
type LevelFuture = impl Future<Output = ()>;
#[define_opaque(LevelFuture)]
fn level_future(start: LevelStart, _: OwnLevel) -> LevelFuture {
    harts::had(start)
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// What the host asks, on its way to the future that asks hart 1, and what comes back.
type Orders = WakingSpscQueue<Order, 1, Notify, Notify>;
type Crossings = WakingSpscQueue<Crossed, 1, Notify, Notify>;
type Windoweds = WakingSpscQueue<Windowed, 1, Notify, Notify>;
type Rungs = WakingSpscQueue<Rung, 1, Notify, Notify>;
type Boths = WakingSpscQueue<RungBoth, 1, Notify, Notify>;
type Enterings = WakingSpscQueue<Entered, 1, Notify, Notify>;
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
type TextRans = WakingSpscQueue<TextRan, 1, Notify, Notify>;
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
static WINDOWEDS: Place<Next<ForCopies>, Windoweds> = Place::new(WakingSpscQueue::new());
static RUNGS: Place<Next<Next<ForCopies>>, Rungs> = Place::new(WakingSpscQueue::new());
static BOTHS: Place<Next<Next<Next<ForCopies>>>, Boths> = Place::new(WakingSpscQueue::new());
type FromEnterings = Next<Next<Next<Next<ForCopies>>>>;
static ENTERINGS: Place<FromEnterings, Enterings> = Place::new(WakingSpscQueue::new());
static LEVEL_START: Place<Next<FromEnterings>, MaybeUninit<harts::LevelStart>> =
    Place::new(MaybeUninit::uninit());
static TEXTS: Place<Next<Next<FromEnterings>>, TextRans> = Place::new(WakingSpscQueue::new());
/// The right behind which the texts' memories have theirs.
pub type BeforeTexts = Next<Next<FromEnterings>>;
/// What hart 1 is lent for each of its runs.
static PARTS: Place<Next<Next<Next<FromShared>>>, MaybeUninit<Parts>> =
    Place::new(MaybeUninit::uninit());

enum Order {
    Cross(Crossing),
    Window,
    Ring(Ring),
    RingBoth(RingBoth),
    Hold(Hold),
    Miss(Miss),
    Runs(u32),
    Looks(u32),
    Clock(u32),
    Walk(Walk),
    Whole(Whole),
    Wait(Wait),
    Copy(Copy),
    Upkeep(Upkeep),
    Text(Text),
    Stray(Which),
    Trap,
    Lock,
    Crash(Crash),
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

oer_soc_espressif_family_platform_runtime::entry!(entered, Port, ends = crate::ends::Twice);
second!(Second: Lent => second, table InterruptTable);

/// The program, as `start::entry!` enters any: the fatal paths alone go over the probe's platform.
fn entered(handoff: Handoff<Port>) -> ! {
    main(Chip::received(handoff))
}

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        below0,
        msip0,
        pend0,
        cpu0,
        beside0,
        below1,
        msip1,
        pend1,
        cpu1,
        beside1,
        wake,
        level,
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
    let (nodes, rights) = rights.next();
    let (windoweds, rights) = rights.next();
    let (rungs, rights) = rights.next();
    let (boths, rights) = rights.next();
    let (enterings, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (texts, rights) = rights.next();
    let (order, ordered) = ORDERS.take(orders).split();
    let (crossed, crossing) = CROSSINGS.take(crossings).split();
    let (windowed, windowing) = WINDOWEDS.take(windoweds).split();
    let (rung, ringing) = RUNGS.take(rungs).split();
    let (both, both_ring) = BOTHS.take(boths).split();
    let (entered, entering) = ENTERINGS.take(enterings).split();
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
    let (went, going) = TEXTS.take(texts).split();
    let (
        Ends0 {
            asking,
            up,
            level: end,
        },
        ends,
    ) = SHARED.take(shared).split();
    // The level's task runs for the program's life.
    let (level, _bound) = executor::level::bind::<LevelTask, _, 0, _>(hart.router(), level);
    let start = Occupied::fill(LEVEL_START.take(level_start), (end, time.clock));
    level.start_for_good(start, &on_hart);

    let lines = chip.software_interrupts;
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm1);
    // The doors' rows have their parts. What opens a line is let go: a run opens the lines of
    // its own hart by the probe's second claim of their enable bytes, as a hart cannot be lent
    // the other's switches in a job.
    {
        let rows = hart.router();
        drop(rows.bind(below0, Below::new()));
        drop(rows.bind(msip0, Bell::new()));
        drop(rows.bind(pend0, Bell::new()));
        drop(rows.bind(cpu0, Bell::new()));
        drop(rows.bind(beside0, Beside::new()));
        let rows = hart1.rows();
        drop(rows.bind(below1, Below::new()));
        drop(rows.bind(msip1, Bell::new()));
        drop(rows.bind(pend1, Bell::new()));
        drop(rows.bind(cpu1, Bell::new()));
        drop(rows.bind(beside1, Beside::new()));
    }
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
        windowing,
        ringing,
        both_ring,
        entering,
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
        going,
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
        windowed,
        rung,
        both,
        entered,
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
        went,
        texts: texts::Memories::take(rights),
        controller: Controller::claim(nodes),
        stands: lines.line3,
        on: hart.on_hart(),
        cache: chip.cache,
        cores: chip.cores,
        timer: own.timer(),
        clock: time.clock,
    };
    pinned!(
        asks = async {
            let reason = match bench.run(serving).await {
                Ok(reason) => reason,
                Err(Late) => stuck(),
            };
            let Bench { cores, .. } = bench;
            program_fault(cores, reason)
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
        pinned!(
            works = harts::work(
                &mut ends.job,
                &mut ends.up,
                &mut ends.level,
                own.timer(),
                &on,
            )
        );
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
    windowed: WakingSpscSender<'static, Windowed, 1, Notify, Notify>,
    rung: WakingSpscSender<'static, Rung, 1, Notify, Notify>,
    both: WakingSpscSender<'static, RungBoth, 1, Notify, Notify>,
    entered: WakingSpscSender<'static, Entered, 1, Notify, Notify>,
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
    went: WakingSpscSender<'static, TextRan, 1, Notify, Notify>,
    texts: &'static mut texts::Memories,
    controller: Controller,
    /// The source that stands while a line without a row is open.
    stands: FromCpu3,
    on: OnHart<0>,
    /// The caches' device, whose arbitration a run of reads changes and puts back.
    cache: L1Cache,
    /// The harts' owner, which holds hart 1 for one order and ends the program.
    cores: Cores,
    timer: Timer<'t>,
    clock: SystemClock,
}

/// Await a future where it is made, polled in a frame of its own: whatever lies on the stack of its poll lies there as long
/// as that, and the awaiting one's frame does not grow with it.
macro_rules! apart {
    ($future:expr) => {{
        pinned!(mut it = $future);
        core::future::poll_fn(|cx| turn_of(it.as_mut(), cx)).await
    }};
}

#[inline(never)]
fn turn_of<F: Future>(it: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<F::Output> {
    it.poll(cx)
}

impl Bench<'_> {
    /// Ask hart 1 what the host asks, until it does not answer: why the program ends.
    ///
    /// One order after another. Each has its frame to itself ([`apart!`]) and takes the ends it asks by, so this one
    /// grows with none.
    ///
    /// # Errors
    /// An order did not end in time.
    async fn run(&mut self, serving: Serving) -> Result<Name<32>, Late> {
        let Serving {
            mut running,
            asking:
                Askings {
                    mut down,
                    mut job,
                    mut beside,
                },
        } = serving;
        loop {
            let Some(order) = self.next().await else {
                match down.lives(&self.timer, self.after(LIVES)).await {
                    Ok(end) => down = end,
                    Err(Late) => return Ok(silent()),
                }
                continue;
            };
            let until = self.after(RUN);
            match order {
                Order::Cross(asked) => {
                    (down, job) = apart!(self.cross(asked, down, job, until))?;
                }
                Order::Window => job = apart!(self.window(job, until))?,
                Order::Ring(asked) => job = apart!(self.ring(asked, job, until))?,
                Order::RingBoth(asked) => job = apart!(self.ring_both(asked, job, until))?,
                Order::Stray(which) => job = apart!(self.stray(which, job, until))?,
                Order::Miss(asked) => beside = apart!(self.miss(asked, beside, until))?,
                Order::Clock(reads) => beside = apart!(self.clock(reads, beside, until))?,
                Order::Whole(asked) => beside = apart!(self.whole(asked, beside, until))?,
                Order::Copy(asked) => beside = apart!(self.copy(asked, beside, until))?,
                Order::Walk(asked) => beside = apart!(self.walk(asked, beside, until))?,
                Order::Wait(asked) => beside = apart!(self.wait(asked, beside, until))?,
                Order::Upkeep(asked) => apart!(self.upkeep(asked)),
                Order::Text(asked) => apart!(self.text(asked)),
                Order::Runs(rounds) => {
                    let asking = Askings { down, job, beside };
                    let serving = apart!(self.runs(rounds, Serving { running, asking }, until))?;
                    running = serving.running;
                    Askings { down, job, beside } = serving.asking;
                }
                Order::Looks(rounds) => {
                    let asking = Askings { down, job, beside };
                    let serving = apart!(self.looks(rounds, Serving { running, asking }, until))?;
                    running = serving.running;
                    Askings { down, job, beside } = serving.asking;
                }
                Order::Hold(asked) => {
                    // The answer goes out before it.
                    self.timer
                        .wait_until(self.after(Duration::from_millis(20)))
                        .await;
                    return Ok(self.hold(asked, job));
                }
                Order::Trap => {
                    // The answer goes out before it, and hart 1 is at its loop.
                    let at = self.after(Duration::from_millis(20));
                    job.trap(at);
                    self.timer
                        .wait_until(self.after(Duration::from_millis(19)))
                        .await;
                    harts::trap(&self.timer, at)
                }
                Order::Lock => {
                    // The answer goes out before it. Hart 0 waits, and is stopped so.
                    let at = self.after(Duration::from_millis(100));
                    crate::ends::trap_again();
                    job.trap(at);
                    self.wait_on().await
                }
                Order::Crash(crash) => self.crash(crash, job).await,
                Order::Hang => {
                    job.hang();
                    return Ok(self.watch(down).await);
                }
            }
        }
    }

    async fn cross(
        &mut self,
        asked: Crossing,
        down: Downs,
        job: Jobs,
        until: Instant,
    ) -> Result<(Downs, Jobs), Late> {
        let (crossed, down, job) = down.cross(job, asked, &WAKES, &self.timer, until).await?;
        match crossed {
            HasCrossed::Executors(crossed) => self.crossed.ready().await.send(crossed),
            HasCrossed::Level(entered) => self.entered.ready().await.send(entered),
        }
        Ok((down, job))
    }

    async fn window(&mut self, job: Jobs, until: Instant) -> Result<Jobs, Late> {
        doors::begin_look();
        let mine = || doors::windows(&self.on);
        let (windowed, _, job) = job.door(Part::Look, mine, &self.timer, until).await?;
        self.windowed.ready().await.send(windowed);
        Ok(job)
    }

    async fn ring(&mut self, asked: Ring, job: Jobs, until: Instant) -> Result<Jobs, Late> {
        let (rung, job) = ring(asked, job, &self.on, &self.timer, until).await?;
        self.rung.ready().await.send(rung);
        Ok(job)
    }

    async fn ring_both(
        &mut self,
        asked: RingBoth,
        job: Jobs,
        until: Instant,
    ) -> Result<Jobs, Late> {
        doors::begin_both();
        let mine = || doors::both::<0, 1>(asked, &self.on);
        let part = Part::Both(asked);
        let (hart0, Came::Half(hart1), job) = job.door(part, mine, &self.timer, until).await?
        else {
            return Err(Late);
        };
        self.both.ready().await.send(RungBoth { hart0, hart1 });
        Ok(job)
    }

    async fn stray(&mut self, which: Which, job: Jobs, until: Instant) -> Result<Jobs, Late> {
        self.stands.raise();
        let (strayed, job) = match which {
            Which::Hart0 => (stray::on_hart0(&self.on), job),
            Which::Hart1 => job.stray(&self.timer, until).await?,
        };
        self.stands.lower();
        self.strayed.ready().await.send(strayed);
        Ok(job)
    }

    async fn miss(
        &mut self,
        asked: Miss,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let cache = &mut self.cache;
        let (missed, beside) = beside.miss(asked, cache, &self.timer, until).await?;
        self.missed.ready().await.send(missed);
        Ok(beside)
    }

    async fn clock(
        &mut self,
        reads: u32,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let latch = self.clock.latch();
        let (clocked, beside) = beside
            .clock(reads, &AT_ONCE, latch, &self.timer, until)
            .await?;
        self.clocked.ready().await.send(clocked);
        Ok(beside)
    }

    async fn whole(
        &mut self,
        asked: Whole,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let (wrote, beside) = beside.whole(asked, &self.timer, until).await?;
        self.wrote.ready().await.send(wrote);
        Ok(beside)
    }

    async fn copy(
        &mut self,
        asked: Copy,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let by_whom = (&mut self.controller, &mut self.cache);
        let (copied, beside) = beside
            .copy(asked, by_whom, &AT_ONCE, &self.timer, until)
            .await?;
        self.copied.ready().await.send(copied);
        Ok(beside)
    }

    async fn walk(
        &mut self,
        asked: Walk,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let (walked, beside) = beside.walk(asked, &AT_ONCE, &self.timer, until).await?;
        self.walked.ready().await.send(walked);
        Ok(beside)
    }

    async fn wait(
        &mut self,
        asked: Wait,
        beside: Besides,
        until: Instant,
    ) -> Result<Besides, Late> {
        let (waited, beside) = beside.wait(asked, &self.timer, until).await?;
        self.waited.ready().await.send(waited);
        Ok(beside)
    }

    async fn upkeep(&mut self, asked: Upkeep) {
        let Upkeep {
            work,
            octets,
            hart0,
        } = asked;
        let kept = copies::upkeep(&mut self.cache, work, octets, hart0);
        self.kept.ready().await.send(kept);
    }

    async fn text(&mut self, asked: Text) {
        let ran =
            texts::goes(&mut self.cache, self.texts, asked).map_or(TextRan::Refused, TextRan::Ran);
        self.went.ready().await.send(ran);
    }

    async fn runs(
        &mut self,
        rounds: u32,
        serving: Serving,
        until: Instant,
    ) -> Result<Serving, Late> {
        let (ran, serving) = runs(rounds, serving, &self.timer, until).await?;
        self.ran.ready().await.send(ran);
        Ok(serving)
    }

    async fn looks(
        &mut self,
        rounds: u32,
        serving: Serving,
        until: Instant,
    ) -> Result<Serving, Late> {
        let (looked, serving) = looks(rounds, serving, &self.timer, until).await?;
        self.looked.ready().await.send(looked);
        Ok(serving)
    }

    /// End the program by `crash`. The answer goes out before it.
    async fn crash(&self, crash: Crash, job: Jobs) -> ! {
        let now = self.timer.now();
        let after = |micros| now.saturating_add(Duration::from_micros(micros));
        let (before, at) = (after(99_000), after(100_000));
        match crash {
            Crash::PanicBesideATrap { ahead_micros } => {
                job.trap(at);
                self.timer.wait_until(before).await;
                let ahead = ahead_micros.min(MOST_APART_MICROS);
                let ahead = i64::from(ahead.max(-MOST_APART_MICROS));
                let panics = 100_000_u64.saturating_add_signed(ahead.saturating_neg());
                harts::panic_at(&self.timer, after(panics))
            }
            Crash::TrapBeside { peer, stop } => {
                if peer == Peer::Computes {
                    job.hang();
                }
                if stop == Stop::Refused {
                    crate::ends::refuse_the_stop();
                }
                self.timer.wait_until(before).await;
                harts::trap(&self.timer, at)
            }
            Crash::TrapInNestedInterrupts { hart, then } => {
                if then == Then::TrapsAgain {
                    crate::ends::trap_again();
                }
                self.timer.wait_until(at).await;
                match hart {
                    Which::Hart0 => doors::trap_nested(&self.on),
                    Which::Hart1 => {
                        job.trap_nested();
                        self.wait_on().await
                    }
                }
            }
        }
    }

    /// Hold hart 1 while it computes, ring it, and say how that went.
    fn hold(&mut self, Hold { way, door }: Hold, job: Jobs) -> Name<32> {
        let asked = Ring {
            target: Which::Hart1,
            door,
            state: match way {
                Held::StalledAtRest => State::Rests,
                Held::Stalled | Held::Parked => State::Computes,
            },
            rounds: 1,
        };
        doors::begin(&asked);
        job.stand(asked);
        let Some(held) = doors::Held::wait(&self.on) else {
            return stuck();
        };
        match way {
            Held::Stalled => {
                if self.cores.stall(HART_1).is_err() {
                    return passed(Rang::NotHeld);
                }
                held.ring(door);
                let early = held.taken();
                if self.cores.run(HART_1).is_err() || early {
                    return passed(Rang::Passed);
                }
                if held.taken() {
                    passed(Rang::Later)
                } else {
                    passed(Rang::Never)
                }
            }
            Held::StalledAtRest => {
                // It says that it stands ready before it waits.
                doors::settle();
                let told = match self.cores.stall(HART_1) {
                    Ok(()) => return passed(Rang::Stalled),
                    Err(CoresError::Unconfirmed) => {
                        held.ring(door);
                        let taken = held.taken();
                        (taken, self.cores.stall(HART_1))
                    }
                    Err(CoresError::Stopped) => return passed(Rang::NotHeld),
                };
                passed(match told {
                    (true, _) => Rang::WentOn,
                    (false, Ok(())) => Rang::StalledWhenRung,
                    (false, Err(_)) => Rang::Untold,
                })
            }
            Held::Parked => {
                if self.cores.park(HART_1).is_err() {
                    return passed(Rang::NotHeld);
                }
                held.ring(door);
                passed(Rang::Passed)
            }
        }
    }

    /// Ask on until hart 1 does not answer.
    async fn watch(&mut self, mut down: Downs) -> Name<32> {
        loop {
            self.timer.wait_until(self.after(PERIOD)).await;
            match down.lives(&self.timer, self.after(LIVES)).await {
                Ok(end) => down = end,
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

/// Have one hart stand as `asked` and the other ring it.
async fn ring(
    asked: Ring,
    job: Jobs,
    on: &OnHart<0>,
    timer: &Timer<'_>,
    deadline: Instant,
) -> Result<(Rung, Jobs), Late> {
    doors::begin(&asked);
    match asked.target {
        Which::Hart1 => {
            let mine = || doors::give::<0, 1>(asked, on);
            let (rung, _, job) = job.door(Part::Stand(asked), mine, timer, deadline).await?;
            Ok((rung, job))
        }
        Which::Hart0 => {
            let mine = || doors::stand(asked, on);
            match job.door(Part::Give(asked), mine, timer, deadline).await? {
                (_, Came::Rung(rung), job) => Ok((rung, job)),
                _ => Err(Late),
            }
        }
    }
}

/// The hart that is held.
const HART_1: SecondaryHart = {
    let [hart] = Hart::SECONDARIES;
    hart
};

/// How the held hart was rung.
#[derive(Clone, Copy)]
enum Rang {
    NotHeld,
    Passed,
    Later,
    Never,
    Stalled,
    StalledWhenRung,
    WentOn,
    Untold,
}

const fn passed(how: Rang) -> Name<32> {
    const NOT: &str = NOT_HELD;
    const PASSED: &str = RUNG_PASSED;
    const LATER: &str = RUNG_LATER;
    const NEVER: &str = RUNG_NEVER;
    const AT_REST: &str = REST_STALLED;
    const WHEN_RUNG: &str = REST_STALLED_WHEN_RUNG;
    const WENT_ON: &str = REST_WENT_ON;
    const UNTOLD: &str = REST_UNTOLD;
    match how {
        Rang::NotHeld => name!(NOT; 32),
        Rang::Passed => name!(PASSED; 32),
        Rang::Later => name!(LATER; 32),
        Rang::Never => name!(NEVER; 32),
        Rang::Stalled => name!(AT_REST; 32),
        Rang::StalledWhenRung => name!(WHEN_RUNG; 32),
        Rang::WentOn => name!(WENT_ON; 32),
        Rang::Untold => name!(UNTOLD; 32),
    }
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
        let Serving {
            running,
            asking: Askings { down, job, beside },
        } = serving;
        let questions = Crossing::Executors(QUESTIONS);
        let (crossed, down, job) = down.cross(job, questions, &WAKES, timer, deadline).await?;
        let asking = Askings { down, job, beside };
        ran.wrong = ran.wrong.saturating_add(crossed.wrong());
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
    windowing: WakingSpscReceiver<'static, Windowed, 1, Notify, Notify>,
    ringing: WakingSpscReceiver<'static, Rung, 1, Notify, Notify>,
    both_ring: WakingSpscReceiver<'static, RungBoth, 1, Notify, Notify>,
    entering: WakingSpscReceiver<'static, Entered, 1, Notify, Notify>,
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
    going: WakingSpscReceiver<'static, TextRan, 1, Notify, Notify>,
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
        self.order
            .ready()
            .await
            .send(Order::Cross(Crossing::Executors(rounds)));
        back(&mut self.crossing).await
    }

    async fn window(&mut self, _: Window) -> Windowed {
        self.order.ready().await.send(Order::Window);
        back(&mut self.windowing).await
    }

    async fn ring(&mut self, asked: Ring) -> Rung {
        self.order.ready().await.send(Order::Ring(asked));
        back(&mut self.ringing).await
    }

    async fn ring_both(&mut self, asked: RingBoth) -> RungBoth {
        self.order.ready().await.send(Order::RingBoth(asked));
        back(&mut self.both_ring).await
    }

    async fn hold(&mut self, asked: Hold) -> Holding {
        self.order.ready().await.send(Order::Hold(asked));
        Holding
    }

    async fn level(&mut self, Level { rounds }: Level) -> Entered {
        self.order
            .ready()
            .await
            .send(Order::Cross(Crossing::Level(rounds)));
        back(&mut self.entering).await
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

    async fn text(&mut self, asked: Text) -> TextRan {
        self.order.ready().await.send(Order::Text(asked));
        back(&mut self.going).await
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

    async fn crash(&mut self, asked: Crash) -> Crashing {
        self.order.ready().await.send(Order::Crash(asked));
        Crashing
    }

    async fn hang(&mut self, _: Hang) -> Hanging {
        self.order.ready().await.send(Order::Hang);
        Hanging
    }
}
