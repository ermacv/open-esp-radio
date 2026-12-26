//! The application's start on the ESP32-S31, and the one module that names the chip.

use core::convert::Infallible;
use oer_portable_memory_placement::pinned;

use oer::esp32s31::{Chip, InterruptTable, Interrupts, Root, StartFault, Time, Waits, console};

use crate::report;

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let reset = chip.last().cause();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let well = hart.well();
    let timer = own.timer();
    pinned!(
        report = async {
            let mut console = console.on(&on_hart, &timer).await;
            report::run(console.stream(), timer, reset, || well.said()).await
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(report),
    )
}
