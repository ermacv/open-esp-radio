//! The image: a staged boot and hart 0's executor with two futures, the HIL agent and
//! the one that ends the program. The second has the owner of the cores, by which a
//! program restarts the chip or ends by a fault of its own.

use core::convert::Infallible;

use embassy_futures::select::{Either, select};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_last_boot::{
    self as service, AskBaseband, AskBrownout, AskConsole, AskGates, AskHarts, AskSeen, AskStart,
    BasebandRecord, CAUSES, End, Ending, FAULT, Failure, Gate, Gates, HartsClock, LOAD_ANSWERED,
    LeaveUsb, Leaving, REFUSED, ReadBaseband, Request, SayWell, Shut, Shutting, Started,
    TurnBaseband, Turning, Way,
};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _, counted_at};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::brownout::{self, BrownoutDetector, BrownoutOn};
use oer_soc_espressif_esp32s31_composition::console::{self, ConsoleClock, Device};
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    start::{
        Alarm0, Chip, First, Last, StartFault, Time, Timer, Wake0, Well, program_fault,
        restart_chip,
    },
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        software_interrupt::{FromCpu2, FromCpu2Irq},
        system_timer::SystimerAlarm0,
        usb_serial_jtag::Found,
    },
    system::{cores::Cores, platform::Port},
};
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::{Root, Waits};
use oer_soc_espressif_family_platform_runtime::{Handoff, name};
use oer_soc_espressif_family_starts::words::{checked, read};

use crate::gates::{Owners, TOLD, Told};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = console::Part => console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// The interrupt whose handler traps.
    trap: TrapLine = FromCpu2Irq => trap_here, line 43, context app, hart 0, Hardware;
}

/// It traps: nothing else raises its line.
fn trap_here(_: &mut FromCpu2Irq) -> Leaves {
    oer_portable_machine_riscv::illegal_instruction()
}

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// How many more starts refuse, as the host asked the program before them, with
    /// [`REFUSE`] above it: another image may have left a checked word of its own here.
    static ASKED: [u32; 2];
}
/// What tells a count of [`ASKED`]'s from any other word: its upper half.
const REFUSE: u32 = 0x7265 << 16;
/// The words of [`ASKED`] by which the next start fails at its first line.
const PANIC: u32 = 0x7061 << 16;
const TRAP: u32 = 0x7472 << 16;
oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The starts since then, and the cause of each as it read it, as many as have a place.
    static CAME: [u32; 1 + CAUSES];
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// What the host asked, on its way to the future that ends the program.
type Asks = WakingSpscQueue<Way, 1, Notify, Notify>;
/// How a wait of either end is told: both run on hart 0.
type Notify = AtomicWaker;
static ASKS: Place<Next<First>, Asks> = Place::new(WakingSpscQueue::new());
/// What the host asked of the console, on its way to the future that has its device.
type LeaveAsks = WakingSpscQueue<Leave, 1, Notify, Notify>;
static LEAVES_USB: Place<Next<Next<First>>, LeaveAsks> = Place::new(WakingSpscQueue::new());

/// What the host asked of the clocks, on its way to the future that owns the gates.
type GateAsks = WakingSpscQueue<Turn, 1, Notify, Notify>;
static GATES: Place<Next<Next<Next<First>>>, GateAsks> = Place::new(WakingSpscQueue::new());
/// The right to the place of what that future and the console's tell each other.
pub type OfTold = Next<Next<Next<Next<First>>>>;
/// The console's share of its PLL, on its way to that future while the console is off, and on its way back.
type Lends = WakingSpscQueue<ConsoleClock, 1, Notify, Notify>;
static LENT: Place<Next<OfTold>, Lends> = Place::new(WakingSpscQueue::new());
static GIVEN_BACK: Place<Next<Next<OfTold>>, Lends> = Place::new(WakingSpscQueue::new());

/// What the future with the gates is asked for.
#[derive(Clone, Copy)]
enum Turn {
    Shut(Gate),
    /// The 480 MHz PLL off and back.
    Baseband,
    /// Its words read alone.
    ReadBaseband,
}

/// How long the console is off USB.
#[derive(Clone, Copy)]
enum Leave {
    /// It is put back at once.
    ComeBack,
    /// For the rest of the program.
    ForGood,
    /// Until its PLL was off and is back.
    WithThePll,
}

oer_soc_espressif_family_platform_runtime::entry!(entered, Port, ends = crate::ends::Twice);

/// The program, as `start::entry!` enters any: the fatal paths alone go over the probe's platform.
fn entered(handoff: Handoff<Port>) -> ! {
    main(Chip::received(handoff))
}

fn main(chip: Chip) -> ! {
    fail_if_asked();
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good, or refuse as the last program was asked.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let causes = came(last.cause().code().to_u8());
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    if asked_to_refuse() {
        const REASON: &str = REFUSED;
        return Err(name!(REASON; 32).into());
    }
    let Interrupts {
        wake,
        console_usb,
        alarm,
        trap,
    } = irq;
    let brownout = switched(chip.brownout);
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let started = Started {
        after_micros: counted_at(time.clock.now())
            .and_then(|counted| u32::try_from(counted.as_micros()).ok())
            .unwrap_or(u32::MAX),
        causes,
    };
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (clocks, shares) = chip.clocks.running();
    let device = console::device(hart.router(), chip.console, console_usb, shares.console);
    let (writer, rights) = chip.rights.next();
    let (asks, rights) = rights.next();
    let (leaves, rights) = rights.next();
    let (gates, rights) = rights.next();
    let (told, rights) = rights.next();
    let (lent, rights) = rights.next();
    let (given_back, _rights) = rights.next();
    let (lend, mut lent) = LENT.take(lent).split();
    let (mut give_back, given_back) = GIVEN_BACK.take(given_back).split();
    let told: &Told = TOLD.take(told);
    let (shut, mut to_shut) = GATES.take(gates).split();
    let (ask, asked) = ASKS.take(asks).split();
    let (leave, mut left) = LEAVES_USB.take(leaves).split();
    let asking = Asking {
        ask,
        leave,
        shut,
        told,
        well: hart.well(),
        started,
        brownout,
        console: service::Console {
            on: 0,
            found: service::Found::AsWanted,
        },
    };
    let timer = own.timer();
    let gates_timer = own.timer();
    let owners = Owners {
        clocks,
        radio: shares.radio,
        voltage: shares.voltage,
        core_voltage: chip.core_voltage,
        crypto: chip.crypto_clocks.sharing(shares.crypto),
        monitor: chip.monitor_clock,
        parts: chip.radio,
        flash_share: shares.flash,
        flash: crate::flash::driver(chip.flash),
        cache: chip.cache,
    };
    pinned!(
        gates = async {
            let mut owners = owners;
            owners.tell(told, None);
            owners.tell_harts(told, None, &gates_timer);
            loop {
                match received(&mut to_shut).await {
                    Turn::Shut(gate) => {
                        settled(&gates_timer).await;
                        owners = owners.shut(gate, told, &gates_timer).await;
                    }
                    Turn::ReadBaseband => owners.read_baseband(&gates_timer),
                    Turn::Baseband => {
                        let console;
                        (owners, console) = owners
                            .turn_baseband(received(&mut lent), told, &gates_timer)
                            .await;
                        give_back.ready().await.send(console);
                        crate::gates::alone(told, &gates_timer).await;
                        crate::baseband::heard();
                    }
                }
            }
        }
    );
    let on_hart = hart.on_hart();
    let mut host = Host {
        boot,
        last,
        writer: WRITER.take(writer),
        asking,
    };
    pinned!(
        host = async {
            let pll = PllAway { lend, given_back };
            match served(device, &on_hart, &mut host, &mut left, pll, &timer).await {}
        }
    );
    let lines = chip.software_interrupts;
    // Its word outlives a software reset (`HW_S31_SOFTWARE_LINE_OUTLIVES_RESET_20261224`):
    // raised by the last program, it would trap this one too.
    lines.line2.lower();
    hart.router()
        .bind(trap, lines.irq2)
        .open_for_good(&hart.on_hart());
    pinned!(end = async { end(asked, timer, chip.cores, lines.line2).await });
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        ((Root::new(host), Root::new(end)), Root::new(gates)),
    )
}

/// The brownout detector as the start gave it, off, and on again, as it stays.
fn switched(running: BrownoutOn) -> service::Brownout {
    let read = |detector: &BrownoutDetector| {
        if detector.found(brownout::SETTINGS) == brownout::Found::AsWanted {
            service::Detector::On
        } else if detector.mode0() == brownout::OFF && !detector.armed() {
            service::Detector::Off
        } else {
            service::Detector::Neither
        }
    };
    let started = read(running.detector());
    let detector = brownout::off(running);
    let off = read(&detector);
    let running = brownout::on(detector);
    let on = read(running.detector());
    service::Brownout { started, off, on }
}

/// What the console's future serves the host with.
struct Host {
    boot: u64,
    last: Last,
    writer: &'static mut Writer,
    asking: Asking,
}

/// The console's ends of the way by which its share of the PLL goes and comes back.
struct PllAway {
    lend: WakingSpscSender<'static, ConsoleClock, 1, Notify, Notify>,
    given_back: WakingSpscReceiver<'static, ConsoleClock, 1, Notify, Notify>,
}

/// Serve the host over the console, which is taken off USB and put back as the host asks: its
/// guard's end is the one, and the next [`Device::on`] the other.
async fn served(
    mut device: Device<ConsoleUsb>,
    hart: &OnHart<0>,
    host: &mut Host,
    left: &mut WakingSpscReceiver<'static, Leave, 1, Notify, Notify>,
    mut pll: PllAway,
    timer: &Timer<'_>,
) -> ! {
    loop {
        // The guard ends with this block.
        let leave = {
            let mut console = device.on(hart, timer).await;
            host.asking.console.on = host.asking.console.on.saturating_add(1);
            host.asking.console.found = match console.found() {
                Found::AsWanted => service::Found::AsWanted,
                Found::Differs => service::Found::SetUp,
            };
            let mut observer = Observing;
            let mut lanes = oer_hil_agent::lanes::Lanes::none();
            pinned!(
                serve = oer_hil_agent::serve::<Request, _, _>(
                    console.stream(),
                    host.boot,
                    (&host.last, timer),
                    IMAGE,
                    Mount {
                        writer: &mut *host.writer,
                        observer: &mut observer,
                        commander: &mut host.asking,
                        lanes: &mut lanes
                    },
                )
            );
            pinned!(
                leave = async {
                    let leave = received(left).await;
                    settled(timer).await;
                    leave
                }
            );
            // The agent waits for the host's next request by then: a read let go has taken
            // nothing.
            let Either::Second(leave) = select(serve, leave).await;
            leave
        };
        match leave {
            Leave::ComeBack => {}
            Leave::ForGood => core::future::pending().await,
            Leave::WithThePll => {
                let (rest, clock) = device.rest();
                pll.lend.ready().await.send(clock);
                device = rest.sharing(received(&mut pll.given_back).await);
            }
        }
    }
}

/// The next of what was asked.
async fn received<T>(asked: &mut WakingSpscReceiver<'static, T, 1, Notify, Notify>) -> T {
    loop {
        if let Some(asked) = asked.try_receive() {
            return asked;
        }
        asked.ready().await;
    }
}

/// The time an answer has to leave.
async fn settled(timer: &Timer<'_>) {
    if let Some(left) = timer.now().checked_add(LEAVES) {
        timer.wait_until(left).await;
    }
}

/// End here, before anything is taken over, if the program before was asked that this one does.
/// It is asked once.
fn fail_if_asked() {
    let asked = {
        let Some(mut asked) = ASKED.try_lock() else {
            return;
        };
        let word = read(*asked);
        if matches!(word, Some(PANIC | TRAP)) {
            *asked = [0; 2];
        }
        word
    };
    match asked {
        #[expect(clippy::panic, reason = "a panic is what is asked, to see it told")]
        Some(PANIC) => panic!("asked to panic"),
        Some(TRAP) => oer_portable_machine_riscv::illegal_instruction(),
        Some(_) | None => {}
    }
}

/// Whether a program before was asked that this start refuses. It is asked once: one refusal
/// fewer is left.
fn asked_to_refuse() -> bool {
    let Some(mut asked) = ASKED.try_lock() else {
        return false;
    };
    let left = read(*asked)
        .and_then(|asked| asked.checked_sub(REFUSE))
        .filter(|asked| (1..=u32::from(u16::MAX)).contains(asked));
    *asked = left.map_or([0; 2], |left| {
        checked(REFUSE.wrapping_add(left.wrapping_sub(1)))
    });
    left.is_some()
}

/// Keep the `cause` of this start after those of the starts before it, and give them all.
fn came(cause: u8) -> [u8; CAUSES] {
    let Some(mut came) = CAME.try_lock() else {
        return [0; CAUSES];
    };
    let [starts, causes @ ..] = &mut *came;
    if let Some(place) = causes.get_mut(*starts as usize) {
        *place = cause.into();
    }
    *starts = starts.saturating_add(1);
    // Each is a cause, but where the memory held none: that is seen by its first word.
    causes.map(|cause| cause.to_le_bytes()[0])
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the ends.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Program,
};

/// What the console answers at once: nothing; every request is a command.
struct Observing;
impl service::Observer for Observing {}

/// The host's end of what it asks.
struct Asking {
    ask: WakingSpscSender<'static, Way, 1, Notify, Notify>,
    leave: WakingSpscSender<'static, Leave, 1, Notify, Notify>,
    shut: WakingSpscSender<'static, Turn, 1, Notify, Notify>,
    told: &'static Told,
    well: Well,
    started: Started,
    brownout: service::Brownout,
    console: service::Console,
}

impl service::Commander for Asking {
    async fn ask_start(&mut self, _: AskStart) -> Started {
        self.started
    }

    async fn end(&mut self, End(way): End) -> Ending {
        if way == Way::RestartWithoutConsole {
            self.leave.ready().await.send(Leave::ForGood);
        }
        self.ask.ready().await.send(way);
        Ending
    }

    async fn leave_usb(&mut self, _: LeaveUsb) -> Leaving {
        self.leave.ready().await.send(Leave::ComeBack);
        Leaving
    }

    async fn ask_console(&mut self, _: AskConsole) -> service::Console {
        self.console
    }

    async fn ask_brownout(&mut self, _: AskBrownout) -> service::Brownout {
        self.brownout
    }

    async fn shut(&mut self, Shut(gate): Shut) -> Shutting {
        self.shut.ready().await.send(Turn::Shut(gate));
        Shutting
    }

    async fn ask_gates(&mut self, _: AskGates) -> Gates {
        self.told.heard()
    }

    async fn ask_harts(&mut self, _: AskHarts) -> HartsClock {
        self.told.harts.read()
    }

    async fn turn_baseband(&mut self, _: TurnBaseband) -> Turning {
        self.shut.ready().await.send(Turn::Baseband);
        self.leave.ready().await.send(Leave::WithThePll);
        Turning
    }

    async fn ask_seen(&mut self, _: AskSeen) -> service::Seen {
        service::Seen(oer_soc_espressif_family_platform_runtime::starts::seen())
    }

    async fn read_baseband(&mut self, _: ReadBaseband) -> Turning {
        self.shut.ready().await.send(Turn::ReadBaseband);
        Turning
    }

    async fn ask_baseband(&mut self, _: AskBaseband) -> BasebandRecord {
        self.told.heard();
        crate::baseband::record()
    }

    async fn say_well(&mut self, _: SayWell) -> service::Well {
        self.well.said();
        service::Well
    }
}

/// How long an answer has to leave before the program ends.
const LEAVES: Duration = Duration::from_millis(200);

/// More calls than the stack has octets.
const DEEPEST: u32 = 1 << 20;

/// Call itself until something stops it. What it adds behind the call keeps each frame.
#[inline(never)]
fn go_down(depth: u32) -> u32 {
    let below = if core::hint::black_box(depth) < DEEPEST {
        go_down(depth.wrapping_add(1))
    } else {
        0
    };
    below.wrapping_add(core::hint::black_box(depth))
}

/// End the program in the way the host asks.
async fn end(
    mut asked: WakingSpscReceiver<'static, Way, 1, Notify, Notify>,
    timer: Timer<'_>,
    cores: Cores,
    trap: FromCpu2,
) -> ! {
    let way = received(&mut asked).await;
    settled(&timer).await;
    if way == Way::RestartWithoutConsole {
        // The console's future waited as long as this one, and leaves now.
        settled(&timer).await;
    }
    match way {
        Way::RefusedStarts(starts) => {
            if let Some(mut asked) = ASKED.try_lock() {
                *asked = checked(REFUSE.wrapping_add(starts.into()));
            }
            if let Some(mut came) = CAME.try_lock() {
                *came = [0; 1 + CAUSES];
            }
            restart_chip(cores)
        }
        Way::AtTheFirstLine(failure) => {
            if let Some(mut asked) = ASKED.try_lock() {
                *asked = checked(match failure {
                    Failure::Panic => PANIC,
                    Failure::Exception => TRAP,
                });
            }
            restart_chip(cores)
        }
        Way::Trapped => oer_portable_machine_riscv::illegal_instruction(),
        Way::TrappedTwice => {
            crate::ends::trap_again();
            oer_portable_machine_riscv::illegal_instruction()
        }
        Way::TrappedInAnInterrupt => loop {
            trap.raise();
        },
        Way::OverStack => {
            core::hint::black_box(go_down(0));
            // The stack held all its calls: the host is told so by the wrong end.
            restart_chip(cores)
        }
        Way::Starved => loop {
            // It reads the time and gives the hart to nobody: the watchdog ends it.
            let _ = timer.now();
        },
        Way::Fault => {
            const REASON: &str = FAULT;
            program_fault(cores, name!(REASON; 32))
        }
        Way::Restart | Way::RestartWithoutConsole => restart_chip(cores),
        Way::PsramHalfSleep | Way::PsramCut => {
            use oer_soc_espressif_family_starts::stage::BootStage;
            oer_soc_espressif_family_platform_runtime::boot_stage::ask(if way == Way::PsramCut {
                BootStage::PsramCutAsked
            } else {
                BootStage::PsramSleepAsked
            });
            restart_chip(cores)
        }
        Way::Unmapped(window) => {
            const REASON: &str = LOAD_ANSWERED;
            crate::unmapped::load(window);
            program_fault(cores, name!(REASON; 32))
        }
    }
}
