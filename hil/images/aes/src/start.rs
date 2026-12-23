//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::{convert::Infallible, pin::pin};

use oer::esp32s31::{
    BOOT_HART, Chip, Controller, Entropy, First, InterruptTable, Root, StartFault,
    aes::{AesEngine, AesInterrupt, AesStop, CryptoSource, aes_engine},
    console, reset_causes,
};
use oer_hil_agent::{Mount, Records, Writer};
use oer_hil_services_aes::{Engine, EngineObservation, Request};
use oer_portable_memory_placement::Place;

use crate::services;

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());

oer::esp32s31::entry!(main);

fn main(chip: Chip<Controller>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip<Controller>) -> Result<Infallible, StartFault> {
    let previous = chip.previous();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let causes = reset_causes::read(chip.reset_cause);
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm1)?;
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;

    // No entry of the table binds the AES interrupt: its blocks are polled.
    let mut accelerator = chip.aes.into_polled(hart.router().silent::<AesInterrupt>());
    let mut clocks = chip
        .crypto_clocks
        .set_up(CryptoSource::Reference240(chip.reference_240));
    let engine = aes_engine(&mut accelerator, clocks.lend().aes, chip.cycles);
    let mut commander = Engine::new(engine, |engine: &AesEngine<'_>| {
        engine.last_stop().map(|stop| match stop {
            AesStop::Timeout { observation } => EngineObservation::Timeout { observation },
            AesStop::InvalidState { observation } => {
                EngineObservation::InvalidState { observation }
            }
        })
    });

    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) = console::open(hart.router(), irq.console_usb)?;
    let records = Records {
        reset_cause: causes.of(BOOT_HART),
        previous_panic: previous.panic,
        previous_exception: previous.exception,
    };
    let (writer, _rights) = chip.rights.next();
    // The AES service is commands alone: nothing observes, and the engine commands,
    // each unwrap to completion.
    let mut observer = ();
    let serve = pin!(oer_hil_agent::serve::<Request, _, _>(
        &mut console,
        boot,
        &records,
        services::IMAGE,
        Mount {
            writer: WRITER.take(writer),
            observer: &mut observer,
            commander: &mut commander,
        },
    ));
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    let host = pin!(async {
        serve.await;
    });
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        irq.wake,
        lines.irq0,
        Root::new(host),
    )
}
