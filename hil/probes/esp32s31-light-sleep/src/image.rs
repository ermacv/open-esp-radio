//! The image: a staged boot and hart 0's executor with one future, the HIL agent's, which has the
//! sleeper too: between two lives of the console it takes the chip to sleep.

use core::convert::Infallible;

use embassy_futures::select::{Either, select};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_light_sleep::{self as service, AskRecord, Going, LEAVES_MS, Request, Sleep};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{
    AtomicWaker, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::{
    console::{self, Device},
    platform::Entropy,
    start::{Alarm0, Chip, First, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, holder, node};
use oer_soc_espressif_family_platform_executor::{Root, Waits};
use oer_soc_espressif_family_platform_runtime::{name, starts};

use crate::{asleep::Sleeper, record::Kept, voltage::Voltage};

/// The share of the clocks that the voltage's loop runs from.
pub type VoltageShare = Share<node::Reference160, holder::Voltage>;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = console::Part => console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
}

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// Both ends are on hart 0, in the thread: neither interrupts the other.
type Notify = AtomicWaker;
/// What the host asked, on its way from the agent to the future that has the console's device.
type Asks = WakingSpscQueue<Sleep, 1, Notify, Notify>;
static ASKS: Place<Next<First>, Asks> = Place::new(WakingSpscQueue::new());

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        wake,
        console_usb,
        alarm,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (_clocks, shares) = chip.clocks.running();
    let device = console::device(hart.router(), chip.console, console_usb, shares.console);
    let Some(sleeper) = Sleeper::new(chip.sleep, starts::slow_clock()) else {
        return Err(name!("no-slow-clock"; 32).into());
    };
    let mut watchdog = chip.watchdogs.rtc;
    // A sleep that nothing ends is ended by it.
    watchdog.count_in_sleep();
    let (writer, rights) = chip.rights.next();
    let (asks, _rights) = rights.next();
    let (ask, mut asked) = ASKS.take(asks).split();
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let mut host = Host {
        boot,
        last,
        writer: WRITER.take(writer),
        asking: Asking { ask },
        sleeper,
        voltage: Voltage {
            parts: chip.core_voltage,
            share: shares.voltage,
        },
    };
    pinned!(
        host = async { match served(device, &on_hart, &mut host, &mut asked, &timer).await {} }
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
    sleeper: Sleeper,
    voltage: Voltage,
}

/// Serve the host over the console; as it asks for a sleep, take the console off USB, sleep, and
/// put it back: the guard's end is the one, and the next [`Device::on`] the other.
async fn served(
    mut device: Device<ConsoleUsb>,
    hart: &OnHart<0>,
    host: &mut Host,
    asked: &mut WakingSpscReceiver<'static, Sleep, 1, Notify, Notify>,
    timer: &Timer<'_>,
) -> ! {
    loop {
        // The guard ends with this block.
        let sleep = {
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
                    let sleep = received(asked).await;
                    waited(timer, LEAVES).await;
                    sleep
                }
            );
            // The agent waits for the host's next request by then: a read let go has taken
            // nothing.
            let Either::Second(sleep) = select(serve, leave).await;
            sleep
        };
        let Some(mut kept) = Kept::new(sleep, host.sleeper.rate().get()) else {
            continue;
        };
        // The host sees the device go before anything else stops.
        waited(timer, GONE).await;
        if sleep.times > 0 {
            host.voltage.stop();
            host.sleeper.sleep(sleep, &mut kept);
            host.voltage.start(timer);
        }
    }
}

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
    ask: WakingSpscSender<'static, Sleep, 1, Notify, Notify>,
}

impl service::Commander for Asking {
    async fn sleep(&mut self, sleep: Sleep) -> Going {
        self.ask.ready().await.send(sleep);
        Going
    }

    async fn ask_record(&mut self, _: AskRecord) -> service::Record {
        crate::record::last()
    }
}
