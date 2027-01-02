//! The image: a staged boot and hart 0's executor with one future, the HIL agent's, which has the
//! sleeper too: between two lives of the console it takes the chip to sleep.

use core::{
    convert::Infallible,
    sync::atomic::{AtomicBool, Ordering::SeqCst},
};

use embassy_futures::select::{Either, select};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_light_sleep::{
    self as service, AskBoth, AskRecord, AskRest, Both, BothDid, Going, LEAVES_MS, Request, Rest,
    Sleep,
};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::secondary::Wake1;
use oer_soc_espressif_esp32s31_composition::{
    console::{self, Device},
    platform::Entropy,
    start::{Alarm0, Chip, First, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, holder, node};
use oer_soc_espressif_esp32s31_sleep::{Psram, words::SleepRegisters};
use oer_soc_espressif_family_platform_executor::{Root, Waits};

use crate::{
    late::{self, Late},
    rest::{Asked, By, Owners, Pattern, starve},
    second,
    voltage::Voltage,
};

/// The share of the clocks that the voltage's loop runs from.
pub type VoltageShare = Share<node::Reference160, holder::Voltage>;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = console::Part => console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// An alarm beside the executor's, for a sleep that it falls due in.
    late: LateAlarm = late::Part => late::came, line 43, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
    alarm1: Alarm1Token = second::Part => second::Part::enter, line 42, context app, hart 1, Hardware;
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// Both ends are on hart 0, in the thread: neither interrupts the other.
type Notify = AtomicWaker;
/// What the console is taken off USB for.
#[derive(Clone, Copy)]
enum Ask {
    Sleep(Sleep),
    Rest(Rest),
    Both(Both),
}

/// What the host asked, on its way from the agent to the future that has the console's device.
type Asks = WakingSpscQueue<Ask, 1, Notify, Notify>;
static ASKS: Place<Next<First>, Asks> = Place::new(WakingSpscQueue::new());
static PATTERN: Place<Next<Next<First>>, Pattern> = Place::new([0; service::PATTERN_WORDS]);

/// The rights after the image's own places: hart 1's.
type Orders = Next<Next<Next<First>>>;
pub type Still = Next<Next<Orders>>;
static ORDERS: Place<Orders, second::Queue<second::Order>> = Place::new(WakingSpscQueue::new());
static TOLD: Place<Next<Orders>, second::Queue<second::Told>> = Place::new(WakingSpscQueue::new());
static WORDS: Place<Next<Still>, second::Words> = Place::new([0; second::WORDS]);

oer_soc_espressif_esp32s31_composition::second!(pub Second: second::Lent => second::run, table InterruptTable);
oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        wake,
        console_usb,
        alarm,
        late,
        alarm1,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (clocks, shares) = chip.clocks.running();
    let device = console::device(hart.router(), chip.console, console_usb, shares.console);
    let late = hart.router().bind(
        late,
        late::Part {
            alarm: time.alarm1.interrupt,
            clock: time.clock,
        },
    );
    late.open_for_good(&hart.on_hart());
    let mut watchdog = chip.watchdogs.rtc;
    // A sleep that nothing ends is ended by it.
    watchdog.count_in_sleep();
    let (writer, rights) = chip.rights.next();
    let (asks, rights) = rights.next();
    let (pattern, rights) = rights.next();
    let (orders, rights) = rights.next();
    let (told, rights) = rights.next();
    let (still, rights) = rights.next();
    let (words, _rights) = rights.next();
    let (orders, ordered) = ORDERS.take(orders).split();
    let (tells, told) = TOLD.take(told).split();
    let (rester, holder) = second::STILL.take(still).into_mut().split();
    let alarm1 = hart1.alarm(time.clock, alarm1, time.alarm2);
    // It serves for the program's life.
    drop(hart1.run(second::Lent {
        alarm: alarm1,
        rester,
        clock: time.clock,
        orders: ordered,
        told: tells,
        words: WORDS.take(words),
    }));
    let pattern = PATTERN.take(pattern);
    let (ask, mut asked) = ASKS.take(asks).split();
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let mut host = Host {
        boot,
        last,
        writer: WRITER.take(writer),
        asking: Asking { ask },
        by: By {
            registers: SleepRegisters::new(chip.sleep.state, chip.sleep.control, chip.sleep.timer),
            slow_clock: chip.slow_clock,
            timer_group: chip.timg0_alarm,
            holder,
            orders,
            told,
            answer: Duration::ZERO,
            enables: time.enables,
            late: Late {
                target: time.alarm1.target,
                clock: time.clock,
            },
        },
    };
    let owners = Owners {
        clocks,
        flash: shares.flash,
        radio: shares.radio,
        crypto: shares.crypto,
        parts: chip.radio,
        voltage: Voltage {
            parts: chip.core_voltage,
            share: shares.voltage,
        },
        psram: Psram::of(chip.psram),
        cache: chip.cache,
        cores: chip.cores,
    };
    pinned!(
        host = async {
            match served(
                device, &on_hart, &mut host, owners, pattern, &mut asked, &timer,
            )
            .await {}
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        watchdog,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(host),
    )
}

/// What the one future serves the host with.
struct Host {
    boot: u64,
    last: Last,
    writer: &'static mut Writer,
    asking: Asking,
    by: By,
}

/// Serve the host over the console; as it asks for a sleep, take the console off USB, sleep, and
/// put it back: the guard's end is the one, and the next [`Device::on`] the other.
async fn served(
    mut device: Device<ConsoleUsb>,
    hart: &OnHart<0>,
    host: &mut Host,
    mut owners: Owners,
    pattern: &mut Pattern,
    asked: &mut WakingSpscReceiver<'static, Ask, 1, Notify, Notify>,
    timer: &Timer<'_>,
) -> ! {
    let mut behind_a_turn = false;
    loop {
        // The guard ends with this block.
        let ask = {
            let mut console = device.on(hart, timer).await;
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
                    // A console that does not come back behind a sleep tells nobody of it: the watchdog ends the
                    // program then, and the next start has the record.
                    let first = select(waited(timer, UNHEARD), received(asked)).await;
                    let ask = match first {
                        Either::Second(ask) => ask,
                        Either::First(()) => {
                            if behind_a_turn && !HEARD.load(SeqCst) {
                                starve(timer);
                            }
                            received(asked).await
                        }
                    };
                    waited(timer, LEAVES).await;
                    ask
                }
            );
            // The agent waits for the host's next request by then: a read let go has taken
            // nothing.
            let Either::Second(ask) = select(serve, leave).await;
            ask
        };
        // The host sees the device go before anything else stops.
        waited(timer, GONE).await;
        let asked = match ask {
            Ask::Sleep(sleep) => Asked::Sleep(sleep, &mut host.by),
            Ask::Rest(rest) => Asked::Rest(rest),
            Ask::Both(both) => Asked::Both(both, &mut host.by),
        };
        let (at_rest, clock) = device.rest();
        let (back, clock) = owners.turns(clock, pattern, asked, timer).await;
        owners = back;
        device = at_rest.sharing(clock);
        HEARD.store(false, SeqCst);
        behind_a_turn = true;
    }
}

/// Whether the host asked for a record since the last turn: the commander and the console's future are one
/// task's.
static HEARD: AtomicBool = AtomicBool::new(false);
/// How long the host has to ask for the record of a turn, from the console's return on.
const UNHEARD: Duration = Duration::from_millis(30_000);

/// The time an answer has to leave.
const LEAVES: Duration = Duration::from_millis(LEAVES_MS);
/// How long the console is off USB before the first sleep.
const GONE: Duration = Duration::from_millis(500);

async fn waited(timer: &Timer<'_>, time: Duration) {
    if let Some(until) = timer.now().checked_add(time) {
        timer.wait_until(until).await;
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

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the sleeps.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// What the console answers at once: nothing; every request is a command.
struct Observing;
impl service::Observer for Observing {}

/// The agent's end of what the host asks.
struct Asking {
    ask: WakingSpscSender<'static, Ask, 1, Notify, Notify>,
}

impl service::Commander for Asking {
    async fn sleep(&mut self, sleep: Sleep) -> Going {
        self.ask.ready().await.send(Ask::Sleep(sleep));
        Going
    }

    async fn ask_record(&mut self, _: AskRecord) -> service::Record {
        HEARD.store(true, SeqCst);
        crate::record::last()
    }

    async fn rest(&mut self, rest: Rest) -> Going {
        self.ask.ready().await.send(Ask::Rest(rest));
        Going
    }

    async fn both(&mut self, both: Both) -> Going {
        self.ask.ready().await.send(Ask::Both(both));
        Going
    }

    async fn ask_both(&mut self, _: AskBoth) -> BothDid {
        HEARD.store(true, SeqCst);
        crate::both::last()
    }

    async fn ask_rest(&mut self, _: AskRest) -> service::Rested {
        HEARD.store(true, SeqCst);
        crate::rest::last()
    }
}
