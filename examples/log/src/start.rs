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

/// MEASURE
static ROWS: Place<Next<Next<First>>, [[u32; 8]; 40]> = Place::new([[0; 8]; 40]);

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
    let (lane, rights) = rights.next();
    let (rows, _rights) = rights.next();
    let rows = ROWS.take(rows);
    entropy.measure(rows);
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
            for [a, b, c, d, e, f, g, h] in rows.iter().copied() {
                log!(lane, Info, "M {} {} {} {}", a, b, c, d);
                log!(lane, Info, "N {} {} {} {}", e, f, g, h);
                if let Some(next) = timer.now().checked_add(Duration::from_millis(100)) {
                    timer.wait_until(next).await;
                }
            }
            loop {
                let ran = timer.now().checked_duration_since(since);
                let seconds = ran.map_or(0, Duration::whole_secs);
                log!(lane, Info, "running for {} s", seconds);
                if let Some(next) = timer.now().checked_add(Duration::from_secs(1)) {
                    timer.wait_until(next).await;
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
