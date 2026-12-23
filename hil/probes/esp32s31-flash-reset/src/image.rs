//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and the owner of the flash controllers'
//! parts at rest and of the clock tree's keeper, which the adoption hands
//! the runtime. Each request runs on the boot hart.

use core::{convert::Infallible, pin::pin};
use oer_hil_services_flash_reset::{
    self as service, FlashRead, MmuEntries, PageRead, Pulsed, RecordRead, Request, ShutRead,
    ShutRecordRead, Taken, WordsRead,
};

use oer_portable_memory_placement::Place;
use oer_portable_records_diagnostics::name;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31, reset_causes,
    start::{self, Chip, Hart0Tasks, StartFault},
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_drivers_flash::WINDOW;
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::FromCpu0Irq;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART;
use oer_soc_espressif_esp32s31_hal::system::root::FlashParts;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::EntryIndex;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_family_platform_executor::Root;

use crate::usb;

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
}

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let previous = chip.previous();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable, board::BootstrapPsram)?;
    let causes = reset_causes::read(chip.reset_cause);
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm0)?;
    let boot = start::identity(chip.entropy, chip.cycles)?;
    // The pads stay held by this frame, which lives as long as the program.
    let (console, _pads) =
        usb::open(hart.router(), irq.console_usb).map_err(|error| error.reason())?;
    let (writer, _rights) = chip.rights.next();
    let mut host = Host {
        console,
        boot,
        records: oer_hil_agent::Records {
            reset_cause: causes.of(BOOT_HART),
            previous_panic: previous.panic,
            previous_exception: previous.exception,
        },
        writer: WRITER.take(writer),
        owner: Owner {
            flash: Controllers::AtRest(chip.flash),
            clocks: chip.clocks,
            cache: chip.cache,
            record: crate::shut::kept().ok_or(name!("record"; 32))?,
        },
    };
    let host = pin!(serve(&mut host));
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

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the flash reset's requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The flash controllers and the clock tree's keeper, lent to each
/// request in turn.
struct Owner {
    flash: Controllers,
    clocks: BootClocks,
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
            Controllers::AtRest(flash) => WordsRead::Read(crate::words::read(flash, &self.clocks)),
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
        let Controllers::AtRest(flash) = &self.flash else {
            return Pulsed::Driven;
        };
        let before = crate::words::read(flash, &self.clocks);
        if before.resets.axi.held_out || before.resets.apb.held_out {
            return Pulsed::HeldOut(before.resets);
        }
        let (words, cycles) = crate::words::pulse(flash, &mut self.clocks);
        Pulsed::Done { words, cycles }
    }

    async fn take(&mut self, _: service::Take) -> Taken {
        // The parts leave the probe here and do not come back: a block
        // gives none of its part.
        let Controllers::AtRest(parts) = core::mem::replace(&mut self.flash, Controllers::Driven)
        else {
            return Taken::Driven;
        };
        match crate::words::take(parts, &mut self.clocks, &mut self.cache) {
            Some((first, second, cycles)) => Taken::Done {
                first,
                second,
                cycles,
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
struct Host {
    console: usb::Console,
    boot: u64,
    records: oer_hil_agent::Records,
    writer: &'static mut oer_hil_agent::Writer,
    owner: Owner,
}

/// The application level's task: the HIL console, which runs each request
/// through the owner.
async fn serve(host: &mut Host) {
    let Err(Broken) = oer_hil_agent::serve::<_, Request, _, _, _>(
        &mut host.console,
        host.boot,
        &host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut Observing,
            commander: &mut host.owner,
        },
        Broken,
    )
    .await;
    // Without its console the probe serves nobody: the next boot says why.
    StartFault::from(name!("console"; 32)).record_and_reset()
}

/// The console's transport broke its contract.
struct Broken;
