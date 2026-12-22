//! The S31 binding: owned parts, unchanged profiles and narrow HAL adapters.
use oer_chips_esp32s31_drivers_cpu_clock as cpu_clock;
use oer_chips_esp32s31_drivers_flash as flash;
use oer_chips_esp32s31_drivers_psram as psram;
use oer_chips_esp32s31_drivers_watchdog as watchdog;
use oer_chips_esp32s31_hal::{
    peripherals::{system_timer, usb_serial_jtag},
    system::boot,
    system::root::{Bootstrap, Root},
};
use oer_chips_family_drivers_system_timer::{LatchStuck, Monotonic};
use oer_chips_family_platform_bootstrap::startup::{BootProfile, Owners, Tuning};

type WatchdogParts = (
    watchdog::MainWatchdog0,
    watchdog::RtcWatchdog,
    watchdog::SuperWatchdog,
);
type Watchdogs = watchdog::BootWatchdogs<
    watchdog::MainWatchdog0,
    watchdog::RtcWatchdog,
    watchdog::SuperWatchdog,
>;
type ArmedWatchdogs = watchdog::BootWatchdogs<
    watchdog::MainWatchdog0,
    watchdog::ArmedRtcWatchdog,
    watchdog::SuperWatchdog,
>;

/// The S31 cold-start profile, at the default CPU clock.
pub struct S31;

impl BootProfile for S31 {
    type Port = oer_chips_esp32s31_hal::system::platform::Port;
    type Root = Root;
    type Console = usb_serial_jtag::ConsoleRegisters;
    type Timer = system_timer::BootstrapTimer;
    type Monotonic =
        Monotonic<system_timer::SystimerCounter, { system_timer::TICKS_PER_MICROSECOND }>;
    type Soc = boot::Soc;
    type Brownout = oer_chips_esp32s31_drivers_brownout::BrownoutDetector;
    type AnalogBus = boot::AnalogBus;
    type LpFast = boot::LpFastClock;
    type Clock = boot::BootClockTree;
    type Active =
        oer_chips_esp32s31_ip_pmu_block::ActivePower<oer_chips_esp32s31_ip_pmu_block::Plls>;
    type Psram = boot::PsramParts;
    type Cache = boot::CacheRegisters;
    type Flash = flash::Flash;
    type TuningPages = super::TuningPages;
    type WatchdogParts = WatchdogParts;
    type Watchdogs = Watchdogs;
    type ArmedWatchdogs = ArmedWatchdogs;
    type SlowClock = super::SlowClockDevices;

    const BUDGET: boot::BootBudget = boot::BOOT_BUDGET;
    const LP_FAST: oer_chips_family_boot::drivers::clock::LpFastProfile<boot::LpFastSource> =
        super::LP_FAST;
    const ENTROPY: oer_chips_family_boot::drivers::entropy::Profile<
        oer_portable_bounded::bits::U32<5>,
        oer_portable_bounded::bits::U32<9>,
    > = super::ENTROPY;
    const CACHE: boot::CacheGeometry<boot::CacheMap> = boot::CACHE_GEOMETRY;
    const CACHE_SYNC: boot::BootWait = boot::CACHE_SYNC;
    const SECONDARY_FETCH_WAITS: boot::SuspendWaits = boot::SUSPEND_WAITS;

    fn claim() -> Option<Root> {
        Root::take()
    }
    fn split(root: Root) -> Owners<Self> {
        let Bootstrap {
            console,
            timer,
            soc,
            brownout,
            analog,
            main_watchdog0,
            rtc_watchdog,
            super_watchdog,
            clock,
            lp_fast_clock,
            active_power,
            psram,
            cache,
            flash,
            frequency_counter,
            calibration_clock,
        } = root.into_bootstrap();
        Owners {
            console,
            timer,
            soc,
            brownout,
            analog,
            lp_fast: lp_fast_clock,
            clock,
            active: active_power,
            psram,
            cache,
            flash: flash::Flash::new(flash.controller, flash.port),
            watchdogs: (main_watchdog0, rtc_watchdog, super_watchdog),
            slow_clock: (frequency_counter, calibration_clock),
        }
    }
    fn install_console(console: Self::Console) -> Result<(), &'static str> {
        usb_serial_jtag::install(console).map_err(|_| "console-installed")
    }
    fn start_timer(timer: Self::Timer) -> Result<Self::Monotonic, LatchStuck> {
        Monotonic::start_initial_latch_check(timer.open_clock())
    }
    fn take_watchdogs((main0, rtc, super_watchdog): WatchdogParts) -> Watchdogs {
        watchdog::take_over(main0, rtc, super_watchdog)
    }
    fn hand_off_watchdogs(watchdogs: ArmedWatchdogs) {
        watchdogs.hand_off();
    }
    fn arm_rtc_watchdog(
        watchdogs: Watchdogs,
        rate: oer_chips_family_boot::slow_clock::SlowClockRate,
    ) -> Result<ArmedWatchdogs, oer_chips_family_boot::BootFailure> {
        let hold = watchdog::stage0_hold(rate.rate(), super::RTC_WATCHDOG_TIMEOUT)
            .ok_or(oer_chips_family_boot::BootFailure::RtcWatchdogHold)?;
        Ok(watchdogs.arm(hold))
    }
    fn take_flash(
        flash: &mut Self::Flash,
        clock: &mut Self::Clock,
        cache: &mut Self::Cache,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_chips_family_boot::flash::FlashStart, oer_chips_family_boot::BootFailure> {
        let lent = flash::Lent {
            keeper: &mut clock.clocks,
            cache,
        };
        flash.take(lent, super::TUNING_WAITS.take, deadline)
    }
    fn map_image(
        flash: &mut Self::Flash,
        image: oer_chips_family_boot::mmu::FlashImage,
        start: u32,
        end: u32,
    ) -> Result<oer_chips_family_boot::mmu::MappedImage, oer_chips_family_boot::BootFailure> {
        flash.map_image(image, start, end)
    }
    fn tune_flash(
        flash: &mut Self::Flash,
        clock: &mut Self::Clock,
        cache: &mut Self::Cache,
        tuning: Tuning<Self::TuningPages>,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_chips_family_boot::flash::FlashTiming, oer_chips_family_boot::BootFailure> {
        flash.tune(
            flash::Lent {
                keeper: &mut clock.clocks,
                cache,
            },
            flash::FlashGeometry {
                capacity: tuning.capacity,
            },
            flash::TuningRegion {
                flash_address: tuning.flash_address,
                mapped: tuning.mapped,
                reference: tuning.scratch,
            },
            &boot::FLASH_TIMING_CANDIDATES,
            super::TUNING_WAITS,
            deadline,
        )
    }
    fn cpu_clock(
        clock: &mut Self::Clock,
        active: &mut Self::Active,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<&'static str, oer_chips_family_boot::BootFailure> {
        let profile = boot::CpuProfile::DEFAULT.clock();
        let start = cpu_clock::bring_up(
            cpu_clock::CpuClockDevices {
                clocks: &mut clock.clocks,
                divider: &mut clock.divider,
                gates: &mut clock.gates,
                power: &mut clock.power,
                active,
            },
            profile.root,
            profile.dividers,
            profile.pll,
            super::CLOCK_WAITS,
            deadline,
        )
        .map_err(super::cpu_clock_failure)?;
        Ok(start.word())
    }
    fn slow_clock(
        owner: &mut Self::SlowClock,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_chips_family_boot::slow_clock::SlowClockRate, oer_chips_family_boot::BootFailure>
    {
        super::measure_slow_clock(owner, deadline)
    }
    fn brownout(
        owner: &mut Self::Brownout,
        bus: &mut boot::AnalogBusOn<'_>,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), oer_chips_family_boot::BootFailure> {
        super::apply_brownout(owner, bus, deadline)
    }
    fn psram(
        parts: boot::PsramParts,
        clock: &mut Self::Clock,
        analog: &mut Self::AnalogBus,
        active: &mut Self::Active,
        cache: &mut Self::Cache,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<&'static mut [u8], oer_chips_family_boot::BootFailure> {
        let boot::PsramParts {
            mut controller,
            mut port,
            mut pads,
            mmu,
        } = parts;
        psram::bring_up(
            psram::PsramDevices {
                clocks: &mut clock.clocks,
                power: &mut clock.power,
                gates: &mut clock.gates,
                active,
                analog,
                controller: &mut controller,
                port: &mut port,
                pads: &mut pads,
            },
            mmu,
            cache,
            Self::CACHE,
            super::PSRAM,
            super::PSRAM_WAITS,
            deadline,
        )
        .map_err(|not_mapped| super::psram_failure(not_mapped.failure()))
    }
}
