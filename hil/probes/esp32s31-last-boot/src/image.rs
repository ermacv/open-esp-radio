//! The image: a staged boot and hart 0's executor with two futures, the HIL agent and
//! the one that ends the program. The second has the owner of the cores, by which a
//! program restarts the chip or ends by a fault of its own.

use core::{
    convert::Infallible,
    pin::pin,
    sync::atomic::{AtomicBool, Ordering},
};

use oer_hil_agent::{Mount, Writer};
use oer_hil_services_last_boot::{
    self as service, End, Ending, FAULT, LOAD_ANSWERED, REFUSED, Request, SayWell, Way,
};
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place};
use oer_portable_records_diagnostics::name;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    start::{
        Beside, Chip, Claim, Controller, First, Hart0Tasks, Observe, StartFault, Stopped, Timer,
        TrapFrame, Well, program_fault, restart_chip,
    },
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        software_interrupt::{FromCpu0Irq, FromCpu2, FromCpu2Irq},
        system_timer::SystimerAlarm0,
        usb_serial_jtag::ConsoleInterrupt,
    },
    system::cores::Cores,
};
use oer_soc_espressif_family_contracts_layout::starts::{checked, read};
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::Root;

use crate::usb;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    /// The interrupt whose handler traps.
    trap: TrapLine = FromCpu2Irq => trap_here, line 43, context app, hart 0, Hardware;
}

/// It traps: nothing else raises its line.
fn trap_here(_: &mut FromCpu2Irq) -> Leaves {
    oer_portable_machine_riscv::illegal_instruction()
}

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// Whether the next start refuses, as the host asked the program before it.
    static ASKED: [u32; 2];
}
/// [`ASKED`]'s word for it.
const REFUSE: u32 = 0x7265_6675;

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// What the host asked, on its way to the future that ends the program.
type Asks = WakingSpscQueue<Way, 1, Notify, Notify>;
/// How a wait of either end is told: both run on hart 0.
type Notify = AtomicWaker;
static ASKS: Place<Next<First>, Asks> = Place::new(WakingSpscQueue::new());

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Whether the next exception's hook raises another.
    static AGAIN: AtomicBool = AtomicBool::new(false), in critical_data "last_boot";
}

/// What this program observes of its own exception: the interrupt controller's words, after
/// which it may raise another inside the handler.
struct Twice;

impl Observe for Twice {
    #[inline(always)]
    fn exception(
        claim: &Claim<'_>,
        frame: &TrapFrame,
        stop: Stopped<'_, '_>,
        beside: &mut Beside<'_>,
    ) {
        Controller::exception(claim, frame, stop, beside);
        // ORDERING: Relaxed: this hart stored it before the exception.
        if AGAIN.load(Ordering::Relaxed) {
            // The second exception at an address of its own: a load past the PSRAM.
            #[allow(unsafe_code)]
            // SAFETY: no attribute of the hart admits the access, which faults.
            let word = unsafe { (0x53ff_f5a8 as *const u32).read_volatile() };
            core::hint::black_box(word);
        }
    }
}

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip<Twice>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good, or refuse as the last program was asked.
fn start(chip: Chip<Twice>) -> Result<Infallible, StartFault> {
    let saved = {
        // SAFETY: two words of SRAM that nobody writes now, the bus monitor's record of a
        // lock-up, which is read only, and each hart's reset control, whose bit 31 lets a
        // lock-up reset it: no memory rests on them, and their owner is not made yet.
        #[allow(unsafe_code)]
        unsafe {
            let read = |at: usize| (at as *const u32).read_volatile();
            let mut words = [0_u32; 32];
            for (at, word) in words.iter_mut().enumerate().take(20) {
                *word = match at {
                    0..2 => read(0x2f07_fff8 + 4 * at),
                    2..10 => read(0x2d00_2068 + 4 * (at - 2)),
                    10..18 => read(0x2d00_20f0 + 4 * (at - 10)),
                    _ => read(0x2070_103c + 4 * (at - 18)),
                };
            }
            for control in [0x2070_103c, 0x2070_1040] {
                (control as *mut u32).write_volatile(read(control) & !(1 << 31));
            }
            for (at, word) in words.iter_mut().enumerate().skip(20).take(6) {
                *word = match at {
                    20 => read(0x2d00_2000),
                    21 => read(0x2d00_2088),
                    22 => read(0x2d00_2044),
                    23 => read(0x2d00_20cc),
                    24 => read(0x2058_7048),
                    _ => read(0x2d00_2060),
                };
            }
            words
        }
    };
    let last = chip.last();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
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
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm0)?;
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) =
        usb::open(&hart.on_hart(), hart.router(), console_usb).map_err(|error| error.reason())?;
    let (writer, rights) = chip.rights.next();
    let (asks, _rights) = rights.next();
    let (ask, asked) = ASKS.take(asks).split();
    let mut asking = Asking {
        ask,
        well: hart.well(),
        saved,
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
            commander: &mut asking,
        },
    ));
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    let host = pin!(async {
        serve.await;
    });
    let lines = chip.software_interrupts;
    // Its word outlives a software reset (`HW_S31_SOFTWARE_LINE_OUTLIVES_RESET_20261224`):
    // raised by the last program, it would trap this one too.
    lines.line2.lower();
    hart.router()
        .bind(trap, lines.irq2)
        .open_for_good(&hart.on_hart());
    let end = pin!(async { end(asked, time.timer(), chip.cores, lines.line2).await });
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), Root::new(end)),
    )
}

/// Whether the last program was asked that this start refuses. It is asked once.
fn asked_to_refuse() -> bool {
    ASKED
        .try_lock()
        .is_some_and(|mut asked| read(core::mem::take(&mut *asked)) == Some(REFUSE))
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the ends.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// What the console answers at once: nothing; every request is a command.
struct Observing;
impl service::Observer for Observing {}

/// The host's end of what it asks.
struct Asking {
    ask: WakingSpscSender<'static, Way, 1, Notify, Notify>,
    well: Well,
    saved: [u32; 32],
}

impl service::Commander for Asking {
    async fn end(&mut self, End(way): End) -> Ending {
        self.ask.ready().await.send(way);
        Ending
    }

    async fn ask_saved(&mut self, _: service::AskSaved) -> service::Saved {
        service::Saved(self.saved)
    }

    async fn say_well(&mut self, _: SayWell) -> service::Well {
        self.well.said();
        service::Well
    }
}

/// How long an answer has to leave before the program ends.
const LEAVES: Duration = Duration::from_millis(200);

/// End the program in the way the host asks.
async fn end(
    mut asked: WakingSpscReceiver<'static, Way, 1, Notify, Notify>,
    timer: Timer<'_>,
    cores: Cores,
    trap: FromCpu2,
) -> ! {
    let way = loop {
        if let Some(way) = asked.try_receive() {
            break way;
        }
        asked.ready().await;
    };
    if let Some(left) = timer.now().checked_add(LEAVES) {
        timer.wait_until(left).await;
    }
    match way {
        Way::RefusedStart => {
            if let Some(mut asked) = ASKED.try_lock() {
                *asked = checked(REFUSE);
            }
            restart_chip(cores)
        }
        Way::Trapped => oer_portable_machine_riscv::illegal_instruction(),
        Way::TrappedTwice => {
            // ORDERING: Relaxed: the handler that reads it runs on this hart.
            AGAIN.store(true, Ordering::Relaxed);
            oer_portable_machine_riscv::illegal_instruction()
        }
        Way::TrappedInAnInterrupt => loop {
            trap.raise();
        },
        Way::Starved => loop {
            // It reads the time and gives the hart to nobody: the watchdog ends it.
            let _ = timer.now();
        },
        Way::Fault => {
            const REASON: &str = FAULT;
            program_fault(cores, name!(REASON; 32))
        }
        Way::Restart => restart_chip(cores),
        Way::Unmapped(window) => {
            const REASON: &str = LOAD_ANSWERED;
            crate::unmapped::load(window);
            program_fault(cores, name!(REASON; 32))
        }
    }
}
