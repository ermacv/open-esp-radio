//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::convert::Infallible;

use oer::esp32s31::{
    Chip, Controller, Entropy, First, InterruptTable, Interrupts, Root, StartFault, Time, Waits,
    aes::{AesEngine, AesStop, CryptoSource, aes_engine},
    console,
};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_aes::{Engine, EngineObservation, Request};
use oer_portable_memory_placement::{Place, pinned};

use crate::services;

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());

oer::esp32s31::entry!(main);

fn main(chip: Chip<Controller>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip<Controller>) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;

    // The blocks are polled: no entry of the table binds the AES interrupt.
    let mut accelerator = chip.aes.into_polled();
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
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let (writer, _rights) = chip.rights.next();
    // The AES service is commands alone: nothing observes, and the engine commands,
    // each unwrap to completion.
    let mut observer = ();
    let console_timer = own.timer();
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            oer_hil_agent::serve::<Request, _, _, _, _>(
                console.stream(),
                boot,
                &last,
                services::IMAGE,
                Mount {
                    writer: WRITER.take(writer),
                    observer: &mut observer,
                    commander: &mut commander,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(host),
    )
}
