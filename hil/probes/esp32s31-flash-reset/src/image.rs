//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and the owner of the flash controllers'
//! parts at rest, which the adoption hands the runtime. Each request runs on the boot hart.

use core::convert::Infallible;
use oer_hil_services_flash_reset::{
    self as service, FlashRead, MmuEntries, PageRead, Pulsed, RecordRead, Request, ShutRead,
    ShutRecordRead, Taken, WordsRead,
};
use oer_soc_espressif_esp32s31_composition::console::{Binding, Device};
use oer_soc_espressif_family_interrupt_table::Leaves;

use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Place, pinned};
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    start::{self, Alarm0, Chip, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_drivers_flash::WINDOW;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::root::FlashParts;
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::EntryIndex;
use oer_soc_espressif_family_platform_executor::{Root, Waits};
use oer_soc_espressif_family_platform_runtime::name;

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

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
        alarm,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let record = crate::shut::kept().ok_or(name!("record"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let console = CONSOLE.device(hart.router(), chip.console, console_usb, shares.console);
    let (writer, _rights) = chip.rights.next();
    let mut host = Host {
        console,
        hart: hart.on_hart(),
        timer: own.timer(),
        boot,
        last,
        writer: WRITER.take(writer),
        owner: Owner {
            flash: Controllers::AtRest(chip.flash),
            cache: chip.cache,
            record,
        },
    };
    pinned!(host = serve(&mut host));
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

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the flash reset's requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The flash controllers, lent to each request in turn.
struct Owner {
    flash: Controllers,
    cache: L1Cache,
    /// What the shut reads write as they go.
    record: crate::shut::Kept,
}

/// Who holds the flash controllers' parts.
enum Controllers {
    /// The probe, as the adoption handed them: their words are read.
    AtRest(FlashParts),
    /// The blocks the first shut reads made of the parts, which the next
    /// ones go through.
    Blocks(crate::shut::Blocks),
    /// The flash driver since the take, for the rest of the boot.
    Driven,
}

impl service::Commander for Owner {
    async fn read_words(&mut self, _: service::ReadWords) -> WordsRead {
        match &self.flash {
            Controllers::AtRest(flash) => WordsRead::Read(crate::words::read(flash)),
            Controllers::Blocks(_) | Controllers::Driven => WordsRead::Driven,
        }
    }

    async fn read_record(&mut self, request: service::ReadRecord) -> RecordRead {
        let Controllers::AtRest(flash) = &self.flash else {
            return RecordRead::Driven;
        };
        match crate::words::record(flash, request.controller, request.first) {
            Some(values) => RecordRead::Read {
                first: request.first,
                values,
            },
            None => RecordRead::OutOfList,
        }
    }

    async fn pulse(&mut self, _: service::Pulse) -> Pulsed {
        let Controllers::AtRest(flash) = &mut self.flash else {
            return Pulsed::Driven;
        };
        let before = crate::words::read(flash);
        if before.resets.axi.held_out || before.resets.apb.held_out {
            return Pulsed::HeldOut(before.resets);
        }
        let (words, cycles) = crate::words::pulse(flash);
        Pulsed::Done {
            words,
            cycles: cycles.count(),
        }
    }

    async fn take(&mut self, _: service::Take) -> Taken {
        // The parts leave the probe here and do not come back: a block
        // gives none of its part.
        let Controllers::AtRest(parts) = core::mem::replace(&mut self.flash, Controllers::Driven)
        else {
            return Taken::Driven;
        };
        match crate::words::take(parts, &mut self.cache) {
            Some((first, second, cycles)) => Taken::Done {
                first,
                second,
                cycles: cycles.count(),
            },
            None => Taken::Failed,
        }
    }

    async fn read_shut(&mut self, request: service::ReadShut) -> ShutRead {
        let Some(place) = crate::shut::Place::of(request) else {
            return ShutRead::OutOfWindow;
        };
        // A block gives no part back: from here on the parts are the
        // blocks', for the next request too.
        self.flash = match core::mem::replace(&mut self.flash, Controllers::Driven) {
            Controllers::AtRest(parts) => Controllers::Blocks(crate::shut::Blocks::new(parts)),
            held => held,
        };
        let Controllers::Blocks(blocks) = &mut self.flash else {
            return ShutRead::Driven;
        };
        crate::shut::read(blocks, &mut self.cache, &mut self.record, &place, request)
    }

    async fn read_shut_record(&mut self, _: service::ReadShutRecord) -> ShutRecordRead {
        crate::shut::record(&self.record)
    }

    async fn read_page(&mut self, request: service::ReadPage) -> PageRead {
        PageRead {
            read: request.read,
            words: crate::shut::page(&self.record, request.read),
        }
    }

    async fn read_mmu(&mut self, request: service::ReadMmu) -> MmuEntries {
        let Controllers::AtRest(flash) = &mut self.flash else {
            return MmuEntries::Driven;
        };
        match crate::words::mmu(flash, request.first) {
            Some(entries) => MmuEntries::Read {
                first: request.first,
                entries,
            },
            None => MmuEntries::OutOfWindow,
        }
    }

    async fn read_flash(&mut self, request: service::ReadFlash) -> FlashRead {
        let entry = EntryIndex::new(usize::from(request.entry));
        let (Ok(entry), true) = (
            entry,
            request.offset < WINDOW.page_bytes() && request.offset.is_multiple_of(4),
        ) else {
            return FlashRead::OutOfWindow;
        };
        let address = crate::window::address(entry, request.offset);
        FlashRead::Read {
            address,
            value: crate::window::read(address),
        }
    }
}

/// What the host's link takes at boot.
struct Host<'t> {
    console: Device<ConsoleUsb>,
    hart: OnHart<0>,
    timer: Timer<'t>,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    owner: Owner,
}

/// The application level's task: the HIL console, which runs each request
/// through the owner.
async fn serve(host: &mut Host<'_>) {
    let mut console = host.console.on(&host.hart, &host.timer).await;
    oer_hil_agent::serve::<Request, _, _, _, _>(
        console.stream(),
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut Observing,
            commander: &mut host.owner,
            lanes: &mut oer_hil_agent::lanes::Lanes::none(),
        },
    )
    .await
}
