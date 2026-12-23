//! The application's start on the ESP32-S31, and the one module that names the chip.

use core::{convert::Infallible, pin::pin};

use oer::esp32s31::{BOOT_HART, Chip, InterruptTable, Root, StartFault, console, reset_causes};

use crate::report;

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let reset = reset_causes::read(chip.reset_cause).of(BOOT_HART);
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm1)?;
    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) = console::open(hart.router(), irq.console_usb)?;
    let report = pin!(async { report::run(&mut console, time.timer(), reset).await });
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        irq.wake,
        lines.irq0,
        Root::new(report),
    )
}
