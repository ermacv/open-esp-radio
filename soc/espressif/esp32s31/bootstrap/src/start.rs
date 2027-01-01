//! The cold start, in its order: from the reset entry to the jump into the runtime.
//!
//! Each step is a driver's, or one of [`profile::steps`] where it is more than a call; what the start says and
//! how it ends is the family's (`oer-soc-espressif-family-platform-bootstrap`).

use oer_ip_espressif_systimer_access_order::LatchStuck;
use oer_portable_memory_placement::Rights;
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::{Table, Text};
use oer_soc_espressif_esp32s31_drivers_flash::Flash;
use oer_soc_espressif_esp32s31_drivers_lp_clocks::fast;
use oer_soc_espressif_esp32s31_drivers_watchdog as watchdog;
use oer_soc_espressif_esp32s31_hal::system::{
    boot,
    root::{Bootstrap, Root},
};
use oer_soc_espressif_family_boot::{BootFailure, boot_clock::BootClock, mmu, wait::BootDeadline};
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks;
use oer_soc_espressif_family_memory_map::Layout;
use oer_soc_espressif_family_platform_bootstrap::{
    self as staged, fail,
    line::{BootLog, Console, Line},
};
use oer_soc_espressif_family_starts::stage::BootStage;

use crate::profile::{self, TuningPages, steps};

/// Where `place` lies in the image: a hart's address has 32 bits.
fn window_address<T>(place: *const T) -> Address<Image> {
    Address::new(place.addr() as u32)
}

/// Image-owned flash payload and cold reference.
///
/// The payload and the tuning reference lie in one span of the flash XIP
/// window, the reference after the payload (the bootstrap's link), which the
/// bootstrap maps itself at `flash_image` before it reads either.
pub struct Resources<'a> {
    pub layout: &'a Layout,
    pub payload: &'a [u8],
    /// The harts that the payload uses ([`staged::runtime_harts`]).
    pub harts: staged::UsedHarts,
    pub tuning_reference: &'static TuningPages,
    /// The flash address the XIP window's virtual base shows: the image's
    /// place in flash, which the image pipeline places linearly.
    pub flash_image: Address<mmu::Flash>,
    pub flash_capacity: Offset,
}

/// Run the cold start through publication and the feed of the RTC watchdog, which
/// stays armed.
/// After the code is published the bootstrap opens the instruction bus of each
/// secondary hart of `resources.harts`.
///
/// # Safety
///
/// `resources.payload` is a stage-two image linked for this chip and for
/// `resources.layout`'s PSRAM, `ENTRY` its reset entry
/// ([`staged::runtime_entry`]). The reset entry calls this once, on hart 0, with interrupts
/// disabled.
#[expect(unsafe_code, reason = "enters the stage-two image")]
pub unsafe fn run<const ENTRY: usize>(resources: Resources<'_>) -> ! {
    // SAFETY: the reset entry calls this once, first of all, by this function's
    // contract, and no other code of the image begins a series.
    let rights = unsafe { Rights::begin() };
    let Bootstrap {
        rest: _rest,
        rights,
        mut console,
        mut lp_core,
        timer,
        mut soc,
        mut radio_power,
        mut brownout,
        mut analog,
        timer_group0,
        main_watchdog0,
        rtc_watchdog,
        super_watchdog,
        mut clock,
        mut lp_fast_clock,
        mut active_power,
        psram,
        sensor,
        sensor_supply,
        supply_fuses,
        mut core_voltage,
        cache,
        cache_clock,
        flash,
        frequency_counter,
        calibration_clock,
    } = Root::take(rights).into_bootstrap();
    let mut caches = profile::Caches {
        device: cache,
        clock: cache_clock,
    };
    let mut slow_clock = (frequency_counter, calibration_clock);
    // The core beside the harts first: a program that an image before left on it may
    // write the retained memory, whose words `start` reads and counts in.
    lp_core.hold();
    let monotonic = BootClock::start_initial_latch_check(timer.open_clock())
        .map_err(|LatchStuck| BootFailure::CounterLatch);
    let timed = monotonic.as_ref().map_err(|failure| *failure).map(|clock| {
        let deadline = BootDeadline::start(clock, boot::BOOT_BUDGET);
        let held = deadline.hold(profile::LP_CORE_SLEEP);
        (deadline, held)
    });
    if staged::stage_word::asked().is_some() {
        drop(watchdog::reset_all(rtc_watchdog));
        loop {
            oer_portable_machine_riscv::wait_for_interrupt();
        }
    }
    // MEASURE: the request goes with the first stage that this start writes.
    let away = match staged::stage_word::previous() {
        staged::stage_word::Previous::Reached(BootStage::PsramSleepAsked) => {
            Some(profile::away::Away::HalfSleep)
        }
        staged::stage_word::Previous::Reached(BootStage::PsramCutAsked) => {
            Some(profile::away::Away::Cut)
        }
        _ => None,
    };
    let previous = staged::start(steps::stood());
    // Without a clock there is no wait: the console stays as it was left, and the failure is
    // said on it.
    let found = match &timed {
        Ok((deadline, _)) => Some(steps::set_up_console(&mut console, deadline)),
        Err(_) => None,
    };
    let mut console = Console::new(
        boot::EarlyConsole::new(console, Speaks::alone(previous.octet())),
        monotonic.as_ref().ok(),
        Table(oer_soc_espressif_family_contracts_layout::texts::name()),
    );
    let console = &mut console;
    staged::started(console, previous);
    if let Some(found) = found {
        let found = checked(console, text!("console"), found);
        staged::console_taken(console, found);
    }
    let (deadline, held) = checked(console, text!("clock"), timed);
    let deadline = &deadline;
    checked(console, text!("lp-core"), held.map_err(Into::into));
    checked(
        console,
        text!("lp-fast"),
        fast::select(&mut lp_fast_clock, &profile::LP_FAST, deadline).map_err(Into::into),
    );
    if deadline.remaining() == Duration::ZERO {
        fail(console, text!("soc"), text!("soc-init"));
    }
    soc.initialize();
    let watchdogs = watchdog::take_over(timer_group0, main_watchdog0, rtc_watchdog, super_watchdog);
    let slow_clock_rate = checked(
        console,
        text!("slow-clock"),
        profile::measure_slow_clock(&mut slow_clock, watchdogs.group0(), deadline),
    );
    staged::slow_clock_measured(console, slow_clock_rate);
    staged::stage_word::slow_clock(slow_clock_rate);
    let watchdogs = checked(
        console,
        text!("watchdog"),
        steps::arm_rtc_watchdog(watchdogs, slow_clock_rate),
    );
    let bias = checked(
        console,
        text!("bias-reference"),
        steps::bias_reference(&core_voltage, &mut analog.on(), deadline),
    );
    staged::bias_taken(console, bias);
    profile::apply_brownout(&mut brownout, &mut analog.on(), deadline)
        .unwrap_or_else(|_| fail(console, text!("brownout"), text!("brownout-policy")));
    staged::reached(console, BootStage::Brownout, Line::Brownout);
    staged::caches_taken(console, steps::take_caches(&mut caches));
    let (reference, _rights) = rights.next();
    let mut flash = profile::FlashOwners {
        flash: Flash::new(flash.controller, flash.port, flash.clock),
        reference: profile::TUNING_REFERENCE.take(reference),
    };
    // The flash leaves any PLL before the CPU clock's set-up calibrates one.
    let flash_start = checked(
        console,
        text!("flash"),
        steps::take_flash(&mut flash, &mut caches, deadline),
    );
    staged::flash_started(console, flash_start);
    let start = checked(
        console,
        text!("cpu-clock"),
        steps::cpu_clock(&mut clock, &mut active_power, &mut core_voltage, deadline),
    );
    staged::cpu_clock_started(console, start);
    // On every chip: the flash's sweep below runs from it, and the console does already.
    let (mut clock, mut pll) = checked(
        console,
        text!("shared-pll"),
        steps::shared_pll(clock, &mut active_power, deadline),
    );
    // The loop runs from here on, and the hand-off leaves it to the runtime. The vendor starts
    // it before the CPU's clock is raised; here the harts run at their full rate already, at
    // the regulators' known code, which `cpu_clock` wrote first.
    // SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`pmu_init`).
    let (driven, driving) = checked(
        console,
        text!("core-voltage"),
        steps::automatic_voltage(&mut core_voltage, &mut pll, deadline),
    );
    staged::voltage_driven(console, driving);
    staged::reached(console, BootStage::Init, Line::Init);
    let (supply, taken) = profile::psram_supply(supply_fuses.measured());
    staged::psram_supplied(console, taken);
    let started = steps::psram(
        profile::PsramOwners {
            parts: psram,
            sensor,
            sensor_supply,
        },
        (supply, away),
        &mut clock,
        &mut analog.on(),
        &mut active_power,
        &mut caches,
        deadline,
    );
    // Before a refusal ends the start: a dark board says why once a host asks.
    let found = started.as_ref().map(|(_, taken)| *taken);
    if let Some(found) = staged::psram_told(found.map_err(|failure| *failure)) {
        staged::stage_word::psram_read(found);
    }
    let (memory, taken) = checked(console, text!("psram"), started);
    staged::psram_read_at(console, taken);
    // The analog bus's last use, the PSRAM's, is over.
    radio_power.rest(&mut active_power);
    let flash_image = mmu::FlashImage {
        start: resources.flash_image,
    };
    let span_end = window_address(core::ptr::from_ref(resources.tuning_reference).wrapping_add(1));
    // The span stays mapped through the hand-off, as the vendor's loader
    // leaves its own entries for the same pages.
    let mapped_image = checked(
        console,
        text!("image-map"),
        flash.flash.map_image(
            flash_image,
            window_address(resources.payload.as_ptr()),
            span_end,
        ),
    );
    if memory.as_ptr() as usize != resources.layout.psram.origin() as usize {
        fail(console, text!("psram"), text!("psram-init"));
    }
    // Before the staging, whose copy is the longest of a start and reads the flash all the while.
    // The image's checksum then says of the timing whether it reads right.
    // SOURCE: the register evidence HW_S31_STAGING_PARTS_20261227,
    // HW_S31_TUNED_BEFORE_THE_STAGING_20261227; ESP-IDF 4d80c1b2
    // components/esp_system/port/cpu_start.c:637-674 (`mspi_init`: the flash's tuning, then the
    // PSRAM and the copy into it).
    let tuning = checked(
        console,
        text!("flash-tuning"),
        mapped_image
            .region(
                window_address(core::ptr::from_ref(resources.tuning_reference)),
                Offset::new(core::mem::size_of_val(resources.tuning_reference) as u32),
            )
            .map_err(Into::into),
    );
    let timing = checked(
        console,
        text!("flash-tuning"),
        steps::tune_flash(
            &mut flash,
            &mut caches,
            tuning.physical_start,
            (resources.tuning_reference, resources.flash_capacity),
            deadline,
        ),
    );
    staged::flash_tuned(console, timing);
    staged::reached(console, BootStage::FlashTuned, Line::FlashTuned);
    let image = staged::stage(
        resources.layout,
        resources.payload,
        memory,
        deadline,
        |progress| match progress {
            staged::StageProgress::Psram => {
                staged::reached(console, BootStage::Psram, Line::Psram);
                // The copy reads the payload only inside the mapped span.
                if let Err(failure) = mapped_image.region(
                    window_address(resources.payload.as_ptr()),
                    Offset::new(resources.payload.len() as u32),
                ) {
                    staged::fail_boot(console, text!("staging"), failure.into());
                }
            }
            staged::StageProgress::DestinationCrc => {
                staged::reached(console, BootStage::DestinationCrc, Line::DestinationCrc)
            }
        },
    )
    .unwrap_or_else(|error| staged::fail_stage(console, error));
    let image = checked(
        console,
        text!("publish"),
        image.publish(|code| steps::publish(&mut caches, code, deadline)),
    );
    checked(
        console,
        text!("secondary-fetch"),
        steps::open_secondary_fetch(&mut caches, resources.harts, deadline),
    );
    // SAFETY: this function's caller promises the image, its entry, the hart
    // and its disabled interrupts; `steps::publish` above put every byte it was
    // given before instruction fetch, by the chip's own caches.
    unsafe {
        staged::hand_off::<_, ENTRY>(console, image, || {
            if let Some(driven) = driven {
                driven.hand_off();
            }
            watchdogs.hand_off();
        })
    }
}

fn checked<T>(console: &mut impl BootLog, step: Text, result: Result<T, BootFailure>) -> T {
    result.unwrap_or_else(|error| staged::fail_boot(console, step, error))
}
