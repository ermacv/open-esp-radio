//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and the owner of the flash controllers'
//! parts at rest and of the clock tree's keeper, which the adoption hands
//! the runtime. Each request runs on the boot hart.

use oer_hil_services_flash_reset::{
    self as service, FlashRead, MmuEntries, PageRead, Pulsed, RecordRead, Request, ShutRead,
    ShutRecordRead, Taken, WordsRead,
};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_records_diagnostics::{Name, name};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_drivers_flash::WINDOW;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::FromCpu0Irq;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_esp32s31_hal::system::root::{FlashParts, Root};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::EntryIndex;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_family_platform_executor::Executor;

use crate::usb;

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
    }
}
oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(main, Port);

fn main(handoff: oer_soc_espressif_family_platform_runtime::Handoff<Port>) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    let (
        (timer, software, watchdogs, reset_causes, cycles, entropy, clocks, flash, cache),
        _psram,
        mut adopted,
    ) = match oer_soc_espressif_family_platform_runtime::adoption::run::<Esp32s31, _, _, _>(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |hardware| {
            let reset_causes = oer_soc_espressif_esp32s31_platform_runtime::reset_causes::read(
                hardware.reset_cause,
            );
            (
                hardware.system_timer,
                hardware.software_interrupts,
                hardware.watchdogs,
                reset_causes,
                hardware.cycles,
                hardware.entropy,
                hardware.clocks,
                hardware.flash,
                hardware.cache,
            )
        },
    ) {
        Ok(adopted) => adopted.into_parts(),
        Err(error) => fail(error.name()),
    };
    let Some(interrupts) = Interrupts::take() else {
        fail(name!("interrupts"; 32));
    };
    let _timers = oer_soc_espressif_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_soc_espressif_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.router(),
        interrupts.alarm,
        timer.alarm0,
    )
    .unwrap_or_else(|failure| failure.reset());
    let mut rng =
        oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(entropy, cycles);
    let boot = match (rng.random(), rng.random()) {
        (Ok(high), Ok(low)) => (u64::from(high) << 32) | u64::from(low),
        _ => fail(name!("entropy"; 32)),
    };
    let records = oer_hil_agent::Records {
        reset_cause: reset_causes.of(oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART),
        previous_panic: None,
        previous_exception: None,
    };
    let (console, pads) = match usb::open(adopted.router(), interrupts.console_usb) {
        Ok(value) => value,
        Err(error) => fail(error.reason()),
    };
    // The pads stay held by `main`, which never returns.
    let _pads = pads;
    let Some(writer) = WRITER.try_take() else {
        fail(name!("writer"; 32));
    };
    let host = Host {
        console,
        boot,
        records,
        writer,
        owner: Owner {
            flash: Controllers::AtRest(flash),
            clocks,
            cache,
        },
    };
    let (mut router, hart) = match adopted.enable_interrupts() {
        Ok(value) => value,
        Err(error) => fail(error.name()),
    };
    match Executor::<Esp32s31, 0>::new(software.line0)
        .run(
            &hart,
            &mut router,
            interrupts.wake,
            software.irq0,
            (),
            move |spawner| {
                if AppTasks::watchdog(spawner, watchdogs.rtc).is_err()
                    || AppTasks::host(spawner, host).is_err()
                {
                    fail(name!("task"; 32));
                }
            },
        )
        .unwrap_or_else(|failure| failure.reset()) {}
}

fn fail<const B: usize>(reason: Name<B>) -> ! {
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<Port>(reason.as_str(), || {
        let _note = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_records_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(
    start: oer_soc_espressif_family_platform_executor::Given<'_, ArmedRtcWatchdog>,
) {
    let watchdog = start.take();
    match feed_every(watchdog, &EmbassyClock, RTC_WATCHDOG_FEED_PERIOD).await {}
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the flash reset's requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The flash controllers and the clock tree's keeper, lent to each
/// request in turn.
struct Owner {
    flash: Controllers,
    clocks: BootClocks,
    cache: L1Cache,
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
        crate::shut::read(blocks, &mut self.cache, &place, request)
    }

    async fn read_shut_record(&mut self, _: service::ReadShutRecord) -> ShutRecordRead {
        crate::shut::record()
    }

    async fn read_page(&mut self, request: service::ReadPage) -> PageRead {
        PageRead {
            read: request.read,
            words: crate::shut::page(request.read),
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

/// How the console's serving ends: its transport broke.
enum Ended {
    Console,
}

/// The application level's task: the HIL console, which runs each request
/// through the owner.
async fn host_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Host>) {
    // Kept whole where it lies between the waits: taken apart here, it would
    // cross this poll's frame.
    let mut host = start.take();
    let mut observing = Observing;
    match oer_hil_agent::serve::<_, Request, _, _, _>(
        host.console,
        host.boot,
        host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut observing,
            commander: &mut host.owner,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}
