//! The steps of the cold start that are more than one call of a driver: each gives a driver its devices and
//! the profile's values, and turns its answer into the boot's word for it. Their order is `start.rs`'s.
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_values_address_space::{Address, Offset};
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
use oer_soc_espressif_esp32s31_drivers_automatic_voltage as automatic_voltage;
use oer_soc_espressif_esp32s31_drivers_baseband_pll as baseband_pll;
use oer_soc_espressif_esp32s31_drivers_bias_reference as bias_reference;
use oer_soc_espressif_esp32s31_drivers_cache as cache;
use oer_soc_espressif_esp32s31_drivers_cpu_clock as cpu_clock;
use oer_soc_espressif_esp32s31_drivers_flash as flash;
use oer_soc_espressif_esp32s31_drivers_psram as psram;
use oer_soc_espressif_esp32s31_drivers_watchdog as watchdog;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{system_timer::SystimerCounter, usb_serial_jtag},
    system::boot,
    system::root::{CoreVoltageParts, MainWatchdog0},
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, Shares, holder, node};
use oer_soc_espressif_esp32s31_ip_pmu_block::PsramSupplyLevel;
use oer_soc_espressif_family_boot::boot_clock::BootClock;
use oer_soc_espressif_family_boot::psram::SensorCode;
use oer_soc_espressif_family_boot::{BootFailure, wait::BootDeadline};
use oer_soc_espressif_family_drivers_usb_serial_jtag::device;
use oer_soc_espressif_family_starts::words::Stood;

/// The boot's deadline, by the system timer.
pub(crate) type Deadline<'a> = BootDeadline<'a, BootClock<SystimerCounter>>;
/// The PLLs' power in the PMU's active state.
type Active = oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower<
    oer_soc_espressif_esp32s31_ip_pmu_block::Plls,
>;
/// The loop's right to run from the PLL that is held for more than one block.
type VoltagesPll = Share<node::Reference160, holder::Voltage>;
type Watchdogs = watchdog::BootWatchdogs<
    super::Group0,
    MainWatchdog0,
    watchdog::RtcWatchdog,
    watchdog::SuperWatchdog,
>;
type ArmedWatchdogs = watchdog::BootWatchdogs<
    watchdog::GroupShut,
    MainWatchdog0,
    watchdog::ArmedRtcWatchdog,
    watchdog::SuperWatchdog,
>;

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The mask ROM's `g_saved_pc`, which it writes before any image runs.
    static STOOD: rom stood;
}

/// Compare the console that the loader or the program before left, and set it up where it
/// differs, which waits: the word for which of the two.
///
/// # Errors
/// The boot's deadline does not hold the wait. The console was set up all the same.
pub(crate) fn set_up_console(
    console: &mut usb_serial_jtag::ConsoleParts,
    deadline: &Deadline<'_>,
) -> Result<Text, BootFailure> {
    match console.device.compare() {
        device::Found::AsWanted => Ok(text!("kept")),
        device::Found::Differs => {
            device::set_up(&mut console.device, || deadline.hold(super::CONSOLE_LEAVE))?;
            Ok(text!("set-up"))
        }
    }
}

/// Where each hart stood at its last reset, as the mask ROM kept it: none of a chip
/// whose ROM keeps none.
pub(crate) fn stood() -> Stood {
    STOOD.try_lock().map_or([0; 2], |stood| {
        oer_portable_machine_mmio::read_volatile(&*stood)
    })
}

/// Arm the RTC watchdog as the bootstrap's backstop, its hold counted
/// on the slow clock measured at `rate`.
///
/// # Errors
/// [`BootFailure::RtcWatchdogHold`](oer_soc_espressif_family_boot::BootFailure::RtcWatchdogHold)
/// when the rate gives the timeout no hold the chip's word carries;
/// nothing is written, and the RTC watchdog stays as the loader left it.
pub(crate) fn arm_rtc_watchdog(
    watchdogs: Watchdogs,
    rate: oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
) -> Result<ArmedWatchdogs, BootFailure> {
    let hold = watchdog::stage0_hold(rate.rate(), super::RTC_WATCHDOG_TIMEOUT)
        .ok_or(BootFailure::RtcWatchdogHold)?;
    Ok(watchdogs.arm(hold))
}

/// Take the L1 caches with the chip's cache driver, into its known
/// state: the driver's word for how it found them.
pub(crate) fn take_caches(caches: &mut super::Caches) -> Text {
    match cache::take(&mut caches.device, &mut caches.clock) {
        cache::CachesStart::Kept => text!("kept"),
        cache::CachesStart::AutoloadStopped => text!("autoload-stopped"),
    }
}

/// Take the flash's controllers with the chip's flash driver, the fetch
/// suspended through `caches` where the
/// driver found a difference to set up: what it found and so did.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn take_flash(
    flash: &mut super::FlashOwners,
    caches: &mut super::Caches,
    deadline: &Deadline<'_>,
) -> Result<oer_soc_espressif_family_boot::flash::FlashStart, BootFailure> {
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

/// Move the flash to its tuned clock and timing with the chip's flash
/// driver, the fetch suspended through `caches` for the whole sweep.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn tune_flash(
    flash: &mut super::FlashOwners,
    caches: &mut super::Caches,
    flash_address: Address<oer_soc_espressif_family_boot::mmu::Flash>,
    (mapped, capacity): (&'static super::TuningPages, Offset),
    deadline: &Deadline<'_>,
) -> Result<oer_soc_espressif_family_boot::flash::FlashTiming, BootFailure> {
    let suspended = cache::suspend(
        caches.device.instruction_cache::<{ cache::CORE_0 }>(),
        &cache::SUSPEND,
        deadline,
    )?;
    flash.flash.tune(
        &suspended,
        flash::TuningRegion {
            flash_address,
            mapped,
            reference: flash.reference,
        },
        flash::TuningProfile {
            flash: flash::FlashGeometry { capacity },
            timings: &flash::TIMING_CANDIDATES,
            waits: super::TUNING_WAITS,
        },
        deadline,
    )
}

/// Bring the CPU clock to the image's profile with the chip's CPU clock
/// driver, over the devices of `clock` and `active`, the regulators of `voltage` at
/// their known code first: the driver's word for how it started.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn cpu_clock(
    clock: &mut boot::BootClockTree,
    active: &mut Active,
    voltage: &mut CoreVoltageParts,
    deadline: &Deadline<'_>,
) -> Result<Text, BootFailure> {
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
        cpu_clock::WAITS,
        deadline,
    )
    .map_err(super::cpu_clock_failure)?;
    Ok(match start {
        cpu_clock::ClockStart::Kept => text!("kept"),
        cpu_clock::ClockStart::SetUp => text!("set-up"),
    })
}

/// Bring the PLL on that the flash, the console and the radio run from, over `clock` and
/// `active`, whatever stage left it running or off and whatever this chip carries: one set-up, its calibration
/// awaited. It gives the tree as it is once somebody runs from it, and the loop's right to.
///
/// # Errors
/// The calibration did not end, as the bootstrap reports it.
pub(crate) fn shared_pll(
    mut clock: boot::BootClockTree,
    active: &mut Active,
    deadline: &Deadline<'_>,
) -> Result<(boot::SharedClockTree, VoltagesPll), BootFailure> {
    // MEASURE: how the start found the PLL, before it writes a word of it.
    let [power, power_i2c] = active.keeps_baseband_pll();
    let found = [
        clock.gates.bbpll_480m_is_open(),
        power,
        power_i2c,
        clock.clocks.observe_reference_160m()
            == oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ClockGate::Enabled,
        clock.clocks.baseband_pll_calibrated(),
        clock.clocks.baseband_pll_calibration_is_stopped(),
    ]
    .into_iter()
    .rev()
    .fold(0_u32, |bits, is_set| bits << 1 | u32::from(is_set));
    let before = deadline.remaining();
    let devices = baseband_pll::Devices {
        clocks: &mut clock.clocks,
        gates: &mut clock.gates,
        power: &mut clock.power,
        active,
    };
    let last = baseband_pll::bring_up(devices, deadline)?;
    let took = before
        .saturating_sub(deadline.remaining())
        .as_micros()
        .min(0xff) as u32;
    oer_soc_espressif_family_platform_bootstrap::stage_word::saw([Some(found | took << 16), None]);
    // The other holders are the next program's: it gives the same shares out anew.
    let (shared, Shares { voltage, .. }) = clock.share_out(last);
    Ok((shared, voltage))
}

/// Give the regulators of `voltage` to the loop, which runs from `pll`, on a chip that
/// carries what the loop needs: the loop running, and the boot's word of what drives.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it; the regulators are at their known
/// code then.
pub(crate) fn automatic_voltage<'a>(
    voltage: &'a mut CoreVoltageParts,
    pll: &'a mut VoltagesPll,
    deadline: &Deadline<'_>,
) -> Result<
    (
        Option<automatic_voltage::AutomaticVoltage<'a>>,
        oer_soc_espressif_family_boot::voltage::CoreVoltage,
    ),
    BootFailure,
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
        automatic_voltage::WAITS,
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

/// Publish `code`, written through the data cache, to instruction fetch with the chip's cache driver.
///
/// # Errors
/// A range the caches' engine does not take, or the driver's failure.
pub(crate) fn publish(
    caches: &mut super::Caches,
    code: &[u8],
    deadline: &Deadline<'_>,
) -> Result<(), BootFailure> {
    let lines = cache::Lines::cover(
        Address::new(code.as_ptr() as u32),
        Offset::new(code.len() as u32),
    )
    .map_err(super::lines_refused)?;
    Ok(cache::publish(
        &mut caches.device,
        lines,
        cache::SYNC,
        deadline,
    )?)
}

/// Open the instruction bus of each secondary hart in `harts` with the
/// chip's cache driver; a hart not in it keeps its bus as it is.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn open_secondary_fetch(
    caches: &mut super::Caches,
    harts: oer_soc_espressif_family_platform_bootstrap::UsedHarts,
    deadline: &Deadline<'_>,
) -> Result<(), BootFailure> {
    if harts.uses(cache::CORE_1 as u32) {
        cache::open_second_core(&mut caches.device, &cache::SUSPEND, deadline)?;
    }
    Ok(())
}

/// Set the bias reference with the chip's driver over `bus`, lent on: the code that the
/// chip's maker measured, which `voltage`'s fuses hold, or a calibration of its own that
/// did not fail. Before anything rests on it that a start sets up.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn bias_reference(
    voltage: &CoreVoltageParts,
    bus: &mut boot::AnalogBusOn<'_>,
    deadline: &Deadline<'_>,
) -> Result<oer_soc_espressif_family_boot::bias::BiasTaken, BootFailure> {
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

/// Bring the board's PSRAM up at `supply` with the chip's PSRAM driver over
/// `psram`'s devices, `clock`, `active` and the analog bus lent, the bus on, and its
/// window's lines dropped from the data cache through `caches`: the PSRAM's bytes, lent
/// once, and the point it is read at from here on, with the die's temperature at the
/// search for it.
///
/// # Errors
/// The driver's failure, as the bootstrap reports it.
pub(crate) fn psram(
    owners: super::PsramOwners,
    supply: PsramSupplyLevel,
    clock: &mut boot::SharedClockTree,
    analog: &mut boot::AnalogBusOn<'_>,
    active: &mut Active,
    caches: &mut super::Caches,
    deadline: &Deadline<'_>,
) -> Result<
    (
        &'static mut [u8],
        oer_soc_espressif_family_boot::psram::ReadPointTaken,
    ),
    BootFailure,
> {
    let super::PsramOwners {
        parts,
        mut sensor,
        mut sensor_supply,
    } = owners;
    // On before the search and read behind it, so that its time is over by then. Its
    // guard switches it off as this function ends, on every way out.
    let mut sensor = TemperatureSensor::take(&mut sensor, &mut sensor_supply);
    let mut settled = Ok(());
    let mut sensor = sensor.power_on(
        || settled = deadline.hold(super::SENSOR_SETTLE),
        deadline.clock(),
    );
    settled?;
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
            deadline.hold(oer_soc_espressif_family_boot::wait::BootWait::new(
                "temperature-sensor",
                left,
            )?)
        })?;
        Ok::<_, oer_soc_espressif_family_boot::wait::WaitFailure>(SensorCode(
            sensor.reader().code().get(),
        ))
    };
    match started {
        Ok((memory, taken)) => Ok((memory, super::read_point(taken, code()?))),
        Err(failure) => Err(super::psram_failure(failure, code)),
    }
}
