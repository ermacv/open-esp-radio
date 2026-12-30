//! Family cold-start order. Chip bindings supply owners, profiles and leaf
//! adapters; images supply only their payload and flash-tuning resources.
#[cfg(target_arch = "riscv32")]
use crate::line::BootLog;
use oer_ip_espressif_systimer_access_order::LatchStuck;
use oer_portable_memory_placement::{Program, Rights};
use oer_portable_time_contracts_clock::Clock;
use oer_protocols_host_link_wire::Text;
use oer_soc_espressif_family_boot::{
    BootFailure,
    drivers::{entropy, soc},
    flash::{FlashStart, FlashTiming},
    mmu,
    wait::{Boot, BootBudget, BootDeadline, BootWait},
};
use oer_soc_espressif_family_contracts_layout::{Layout, starts::Stood};
use oer_soc_espressif_family_contracts_platform::EarlyFrames;

/// The chip's binding to the family cold-start sequence. No method chooses
/// cross-block startup order; that order belongs to `run`.
pub trait BootProfile: Sized {
    type Root;
    type Console;
    type Early: EarlyFrames;
    type Timer;
    type Monotonic: Clock<Boot>;
    type Soc: soc::Registers;
    /// The words of the radio's power, which a reset may keep.
    type RadioPower;
    type Brownout;
    /// The analog bus with its master's clock, off; the composition switches
    /// it on for each of its users and lends it to them.
    type AnalogBus;
    /// The analog bus, on, as [`analog_on`](Self::analog_on) lends it; it
    /// switches off when it ends.
    type AnalogBusOn<'a>
    where
        Self: 'a;
    /// The core beside the harts, which no reset of the harts' system resets.
    type LpCore;
    /// LP-fast's source selector.
    type LpFast;
    /// The clock tree's boot devices: lent to the chip's CPU clock and
    /// PSRAM drivers by [`cpu_clock`](Self::cpu_clock) and
    /// [`psram`](Self::psram). The clock and reset of one block go with that
    /// block: with [`Caches`](Self::Caches), [`Flash`](Self::Flash) and
    /// [`Psram`](Self::Psram).
    type Clock;
    /// The PLLs' power in the PMU's active state, lent to the chip's CPU
    /// clock and PSRAM drivers.
    type Active;
    /// What supplies the harts and the LP system: the regulators, the loop that can drive
    /// them, and what says whether it does on this chip.
    type CoreVoltage;
    /// The PLL that more than one block runs from, held on for the program's life.
    type SharedPll;
    /// The clock tree's devices once somebody runs from it.
    type SharedClock;
    /// The loop driving the regulators, as long as it lives, or nothing on a chip that it
    /// does not drive.
    type VoltageKept<'a>
    where
        Self: 'a;
    /// The PSRAM's devices, those its driver is lent and its MMU, which the driver
    /// retires with its loan; and beside them what says this chip's supply level
    /// ([`psram_supply`](Self::psram_supply)).
    type Psram;
    /// The level the PSRAM is supplied at.
    type PsramSupply;
    /// The L1 caches: lent to the chip's cache driver, to its flash driver
    /// for the suspension of the fetch, and to its PSRAM driver for the
    /// window's lines.
    type Caches;
    /// The chip's flash driver, the owner of the flash's controllers
    /// and MMU.
    type Flash;
    /// The flash pages the timing sweep compares.
    type TuningPages: 'static;
    type WatchdogParts;
    /// The watchdogs as the bootstrap takes them over.
    type Watchdogs;
    /// The watchdogs with the bootstrap's own RTC backstop armed.
    type ArmedWatchdogs;
    /// The devices the chip's slow clock driver measures with.
    type SlowClock;

    const BUDGET: BootBudget;
    /// How long that core may still write once [`hold_lp_core`](Self::hold_lp_core)
    /// asked for its sleep.
    const LP_CORE_SLEEP: BootWait;
    const ENTROPY: entropy::ProfileOf<<Self::Soc as soc::Registers>::Generator>;
    /// The chip's root, for the image's rights from their beginning.
    fn claim(rights: Rights<Program>) -> Self::Root;
    fn split(root: Self::Root) -> Owners<Self>;
    /// Compare the console that the loader or the program before left, and set it up where it
    /// differs, which waits: the word for which of the two.
    ///
    /// # Errors
    /// The boot's deadline does not hold the wait. The console was set up all the same.
    fn set_up_console(
        console: &mut Self::Console,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<Text, BootFailure>;
    /// The one early writer, of the console that was taken, in the start whose number has the
    /// low octet `start`.
    fn early_writer(console: Self::Console, start: u8) -> Self::Early;
    /// Open the owned timer clock, then call the family's named
    /// `Monotonic::start_initial_latch_check`, before a deadline exists.
    fn start_timer(timer: Self::Timer) -> Result<Self::Monotonic, LatchStuck>;
    /// Hold the core beside the harts, whatever a program before left on it: it is asked
    /// to sleep and nothing wakes it. A few writes, with no wait and no failure; it
    /// still writes for up to [`LP_CORE_SLEEP`](Self::LP_CORE_SLEEP).
    fn hold_lp_core(core: &mut Self::LpCore);
    /// Select LP-fast's source with the chip's driver and hold the switch's
    /// settle.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn select_lp_fast(
        clock: &mut Self::LpFast,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), BootFailure>;
    /// Put the radio's power at its power-on value, whatever a reset kept of the
    /// program before. A few writes, with no wait and no failure. After the last use
    /// of the analog bus, whose clock may end with it.
    fn rest_radio_power(power: &mut Self::RadioPower, active: &mut Self::Active);
    /// Switch the analog bus on until the result ends.
    fn analog_on(bus: &mut Self::AnalogBus) -> Self::AnalogBusOn<'_>;
    /// Where each hart stood at its last reset, as the mask ROM kept it: none of a chip
    /// whose ROM keeps none.
    fn stood() -> Stood;
    fn take_watchdogs(parts: Self::WatchdogParts) -> Self::Watchdogs;
    /// The boot's last write before the jump: the RTC backstop fed. It stays armed, so the
    /// runtime has its whole hold until it arms its own.
    fn hand_off_watchdogs(watchdogs: Self::ArmedWatchdogs);
    /// Have the watchdog reset the chip as wide as it can, at once, and feed it no more: the
    /// end of a start that found itself asked to.
    fn reset_all(parts: Self::WatchdogParts, asked: crate::stage_word::WideResetAsked);
    /// Arm the RTC watchdog as the bootstrap's backstop, its hold counted
    /// on the slow clock measured at `rate`.
    ///
    /// # Errors
    /// [`BootFailure::RtcWatchdogHold`](oer_soc_espressif_family_boot::BootFailure::RtcWatchdogHold)
    /// when the rate gives the timeout no hold the chip's word carries;
    /// nothing is written, and the RTC watchdog stays as the loader left it.
    fn arm_rtc_watchdog(
        watchdogs: Self::Watchdogs,
        rate: oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
    ) -> Result<Self::ArmedWatchdogs, oer_soc_espressif_family_boot::BootFailure>;
    /// Take the L1 caches with the chip's cache driver, into its known
    /// state: the driver's word for how it found them.
    fn take_caches(caches: &mut Self::Caches) -> Text;
    /// Take the flash's controllers with the chip's flash driver, the fetch
    /// suspended through `caches` where the
    /// driver found a difference to set up: what it found and so did.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn take_flash(
        flash: &mut Self::Flash,
        caches: &mut Self::Caches,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<FlashStart, BootFailure>;
    /// Map the pages that hold `start..end` of the flash's window to
    /// `image`'s flash with the chip's flash driver.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn map_image(
        flash: &mut Self::Flash,
        image: mmu::FlashImage,
        start: u32,
        end: u32,
    ) -> Result<mmu::MappedImage, BootFailure>;
    /// Move the flash to its tuned clock and timing with the chip's flash
    /// driver, the fetch suspended through `caches` for the whole sweep.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn tune_flash(
        flash: &mut Self::Flash,
        caches: &mut Self::Caches,
        tuning: Tuning<Self::TuningPages>,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<FlashTiming, BootFailure>;
    /// Bring the CPU clock to the image's profile with the chip's CPU clock
    /// driver, over the devices of `clock` and `active`, the regulators of `voltage` at
    /// their known code first: the driver's word for how it started.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn cpu_clock(
        clock: &mut Self::Clock,
        active: &mut Self::Active,
        voltage: &mut Self::CoreVoltage,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<Text, BootFailure>;
    /// Hold the PLL on that the flash, the console and the radio run from, over `clock` and
    /// `active`, whatever stage left it running and whatever this chip carries. Known values alone, no wait and no failure.
    /// It gives the tree as it is once somebody runs from it, and the loop's right to.
    fn hold_shared_pll(
        clock: Self::Clock,
        active: &mut Self::Active,
    ) -> (Self::SharedClock, Self::SharedPll);
    /// Give the regulators of `voltage` to the loop, which runs from `pll`, on a chip that
    /// carries what the loop needs: the loop running, and the boot's word of what drives.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it; the regulators are at their known
    /// code then.
    fn automatic_voltage<'a>(
        voltage: &'a mut Self::CoreVoltage,
        pll: Self::SharedPll,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        (
            Self::VoltageKept<'a>,
            oer_soc_espressif_family_boot::voltage::CoreVoltage,
        ),
        BootFailure,
    >;
    /// Leave the loop of `kept` running for the runtime. Writes nothing.
    fn hand_off_voltage(kept: Self::VoltageKept<'_>);
    /// Measure the slow clock the RTC watchdog counts with the chip's slow
    /// clock driver, over its devices in `owner`. What the counter stands on may be `watchdogs`' to keep open, until
    /// they are armed.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn slow_clock(
        owner: &mut Self::SlowClock,
        watchdogs: &Self::Watchdogs,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_soc_espressif_family_boot::slow_clock::SlowClockRate, BootFailure>;
    /// Publish the code of the `bytes` bytes from `start`, written through
    /// the data cache, to instruction fetch with the chip's cache driver.
    ///
    /// # Errors
    /// A range the caches' engine does not take, or the driver's failure.
    fn publish(
        caches: &mut Self::Caches,
        start: u32,
        bytes: u32,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), BootFailure>;
    /// Open the instruction bus of each secondary hart in `harts` with the
    /// chip's cache driver; a hart not in it keeps its bus as it is.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn open_secondary_fetch(
        caches: &mut Self::Caches,
        harts: u32,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), BootFailure>;
    /// Set the bias reference with the chip's driver over `bus`, lent on: the code that the
    /// chip's maker measured, which `voltage`'s fuses hold, or a calibration of its own that
    /// did not fail. Before anything rests on it that a start sets up.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn bias_reference(
        voltage: &Self::CoreVoltage,
        bus: &mut Self::AnalogBusOn<'_>,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_soc_espressif_family_boot::bias::BiasTaken, BootFailure>;
    /// Apply the brownout policy with the chip's brownout driver, its
    /// threshold written over `bus`, lent on.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn brownout(
        owner: &mut Self::Brownout,
        bus: &mut Self::AnalogBusOn<'_>,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), BootFailure>;
    /// The level the PSRAM is supplied at on this chip, and which it is, for the boot's
    /// line.
    fn psram_supply(
        psram: &Self::Psram,
    ) -> (
        Self::PsramSupply,
        oer_soc_espressif_family_boot::psram::SupplyTaken,
    );
    /// Bring the board's PSRAM up at `supply` with the chip's PSRAM driver over
    /// `psram`'s devices, `clock`, `active` and the analog bus lent, the bus on, and its
    /// window's lines dropped from the data cache through `caches`: the PSRAM's bytes, lent
    /// once, and the point it is read at from here on, with the die's temperature at the
    /// search for it.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn psram(
        psram: Self::Psram,
        supply: Self::PsramSupply,
        clock: &mut Self::SharedClock,
        analog: &mut Self::AnalogBusOn<'_>,
        active: &mut Self::Active,
        caches: &mut Self::Caches,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        (
            &'static mut [u8],
            oer_soc_espressif_family_boot::psram::ReadPointTaken,
        ),
        BootFailure,
    >;
}

/// The root's unstarted parts. Construction itself performs no startup.
pub struct Owners<B: BootProfile> {
    pub console: B::Console,
    pub lp_core: B::LpCore,
    pub timer: B::Timer,
    pub soc: B::Soc,
    pub radio_power: B::RadioPower,
    pub brownout: B::Brownout,
    pub analog: B::AnalogBus,
    pub lp_fast: B::LpFast,
    pub clock: B::Clock,
    pub active: B::Active,
    pub voltage: B::CoreVoltage,
    pub psram: B::Psram,
    pub caches: B::Caches,
    pub flash: B::Flash,
    pub watchdogs: B::WatchdogParts,
    pub slow_clock: B::SlowClock,
}

/// The kind the entry passes `bootstrap_main` when a PMA write did not read
/// back; zero is the chain programmed.
pub const PMA_FAILED: u32 = 1;

/// The entry's PMA outcome from the registers it passes `bootstrap_main`:
/// `kind` zero, or [`PMA_FAILED`] with the write's reported `index`, the
/// value `written` and the value `read`.
pub const fn pma_outcome(
    kind: u32,
    index: u32,
    written: u32,
    read: u32,
) -> Result<(), oer_soc_espressif_family_boot::PmaReadback> {
    match kind {
        0 => Ok(()),
        _ => Err(oer_soc_espressif_family_boot::PmaReadback {
            index,
            written,
            read,
        }),
    }
}

/// What the flash's timing sweep compares.
pub struct Tuning<Pages: 'static> {
    /// The flash's bytes.
    pub capacity: u32,
    /// The flash address of the pages.
    pub flash_address: u32,
    /// The pages in the flash's window, mapped.
    pub mapped: &'static Pages,
}

/// Image-owned flash payload and cold reference.
///
/// The payload and the tuning reference lie in one span of the flash XIP
/// window, the reference after the payload (the bootstrap's link), which the
/// bootstrap maps itself at `flash_image` before it reads either.
pub struct Resources<'a, Pages: 'static> {
    pub layout: &'a Layout,
    pub payload: &'a [u8],
    pub tuning_reference: &'static Pages,
    /// The flash offset the XIP window's virtual base shows: the image's
    /// place in flash, which the image pipeline places linearly.
    pub flash_image: u32,
    pub flash_capacity: u32,
    /// What the entry's PMA program left: the chain, or the write that did
    /// not read back.
    pub pma: Result<(), oer_soc_espressif_family_boot::PmaReadback>,
}

/// Run the unchanged cold start through publication and the feed of the RTC watchdog, which
/// stays armed.
/// `HARTS` is the runtime payload's used-hart mask
/// ([`runtime_harts`](crate::runtime_harts)): after the code is published the
/// bootstrap opens each used secondary hart's instruction bus.
///
/// # Safety
///
/// `resources.payload` is a stage-two image linked for this chip and for
/// `resources.layout`'s PSRAM, `ENTRY` its reset entry
/// ([`runtime_entry`](crate::runtime_entry)). `B` binds the chip's own
/// devices: its `publish` puts the bytes it is given before instruction
/// fetch. The reset entry calls this once, on hart 0, with interrupts
/// disabled.
#[cfg(target_arch = "riscv32")]
#[expect(unsafe_code, reason = "enters the stage-two image")]
pub unsafe fn run<B: BootProfile, const ENTRY: usize, const HARTS: u32>(
    resources: Resources<'_, B::TuningPages>,
) -> ! {
    use crate::{
        fail,
        line::{Console, Line},
    };
    use oer_protocols_host_link_line::text;
    use oer_protocols_host_link_wire::Table;
    use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;
    // SAFETY: the reset entry calls this once, first of all, by this function's
    // contract, and no other code of the image begins a series.
    let rights = unsafe { Rights::begin() };
    let root = B::claim(rights);
    let Owners {
        mut console,
        mut lp_core,
        timer,
        mut soc,
        mut radio_power,
        mut brownout,
        mut analog,
        mut lp_fast,
        mut clock,
        mut active,
        mut voltage,
        psram,
        mut caches,
        mut flash,
        watchdogs,
        mut slow_clock,
    } = B::split(root);
    // The core beside the harts first: a program that an image before left on it may
    // write the retained memory, whose words `start` reads and counts in.
    B::hold_lp_core(&mut lp_core);
    let monotonic = B::start_timer(timer).map_err(|LatchStuck| BootFailure::CounterLatch);
    let timed = monotonic.as_ref().map_err(|failure| *failure).map(|clock| {
        let deadline = BootDeadline::start(clock, B::BUDGET);
        let held = deadline.hold(B::LP_CORE_SLEEP);
        (deadline, held)
    });
    if let Some(asked) = crate::stage_word::asked() {
        B::reset_all(watchdogs, asked);
        loop {
            oer_portable_machine_riscv::wait_for_interrupt();
        }
    }
    let previous = crate::start(B::stood());
    // Without a clock there is no wait: the console stays as it was left, and the failure is
    // said on it.
    let found = match &timed {
        Ok((deadline, _)) => Some(B::set_up_console(&mut console, deadline)),
        Err(_) => None,
    };
    let mut console = Console::new(
        B::early_writer(console, previous.octet()),
        monotonic.as_ref().ok(),
        Table(oer_soc_espressif_family_contracts_layout::texts::name()),
    );
    let console = &mut console;
    crate::started(console, previous);
    if let Some(found) = found {
        let found = checked(console, text!("console"), found);
        crate::console_taken(console, found);
    }
    checked(console, text!("pma"), resources.pma.map_err(Into::into));
    let (deadline, held) = checked(console, text!("clock"), timed);
    let deadline = &deadline;
    checked(console, text!("lp-core"), held.map_err(Into::into));
    checked(
        console,
        text!("lp-fast"),
        B::select_lp_fast(&mut lp_fast, deadline),
    );
    oer_soc_espressif_family_boot::drivers::soc::initialize(&mut soc, &B::ENTROPY, deadline)
        .unwrap_or_else(|_| fail(console, text!("soc"), text!("soc-init")));
    let watchdogs = B::take_watchdogs(watchdogs);
    let slow_clock_rate = checked(
        console,
        text!("slow-clock"),
        B::slow_clock(&mut slow_clock, &watchdogs, deadline),
    );
    crate::slow_clock_measured(console, slow_clock_rate);
    crate::stage_word::slow_clock(slow_clock_rate);
    let watchdogs = checked(
        console,
        text!("watchdog"),
        B::arm_rtc_watchdog(watchdogs, slow_clock_rate),
    );
    // Measured, never merged (tasks/709, 709/9, row 6): the bootstrap hangs behind the arming.
    hang(slow_clock_rate.rate().get());
    let bias = checked(
        console,
        text!("bias-reference"),
        B::bias_reference(&voltage, &mut B::analog_on(&mut analog), deadline),
    );
    crate::bias_taken(console, bias);
    B::brownout(&mut brownout, &mut B::analog_on(&mut analog), deadline)
        .unwrap_or_else(|_| fail(console, text!("brownout"), text!("brownout-policy")));
    crate::reached(console, BootStage::Brownout, Line::Brownout);
    crate::caches_taken(console, B::take_caches(&mut caches));
    // The flash leaves any PLL before the CPU clock's set-up calibrates one.
    let flash_start = checked(
        console,
        text!("flash"),
        B::take_flash(&mut flash, &mut caches, deadline),
    );
    crate::flash_started(console, flash_start);
    let start = checked(
        console,
        text!("cpu-clock"),
        B::cpu_clock(&mut clock, &mut active, &mut voltage, deadline),
    );
    crate::cpu_clock_started(console, start);
    // On every chip: the flash's sweep below runs from it, and the console does already.
    let (mut clock, pll) = B::hold_shared_pll(clock, &mut active);
    // The loop runs from here on, and the hand-off leaves it to the runtime. The vendor starts
    // it before the CPU's clock is raised; here the harts run at their full rate already, at
    // the regulators' known code, which `cpu_clock` wrote first.
    // SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`pmu_init`).
    let (driven, driving) = checked(
        console,
        text!("core-voltage"),
        B::automatic_voltage(&mut voltage, pll, deadline),
    );
    crate::voltage_driven(console, driving);
    crate::reached(console, BootStage::Init, Line::Init);
    let (supply, taken) = B::psram_supply(&psram);
    crate::psram_supplied(console, taken);
    let started = B::psram(
        psram,
        supply,
        &mut clock,
        &mut B::analog_on(&mut analog),
        &mut active,
        &mut caches,
        deadline,
    );
    // Before a refusal ends the start: a dark board says why once a host asks.
    let found = started.as_ref().map(|(_, taken)| *taken);
    if let Some(found) = crate::psram_told(found.map_err(|failure| *failure)) {
        crate::stage_word::psram_read(found);
    }
    let (memory, taken) = checked(console, text!("psram"), started);
    crate::psram_read_at(console, taken);
    // The analog bus's last use, the PSRAM's, is over.
    B::rest_radio_power(&mut radio_power, &mut active);
    let flash_image = mmu::FlashImage {
        offset: resources.flash_image,
    };
    let span_end = core::ptr::from_ref(resources.tuning_reference)
        .wrapping_add(1)
        .addr() as u32;
    // The span stays mapped through the hand-off, as the vendor's loader
    // leaves its own entries for the same pages.
    let mapped_image = checked(
        console,
        text!("image-map"),
        B::map_image(
            &mut flash,
            flash_image,
            resources.payload.as_ptr().addr() as u32,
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
                core::ptr::from_ref(resources.tuning_reference).addr() as u32,
                core::mem::size_of_val(resources.tuning_reference) as u32,
            )
            .map_err(Into::into),
    );
    let timing = checked(
        console,
        text!("flash-tuning"),
        B::tune_flash(
            &mut flash,
            &mut caches,
            Tuning {
                capacity: resources.flash_capacity,
                flash_address: tuning.physical_start,
                mapped: resources.tuning_reference,
            },
            deadline,
        ),
    );
    crate::flash_tuned(console, timing);
    crate::reached(console, BootStage::FlashTuned, Line::FlashTuned);
    let image = crate::stage(
        resources.layout,
        resources.payload,
        memory,
        deadline,
        |progress| match progress {
            crate::StageProgress::Psram => {
                crate::reached(console, BootStage::Psram, Line::Psram);
                // The copy reads the payload only inside the mapped span.
                if let Err(failure) = mapped_image.region(
                    resources.payload.as_ptr().addr() as u32,
                    resources.payload.len() as u32,
                ) {
                    crate::fail_boot(console, text!("staging"), failure.into());
                }
            }
            crate::StageProgress::DestinationCrc => {
                crate::reached(console, BootStage::DestinationCrc, Line::DestinationCrc)
            }
        },
    )
    .unwrap_or_else(|error| crate::fail_stage(console, error));
    let image = checked(
        console,
        text!("publish"),
        image.publish(|start, bytes| B::publish(&mut caches, start as u32, bytes as u32, deadline)),
    );
    checked(
        console,
        text!("secondary-fetch"),
        B::open_secondary_fetch(&mut caches, HARTS, deadline),
    );
    // SAFETY: this function's caller promises the image, its entry, the
    // publication by `B` above, the hart and its disabled interrupts.
    unsafe {
        crate::hand_off::<_, ENTRY>(console, image, || {
            B::hand_off_voltage(driven);
            B::hand_off_watchdogs(watchdogs);
        })
    }
}

#[cfg(target_arch = "riscv32")]
fn checked<T>(
    console: &mut impl BootLog,
    step: Text,
    result: Result<T, oer_soc_espressif_family_boot::BootFailure>,
) -> T {
    result.unwrap_or_else(|error| crate::fail_boot(console, step, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_s_pma_outcome_is_the_chain_or_the_failed_write() {
        assert_eq!(pma_outcome(0, 7, 8, 9), Ok(()));
        assert_eq!(
            pma_outcome(PMA_FAILED, 0x103, 0x0b80_0000, 0),
            Err(oer_soc_espressif_family_boot::PmaReadback {
                index: 0x103,
                written: 0x0b80_0000,
                read: 0,
            })
        );
    }
}

/// The bootstrap that hangs (tasks/709, 709/9, row 6). LP memory, which this watchdog's reset keeps, tells of each start
/// in eight words from 0x2e004040 on: the reset's cause at its begin, the slow clock's measured rate, the RTC timer and
/// the hart's cycles at the first turn and at the last.
#[cfg(target_arch = "riscv32")]
#[expect(unsafe_code, reason = "a measurement, never merged")]
fn hang(rate: u32) {
    const HEAD: usize = 0x2e00_4000;
    // SAFETY: words of LP memory that no part of the image has, and registers read by their addresses.
    let rd = |a: usize| unsafe { (a as *const u32).read_volatile() };
    // SAFETY: as above; the one register written latches the RTC timer's count.
    let wr = |a: usize, v: u32| unsafe { (a as *mut u32).write_volatile(v) };
    let cycles = || oer_portable_machine_riscv::cycle32().count();
    let timer = || {
        wr(0x2080_0010, rd(0x2080_0010) | 1 << 27);
        let from = cycles();
        while cycles().wrapping_sub(from) < 8_000 {}
        rd(0x2080_0014)
    };
    let starts = if rd(HEAD) == 0x4841_4e47 { rd(HEAD + 4) } else { 0 };
    let at = HEAD + 0x40 + 32 * (starts as usize & 15);
    wr(at, rd(0x2070_1030));
    wr(at + 4, rate);
    wr(at + 8, timer());
    wr(at + 12, cycles());
    wr(at + 24, rd(0x2080_1004));
    wr(at + 28, rd(0x2080_1000));
    wr(HEAD + 4, starts.wrapping_add(1));
    wr(HEAD, 0x4841_4e47);
    while rd(HEAD) == 0x4841_4e47 {
        wr(at + 16, timer());
        wr(at + 20, cycles());
    }
}
