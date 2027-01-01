//! The application's start on the ESP32-S31, and the one module that names the chip.

use core::convert::Infallible;

use oer::esp32s31::host_link::{Image, Mount, SaysWell, boot_identity, serve};
use oer::esp32s31::{
    Chip, Entropy, First, InterruptTable, Interrupts, Root, StartFault, Time, Waits, console,
};
use oer::host_link::{LanePlace, Lanes, Level, Logs, NoRequests, Writer, image_keys, log, text};
use oer::time::{Clock as _, Duration, Timer as _};
use oer_portable_memory_placement::{Next, Place, pinned};

/// The link's state: only its task touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// The lane of the application's task: the lines that it said and the link has not.
static LANE: Place<Next<First>, LanePlace<16>> =
    Place::new(LanePlace::new(Logs::FromTheStart(Level::Info)));

image_keys! {
    /// What the link answers by itself: the program serves nothing of its own.
    KEYS = []
}

const IMAGE: Image = Image {
    keys: KEYS,
    well: SaysWell::Program,
};

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = boot_identity(&mut entropy)?;
    let (writer, rights) = chip.rights.next();
    let (lane, _rights) = rights.next();
    let (mut lane, said) = LANE.take(lane).split(text!("work"), time.clock);
    let mut lanes = Lanes::new([said]);
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let well = hart.well();
    let console_timer = own.timer();
    pinned!(
        link = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            let mount = Mount {
                writer: WRITER.take(writer),
                observer: &mut (),
                commander: &mut (),
                lanes: &mut lanes,
            };
            match serve::<NoRequests, _, _>(console.stream(), boot, IMAGE, mount).await {}
        }
    );
    let timer = own.timer();
    pinned!(
        work = async {
            let since = timer.now();
            well.said();
            // MEASURE (tasks/761): the generator of random numbers left alone.
            macro_rules! sleep {
                ($of:expr) => {
                    if let Some(next) = timer.now().checked_add($of) {
                        timer.wait_until(next).await;
                    }
                };
            }
            macro_rules! life {
                ($repetition:expr, $adaptive:expr, $most:expr) => {{
                    entropy.again($repetition, $adaptive);
                    let from = timer.now();
                    let (ran, code) = loop {
                        let [flag, code] = entropy.look();
                        let ran = timer.now().checked_duration_since(from);
                        let ran = ran.map_or(0, |ran| ran.as_micros() as u32);
                        if flag != 0 {
                            break (ran, code);
                        }
                        if ran > $most {
                            break (u32::MAX, code);
                        }
                        if ran > 1000 {
                            sleep!(Duration::from_millis(1));
                        }
                    };
                    log!(
                        lane,
                        Info,
                        "L {} {} {} {}",
                        $repetition,
                        $adaptive,
                        ran,
                        code
                    );
                    sleep!(Duration::from_millis(20));
                }};
            }
            sleep!(Duration::from_secs(1));
            for _ in 0..30 {
                for repetition in [12_u32, 16, 20, 22, 24] {
                    life!(repetition, 511_u32, 3_000_000_u32);
                }
                for adaptive in [14_u32, 16, 18, 20, 24, 32, 48] {
                    life!(511_u32, adaptive, 1_000_000_u32);
                }
            }
            loop {
                for idle in [60_u32, 10, 10, 10, 10, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1] {
                    entropy.again(0x1f, 0x12);
                    sleep!(Duration::from_secs(idle));
                    let [flag, code] = entropy.look();
                    log!(lane, Info, "S {} {} {}", idle, flag, code);
                }
                for _ in 0..2 {
                    life!(0x1f_u32, 0x12_u32, 60_000_000_u32);
                }
                let ran = timer.now().checked_duration_since(since);
                if ran.map_or(0, Duration::whole_secs) > 1500 {
                    log!(lane, Info, "OER-RESULT: pass it ran");
                    sleep!(Duration::from_secs(5));
                }
            }
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(link), Root::new(work)),
    )
}
