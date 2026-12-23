//! The application's start on the ESP32-S31, and the one module that names the chip.

use core::{convert::Infallible, pin::pin};

use oer::esp32s31::{Chip, InterruptTable, Interrupts, Root, StartFault, console};

use crate::report;

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let reset = chip.last().cause();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm1)?;
    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) = console::open(hart.router(), console_usb)?;
    let well = hart.well();
    let report =
        pin!(async { report::run(&mut console, time.timer(), reset, || well.said()).await });
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(report),
    )
}
