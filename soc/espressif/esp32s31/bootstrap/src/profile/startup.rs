//! The S31 binding: owned parts, unchanged profiles and narrow HAL adapters.
use oer_ip_espressif_systimer_access_order::LatchStuck;
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_memory_placement::{Program, Rights};
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
use oer_soc_espressif_esp32s31_drivers_automatic_voltage as automatic_voltage;
use oer_soc_espressif_esp32s31_drivers_bias_reference as bias_reference;
use oer_soc_espressif_esp32s31_drivers_cache as cache;
use oer_soc_espressif_esp32s31_drivers_cpu_clock as cpu_clock;
use oer_soc_espressif_esp32s31_drivers_flash as flash;
use oer_soc_espressif_esp32s31_drivers_lp_clocks::fast;
use oer_soc_espressif_esp32s31_drivers_psram as psram;
use oer_soc_espressif_esp32s31_drivers_watchdog as watchdog;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{system_timer, usb_serial_jtag},
    system::boot,
    system::root::{Bootstrap, CoreVoltageParts, MainWatchdog0, Root},
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, Shares, holder, node};
use oer_soc_espressif_family_boot::boot_clock::BootClock;
use oer_soc_espressif_family_boot::psram::SensorCode;
use oer_soc_espressif_family_contracts_layout::starts::Stood;
use oer_soc_espressif_family_drivers_usb_serial_jtag::{device, early::Speaks};
use oer_soc_espressif_family_platform_bootstrap::startup::{BootProfile, Owners, Tuning};

type WatchdogParts = (
    MainWatchdog0,
    watchdog::RtcWatchdog,
    watchdog::SuperWatchdog,
);
type Watchdogs =
    watchdog::BootWatchdogs<MainWatchdog0, watchdog::RtcWatchdog, watchdog::SuperWatchdog>;
type ArmedWatchdogs =
    watchdog::BootWatchdogs<MainWatchdog0, watchdog::ArmedRtcWatchdog, watchdog::SuperWatchdog>;

/// The S31 cold-start profile, at the default CPU clock.
pub struct S31;

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The mask ROM's `g_saved_pc`, which it writes before any image runs.
    static STOOD: rom stood;
}

impl BootProfile for S31 {
    type Root = Root;
    type Console = usb_serial_jtag::ConsoleParts;
    type Early = usb_serial_jtag::EarlyConsole;
    type Timer = system_timer::BootstrapTimer;
    type Monotonic = BootClock<system_timer::SystimerCounter>;
    type Soc = boot::Soc;
    type RadioPower = oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply;
    type Brownout = oer_soc_espressif_esp32s31_drivers_brownout::BrownoutDetector;
    type AnalogBus = boot::AnalogBus;
    type AnalogBusOn<'a> = boot::AnalogBusOn<'a>;
    type LpFast = fast::LpFastClock;
    type LpCore = oer_soc_espressif_esp32s31_ip_pmu_block::LpCore;
    type Clock = boot::BootClockTree;
    type Active = oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower<
        oer_soc_espressif_esp32s31_ip_pmu_block::Plls,
    >;
    type CoreVoltage = CoreVoltageParts;
    type SharedPll = Share<node::Reference160, holder::Voltage>;
    type SharedClock = boot::SharedClockTree;
    type VoltageKept<'a> = Option<automatic_voltage::AutomaticVoltage<'a>>;
    type Psram = super::PsramOwners;
    type PsramSupply = oer_soc_espressif_esp32s31_ip_pmu_block::PsramSupplyLevel;
    type Caches = super::Caches;
    type Flash = super::FlashOwners;
    type TuningPages = super::TuningPages;
    type WatchdogParts = WatchdogParts;
    type Watchdogs = Watchdogs;
    type ArmedWatchdogs = ArmedWatchdogs;
    type SlowClock = super::SlowClockDevices;

    const BUDGET: boot::BootBudget = boot::BOOT_BUDGET;
    const LP_CORE_SLEEP: boot::BootWait = super::LP_CORE_SLEEP;
    const ENTROPY: oer_soc_espressif_family_boot::drivers::entropy::Profile<
        oer_portable_values_bounded::bits::U32<5>,
        oer_portable_values_bounded::bits::U32<9>,
    > = oer_soc_espressif_esp32s31_hal::peripherals::entropy::PROFILE;

    fn claim(rights: Rights<Program>) -> Root {
        Root::take(rights)
    }
    fn split(root: Root) -> Owners<Self> {
        let Bootstrap {
            rights,
            console,
            lp_core,
            timer,
            soc,
            radio_power,
            brownout,
            analog,
            main_watchdog0,
            rtc_watchdog,
            super_watchdog,
            clock,
            lp_fast_clock,
            active_power,
            psram,
            sensor,
            sensor_supply,
            supply_fuses,
            core_voltage,
            cache,
            cache_clock,
            flash,
            frequency_counter,
            calibration_clock,
        } = root.into_bootstrap();
        let (reference, _rights) = rights.next();
        Owners {
            console,
            lp_core,
            timer,
            soc,
            radio_power,
            brownout,
            analog,
            lp_fast: lp_fast_clock,
            clock,
            active: active_power,
            voltage: core_voltage,
            psram: super::PsramOwners {
                parts: psram,
                supply_fuses,
                sensor,
                sensor_supply,
            },
            caches: super::Caches {
                device: cache,
                clock: cache_clock,
            },
            flash: super::FlashOwners {
                flash: flash::Flash::new(flash.controller, flash.port, flash.clock),
                reference: super::TUNING_REFERENCE.take(reference),
            },
            watchdogs: (main_watchdog0, rtc_watchdog, super_watchdog),
            slow_clock: (frequency_counter, calibration_clock),
        }
    }
    fn set_up_console(
        console: &mut Self::Console,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<Text, oer_soc_espressif_family_boot::BootFailure> {
        match console.device.compare() {
            device::Found::AsWanted => Ok(text!("kept")),
            device::Found::Differs => {
                device::set_up(&mut console.device, || deadline.hold(super::CONSOLE_LEAVE))?;
                Ok(text!("set-up"))
            }
        }
    }
    fn early_writer(console: Self::Console, start: u8) -> Self::Early {
        usb_serial_jtag::EarlyConsole::new(console, Speaks::alone(start))
    }
    fn start_timer(timer: Self::Timer) -> Result<Self::Monotonic, LatchStuck> {
        BootClock::start_initial_latch_check(timer.open_clock())
    }
    fn hold_lp_core(core: &mut Self::LpCore) {
        core.hold();
    }
    fn select_lp_fast(
        clock: &mut Self::LpFast,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), oer_soc_espressif_family_boot::BootFailure> {
        Ok(fast::select(clock, &super::LP_FAST, deadline)?)
    }
    fn rest_radio_power(power: &mut Self::RadioPower, active: &mut Self::Active) {
        power.rest(active);
    }
    fn analog_on(bus: &mut Self::AnalogBus) -> Self::AnalogBusOn<'_> {
        bus.on()
    }
    fn stood() -> Stood {
        STOOD.try_lock().map_or([0; 2], |stood| {
            oer_portable_machine_mmio::read_volatile(&*stood)
        })
    }
    fn take_watchdogs((main0, rtc, super_watchdog): WatchdogParts) -> Watchdogs {
        watchdog::take_over(main0, rtc, super_watchdog)
    }
    fn reset_all(
        (_main0, rtc, _super_watchdog): WatchdogParts,
        _asked: oer_soc_espressif_family_platform_bootstrap::stage_word::WideResetAsked,
    ) {
        drop(watchdog::reset_all(rtc));
    }
    fn hand_off_watchdogs(watchdogs: ArmedWatchdogs) {
        watchdogs.hand_off();
    }
    fn arm_rtc_watchdog(
        watchdogs: Watchdogs,
        rate: oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
    ) -> Result<ArmedWatchdogs, oer_soc_espressif_family_boot::BootFailure> {
        let hold = watchdog::stage0_hold(rate.rate(), super::RTC_WATCHDOG_TIMEOUT)
            .ok_or(oer_soc_espressif_family_boot::BootFailure::RtcWatchdogHold)?;
        Ok(watchdogs.arm(hold))
    }
    fn take_caches(caches: &mut Self::Caches) -> Text {
        match cache::take(&mut caches.device, &mut caches.clock) {
            cache::CachesStart::Kept => text!("kept"),
            cache::CachesStart::AutoloadStopped => text!("autoload-stopped"),
        }
    }
    fn take_flash(
        flash: &mut Self::Flash,
        caches: &mut Self::Caches,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        oer_soc_espressif_family_boot::flash::FlashStart,
        oer_soc_espressif_family_boot::BootFailure,
    > {
        let flash = &mut flash.flash;
        match flash.compare() {
            flash::Found::AsWanted(start) => Ok(start),
            flash::Found::Differs(difference) => {
                let suspended = cache::suspend(
                    caches.device.instruction_cache::<{ cache::CORE_0 }>(),
                    &cache::SUSPEND,
                    deadline,
                )?;
                Ok(difference.set_up(&suspended, flash::IDLE_WAIT, deadline)?)
            }
        }
    }
    fn map_image(
        flash: &mut Self::Flash,
        image: oer_soc_espressif_family_boot::mmu::FlashImage,
        start: u32,
        end: u32,
    ) -> Result<
        oer_soc_espressif_family_boot::mmu::MappedImage,
        oer_soc_espressif_family_boot::BootFailure,
    > {
        flash.flash.map_image(image, start, end)
    }
    fn tune_flash(
        flash: &mut Self::Flash,
        caches: &mut Self::Caches,
        tuning: Tuning<Self::TuningPages>,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        oer_soc_espressif_family_boot::flash::FlashTiming,
        oer_soc_espressif_family_boot::BootFailure,
    > {
        let suspended = cache::suspend(
            caches.device.instruction_cache::<{ cache::CORE_0 }>(),
            &cache::SUSPEND,
            deadline,
        )?;
        flash.flash.tune(
            &suspended,
            flash::TuningRegion {
                flash_address: tuning.flash_address,
                mapped: tuning.mapped,
                reference: flash.reference,
            },
            flash::TuningProfile {
                flash: flash::FlashGeometry {
                    capacity: tuning.capacity,
                },
                timings: &boot::FLASH_TIMING_CANDIDATES,
                waits: super::TUNING_WAITS,
            },
            deadline,
        )
    }
    fn cpu_clock(
        clock: &mut Self::Clock,
        active: &mut Self::Active,
        voltage: &mut Self::CoreVoltage,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<Text, oer_soc_espressif_family_boot::BootFailure> {
        let profile = boot::CpuProfile::DEFAULT.clock();
        let start = cpu_clock::bring_up(
            cpu_clock::CpuClockDevices {
                clocks: &mut clock.clocks,
                divider: &mut clock.divider,
                gates: &mut clock.gates,
                power: &mut clock.power,
                active,
                supply: &mut voltage.supply,
            },
            profile.root,
            profile.dividers,
            profile.pll,
            super::CLOCK_WAITS,
            deadline,
        )
        .map_err(super::cpu_clock_failure)?;
        Ok(match start {
            cpu_clock::ClockStart::Kept => text!("kept"),
            cpu_clock::ClockStart::SetUp => text!("set-up"),
        })
    }
    fn hold_shared_pll(
        clock: Self::Clock,
        active: &mut Self::Active,
    ) -> (Self::SharedClock, Self::SharedPll) {
        let boot::BootClockTree {
            clocks,
            divider,
            memory_divider,
            mut gates,
            mut power,
        } = clock;
        // The other holders are the next program's: it gives the same shares out anew.
        let (trunk, Shares { voltage, .. }) =
            automatic_voltage::hold_baseband_pll(clocks, &mut power, &mut gates, active);
        let shared = boot::SharedClockTree {
            trunk,
            divider,
            memory_divider,
            gates,
            power,
        };
        (shared, voltage)
    }
    fn automatic_voltage<'a>(
        voltage: &'a mut Self::CoreVoltage,
        pll: Self::SharedPll,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        (
            Self::VoltageKept<'a>,
            oer_soc_espressif_family_boot::voltage::CoreVoltage,
        ),
        oer_soc_espressif_family_boot::BootFailure,
    > {
        use oer_soc_espressif_family_boot::voltage::{CoreVoltage, LoopStarted};
        let CoreVoltageParts {
            supply,
            monitor,
            clock: monitor_clock,
            fuses,
        } = voltage;
        // The vendor starts no loop on a chip without its calibration either.
        let Some(measured) = fuses.code_distance() else {
            return Ok((None, CoreVoltage::Fixed));
        };
        let driven = automatic_voltage::start(
            automatic_voltage::Devices {
                supply,
                monitor,
                clock: monitor_clock,
            },
            pll,
            automatic_voltage::LoopDistance::of(measured),
            super::VOLTAGE_WAITS,
            deadline,
        )?;
        let reading = driven.read();
        let started = LoopStarted {
            harts: reading.codes.harts.to_u8(),
            lp_system: reading.codes.lp_system.to_u8(),
            count: reading.count.get(),
        };
        Ok((Some(driven), CoreVoltage::Automatic(started)))
    }
    fn hand_off_voltage(kept: Self::VoltageKept<'_>) {
        if let Some(driven) = kept {
            driven.hand_off();
        }
    }
    fn slow_clock(
        owner: &mut Self::SlowClock,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
        oer_soc_espressif_family_boot::BootFailure,
    > {
        super::measure_slow_clock(owner, deadline)
    }
    fn publish(
        caches: &mut Self::Caches,
        start: u32,
        bytes: u32,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), oer_soc_espressif_family_boot::BootFailure> {
        let lines = cache::Lines::cover(start, bytes).map_err(super::lines_refused)?;
        Ok(cache::publish(
            &mut caches.device,
            lines,
            cache::SYNC,
            deadline,
        )?)
    }
    fn open_secondary_fetch(
        caches: &mut Self::Caches,
        harts: u32,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), oer_soc_espressif_family_boot::BootFailure> {
        if super::uses_second_core(harts) {
            cache::open_second_core(&mut caches.device, &cache::SUSPEND, deadline)?;
        }
        Ok(())
    }
    fn bias_reference(
        voltage: &Self::CoreVoltage,
        bus: &mut boot::AnalogBusOn<'_>,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        oer_soc_espressif_family_boot::bias::BiasTaken,
        oer_soc_espressif_family_boot::BootFailure,
    > {
        use bias_reference::Taken;
        use oer_soc_espressif_family_boot::bias::BiasTaken;
        let maker = voltage.fuses.bias_code();
        let taken = bias_reference::take(bus.master(), maker, super::BIAS_WAITS, deadline)
            .map_err(super::bias_failure)?;
        Ok(match taken {
            Taken::Maker(code) => BiasTaken::Maker { code: code.get() },
            Taken::Own { code, calibrations } => BiasTaken::Own {
                code: code.get(),
                calibrations: calibrations.to_u8(),
            },
        })
    }
    fn brownout(
        owner: &mut Self::Brownout,
        bus: &mut boot::AnalogBusOn<'_>,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), oer_soc_espressif_family_boot::BootFailure> {
        super::apply_brownout(owner, bus, deadline)
    }
    fn psram_supply(
        psram: &Self::Psram,
    ) -> (
        Self::PsramSupply,
        oer_soc_espressif_family_boot::psram::SupplyTaken,
    ) {
        super::psram_supply(psram.supply_fuses.measured())
    }
    fn psram(
        owners: super::PsramOwners,
        supply: Self::PsramSupply,
        clock: &mut Self::SharedClock,
        analog: &mut Self::AnalogBusOn<'_>,
        active: &mut Self::Active,
        caches: &mut Self::Caches,
        deadline: &boot::BootDeadline<'_, Self::Monotonic>,
    ) -> Result<
        (
            &'static mut [u8],
            oer_soc_espressif_family_boot::psram::ReadPointTaken,
        ),
        oer_soc_espressif_family_boot::BootFailure,
    > {
        let super::PsramOwners {
            parts,
            mut sensor,
            mut sensor_supply,
            ..
        } = owners;
        // On before the search and read behind it, so that its time is over by then. Its
        // guard switches it off as this function ends, on every way out.
        use oer_ip_espressif_tsens_block::Supply as _;
        let look = |sensor: &_, supply: &mut _| {
            fn look(
                sensor: &oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Sensor<
                    oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorPlacement,
                >,
                supply: &mut oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply,
            ) -> [u32; 3] {
                let clock = supply.measured_clock();
                let side = supply.observe_power_word();
                if clock & 1 == 0 {
                    supply.open_clock();
                }
                let own = sensor.measured();
                if clock & 1 == 0 {
                    supply.close_clock();
                }
                [clock, side, own]
            }
            look(sensor, supply)
        };
        let before = look(&sensor, &mut sensor_supply);
        drop(TemperatureSensor::take(&mut sensor, &mut sensor_supply));
        let behind = look(&sensor, &mut sensor_supply);
        let mut sensor = TemperatureSensor::take(&mut sensor, &mut sensor_supply);
        let mut settled = Ok(());
        let mut sensor = sensor.power_on(
            || settled = deadline.hold(super::SENSOR_SETTLE),
            deadline.clock(),
        );
        settled?;
        let at_power = sensor.measured_now();
        let words = [
            before[0], before[1], before[2], behind[0], behind[1], behind[2], at_power,
        ];
        let boot::PsramParts {
            clock: mut controller_clock,
            mut controller,
            mut port,
            mut pads,
            mmu,
        } = parts;
        let started = psram::bring_up(
            psram::PsramDevices {
                clocks: clock.trunk.clocks(),
                clock: &mut controller_clock,
                power: &mut clock.power,
                gates: &mut clock.gates,
                divider: &mut clock.memory_divider,
                active,
                analog: analog.master(),
                controller: &mut controller,
                port: &mut port,
                pads: &mut pads,
            },
            mmu,
            caches.device.sync_engine(),
            super::PSRAM.with_supply(supply),
            super::PSRAM_WAITS,
            deadline,
        )
        .map_err(|not_mapped| not_mapped.failure());
        let mut code = || {
            let mut sensor = sensor.settled_by(deadline.clock(), |left| {
                deadline.hold(boot::BootWait::new("temperature-sensor", left)?)
            })?;
            Ok::<_, oer_soc_espressif_family_boot::wait::WaitFailure>(SensorCode(
                sensor.reader().code().get(),
            ))
        };
        match started {
            Ok((memory, taken)) => {
                let code = code()?;
                if before[0] & 1 != 0 {
                    sensor.left(true);
                } else if before[2] >> 8 == 0 {
                    sensor.left(false);
                } else {
                    drop(sensor);
                }
                Ok((memory, super::read_point(taken, code, words)))
            }
            Err(failure) => Err(super::psram_failure(failure, code)),
        }
    }
}
