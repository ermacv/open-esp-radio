//! S31 profiles and cold-start platform binding, separate from HAL atoms.
#![forbid(unsafe_code)]
use oer_portable_memory_placement::Place;
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Hertz, Ticks};
use oer_soc_espressif_esp32s31_drivers_bias_reference as bias_reference;
use oer_soc_espressif_esp32s31_drivers_brownout as brownout;
use oer_soc_espressif_esp32s31_drivers_cache as cache;
use oer_soc_espressif_esp32s31_drivers_flash as flash;
use oer_soc_espressif_esp32s31_drivers_lp_clocks::{
    fast::{self, LpFastSource},
    slow,
};
use oer_soc_espressif_esp32s31_drivers_psram as psram;
use oer_soc_espressif_esp32s31_hal::peripherals::efuse::{MeasuredSupply, SupplyFuseRegisters};
use oer_soc_espressif_esp32s31_hal::system::{
    boot::{self, XTAL},
    root::ProgramRight,
};
use oer_soc_espressif_esp32s31_ip_pmu_block::PsramSupplyLevel;
use oer_soc_espressif_esp32s31_knowledge::{
    devices::PSRAM_SUPPLY,
    supply::{Microvolts, SupplyRange},
};
use oer_soc_espressif_family_boot::psram::{SensorCode, SupplyCodes, SupplyTaken};
use oer_soc_espressif_family_boot::{cache::CacheFailure, drivers::entropy, wait::BootWait};

include!(concat!(env!("OUT_DIR"), "/lp-fast-source.rs"));

/// How long the third core may still write once its sleep is asked for: the longest a
/// settle may be, over three times what was seen.
///
/// SOURCE: HW_S31_LP_CORE_RESETS_20261224 (its last write 5.5 us after the request).
pub const LP_CORE_SLEEP: BootWait = const {
    match BootWait::new("lp-core-sleep", Duration::from_micros(20)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

const _: () = {
    if !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET.admits(LP_CORE_SLEEP) {
        panic!("the boot budget admits the third core's sleep");
    }
};

/// How long the console is off the host's bus where the start has to set it up.
pub const CONSOLE_LEAVE: BootWait = const {
    use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::LEAVE;
    match BootWait::new("console-leave", LEAVE) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

const _: () = {
    if !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET.admits(CONSOLE_LEAVE) {
        panic!("the boot budget admits the console's leave");
    }
};

/// SOURCE: ESP-IDF 4d59230d `rtc_clk.c:122-126`, `soc/rtc.h:56`:
/// `SOC_DELAY_RTC_FAST_CLK_SWITCH`, 3 µs after the selector write.
pub const LP_FAST: fast::Profile = fast::Profile {
    source: LP_FAST_SOURCE,
    settle: const {
        match BootWait::new("lp-fast-switch", Duration::from_micros(3)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero LP-fast settle"),
        }
    },
};

/// The timing sweep's waits.
pub const TUNING_WAITS: flash::TuningWaits = flash::TuningWaits {
    command: boot::COMMAND_WAIT,
    idle: flash::IDLE_WAIT,
};

const _: () = {
    if !boot::BOOT_BUDGET.admits(flash::IDLE_WAIT) {
        panic!("the boot budget admits the wait for the flash controllers at rest");
    }
};

const _: () = {
    let budget = boot::BOOT_BUDGET;
    let cache::SuspendWaits {
        autoload,
        preload,
        sync,
        lock,
        freeze,
        thaw,
    } = cache::SUSPEND;
    if !budget.admits(autoload)
        || !budget.admits(preload)
        || !budget.admits(sync)
        || !budget.admits(lock)
        || !budget.admits(freeze)
        || !budget.admits(thaw)
        || !budget.admits(cache::SYNC)
    {
        panic!("the boot budget admits the caches' waits");
    }
};

/// The flash pages the timing sweep compares: the layout's tuning span.
pub type TuningPages = [flash::TuningPage; TUNING_PAGES];

/// The flash with what its timing sweep compares it with.
pub struct FlashOwners {
    pub flash: flash::Flash,
    /// The sweep's reference: too large for a frame, and read by nobody once the flash is tuned.
    pub reference: &'static mut TuningPages,
}

/// Where the sweep's reference lies: in the bootstrap's own memory, which is the program's
/// after the hand-over.
pub static TUNING_REFERENCE: Place<ProgramRight, TuningPages> = Place::new([[0; _]; TUNING_PAGES]);

/// The tuning span's whole pages. The sweep's page is the family's fact the
/// linker script aligns the span to; the driver keeps its own constant, held
/// equal here.
pub const TUNING_PAGES: usize = const {
    let bytes = oer_soc_espressif_esp32s31_platform_layout::LAYOUT.flash_tuning_reference_bytes;
    let page = flash::TUNING_PAGE_BYTES;
    if oer_soc_espressif_esp32s31_platform_layout::LINK.flash_tuning_page_bytes != page {
        panic!("the flash tuning sweep's page differs from the layout's");
    }
    if !bytes.is_multiple_of(page) {
        panic!("the flash tuning span is whole pages");
    }
    (bytes / page) as usize
};

/// The CPU clock's set-up's waits.
pub const CLOCK_WAITS: oer_soc_espressif_esp32s31_drivers_cpu_clock::ClockWaits =
    oer_soc_espressif_esp32s31_drivers_cpu_clock::ClockWaits {
        // ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_clk.c:144`
        // polls `clk_ll_cpll_calibration_is_done` without a limit.
        calibration: const {
            match BootWait::new("cpll-calibration", Duration::from_millis(1)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        // SOURCE: ESP-IDF 4d80c1b2
        // `components/esp_hw_support/port/esp32s31/rtc_clk.c:145`:
        // 10 µs after calibration completes ("wait for true stop").
        calibration_settle: const {
            match BootWait::new("cpll-settle", Duration::from_micros(10)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        // ESP-IDF 4d80c1b2 `clk_tree_ll.h:602-606` (`clk_ll_bus_update`) polls
        // `SOC_CLK_UPDATE` without a limit.
        update: const {
            match BootWait::new("clock-update", Duration::from_micros(100)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
    };

const _: () = {
    let budget = oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET;
    if !budget.admits(CLOCK_WAITS.calibration)
        || !budget.admits(CLOCK_WAITS.calibration_settle)
        || !budget.admits(CLOCK_WAITS.update)
    {
        panic!("the boot budget admits the CPU clock's waits");
    }
};

/// The board's PSRAM: the layout's PSRAM region's size (the module's), and the
/// memory PLL's analog values the HAL names.
pub const PSRAM: psram::PsramProfile = const {
    let size = match psram::Size::new(
        oer_soc_espressif_esp32s31_platform_layout::LAYOUT
            .psram
            .length() as usize,
    ) {
        Ok(size) => size,
        Err(_) => panic!("the layout's PSRAM fits the PSRAM window"),
    };
    match psram::PsramProfile::octal(
        size,
        psram::MemoryPllAnalog {
            capacitor: boot::MEMORY_PLL_IR_CAL_EXT_CAP,
            enable: boot::MEMORY_PLL_IR_CAL_ENX_CAP_SET,
            reference: boot::MEMORY_PLL_DHREF,
            disable: boot::MEMORY_PLL_IR_CAL_ENX_CAP_CLEAR,
        },
        READ_SEARCH,
    ) {
        Ok(profile) => profile,
        Err(_) => panic!("the PSRAM holds a cache line"),
    }
};

/// The bias reference's waits.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_OCODE, `calibrate_ocode`: 10 ms for a calibration;
/// HW_S31_BIAS_REFERENCE_20261225: 1.6 ms the longest seen. The bus's is the detector's.
pub const BIAS_WAITS: bias_reference::Waits = bias_reference::Waits {
    bus: const {
        match BootWait::new("bias-bus", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    calibration: const {
        match BootWait::new("bias-calibration", Duration::from_millis(10)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

const _: () = {
    let budget = boot::BOOT_BUDGET;
    if !budget.admits(BIAS_WAITS.bus) || !budget.admits(BIAS_WAITS.calibration) {
        panic!("the boot budget admits the bias reference's waits");
    }
};

/// The boot's failure of the bias reference's: a wait by its name, a reference that no
/// calibration sets as itself.
pub const fn bias_failure(
    failure: bias_reference::BiasFailure,
) -> oer_soc_espressif_family_boot::BootFailure {
    use bias_reference::BiasFailure;
    use oer_soc_espressif_family_boot::BootFailure;
    match failure {
        BiasFailure::Bus(fault) => BootFailure::Wait(fault.exhausted),
        BiasFailure::Calibration(wait) => BootFailure::Wait(wait),
        BiasFailure::Stuck(_) => BootFailure::BiasReference,
    }
}

/// The settles of the loop's start.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP: 10 µs behind the clocks, the loop's set-up and the
/// pump's, 30 µs behind the loop's timer, and 1 ms behind all of it.
pub const VOLTAGE_WAITS: oer_soc_espressif_esp32s31_drivers_automatic_voltage::Waits =
    oer_soc_espressif_esp32s31_drivers_automatic_voltage::Waits {
        settle: const {
            match BootWait::new("voltage-settle", Duration::from_micros(10)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        loop_start: const {
            match BootWait::new("voltage-loop", Duration::from_micros(30)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        started: const {
            match BootWait::new("voltage-started", Duration::from_millis(1)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
    };

const _: () = {
    let budget = boot::BOOT_BUDGET;
    if !budget.admits(VOLTAGE_WAITS.settle)
        || !budget.admits(VOLTAGE_WAITS.loop_start)
        || !budget.admits(VOLTAGE_WAITS.started)
    {
        panic!("the boot budget admits the automatic voltage's settles");
    }
};

/// The caches with the word of their clocks.
pub struct Caches {
    pub device: cache::L1Cache,
    pub clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CacheClock,
}

/// The PSRAM's owners as the bootstrap holds them until its bring-up: its devices, and
/// beside them the word of the supply that the chip's maker measured.
pub struct PsramOwners {
    pub parts: boot::PsramParts,
    pub supply_fuses: SupplyFuseRegisters,
    /// What tells how warm the die is at the search of the read point.
    pub sensor: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureDevice,
    /// The analog side the sensor stands on.
    pub sar: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SarSide,
}

/// The least width of the PSRAM's read window, in points of the walk, that a start goes on
/// with: a point and four to either side. One is for the step between the window that the
/// command port sees and the cache's, one for the soft point at an end, two for the drift
/// with the temperature and the voltage while a program runs, which nothing follows yet and
/// nobody has measured.
///
/// SOURCE: a policy value. Three boards have sixteen points
/// (HW_S31_PSRAM_READ_WINDOW_20261225), all at 19 to 38 degrees.
pub const READ_WINDOW_LEAST: u32 = 9;

/// The blocks of 128 octets read at each point, each with its own data.
///
/// Sixty and not more, since the search is paid for at every start and a start takes the
/// middle of the window: an end that is told wrong by a point moves the middle by half a
/// one, with some eight points left to either end. More blocks find a soft end more
/// often, one block of a hundred wrong in two starts of three with a hundred of them and in
/// somewhat less than half with sixty, and change little of what is taken. A search takes
/// 15.5 ms so, and 25.9 ms with a hundred.
///
/// SOURCE: a policy value; HW_S31_PSRAM_READ_WINDOW_20261225,
/// HW_S31_PSRAM_READ_POINT_AT_A_START_20261225.
pub const READ_BLOCKS: u32 = 60;

/// The search of the PSRAM's read point.
const READ_SEARCH: psram::read_point::ReadSearch =
    match psram::read_point::ReadSearch::new(READ_WINDOW_LEAST, READ_BLOCKS) {
        Some(search) => search,
        None => panic!("the walk has the least width and the die the blocks"),
    };

/// The reset of the temperature sensor's analog side held before its power.
pub const SENSOR_SETTLE: BootWait = const {
    let settle =
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SAR_I2C_RESET_SETTLE;
    match BootWait::new("temperature-sensor-reset", settle.limit()) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The voltages that the maker's pair may name by the vendor's formula and be taken: a
/// guard against nonsense in an eFuse and against nothing else. A policy value, with no
/// datasheet behind it.
///
/// It is no range of the PSRAM's. A pair is burnt because this chip's regulator does not
/// keep to the formula: the codes 6 and 4 name 1.60 V by it and give 1.8 V where they were
/// measured, and there the computed pair would give 2.02 V, above the most the part bears.
const MEASURED_SUPPLY_NAMES: SupplyRange = SupplyRange {
    least: Microvolts::from_millivolts(1_500),
    most: Microvolts::from_millivolts(2_100),
};

/// The level the PSRAM is supplied at on this chip, and which it is: the one `measured` by
/// the chip's maker, or the computed one, on a chip that was not measured and on one whose
/// pair is refused: a code of it is zero, or the pair names a voltage outside
/// [`MEASURED_SUPPLY_NAMES`]. The codes come from outside this program: a chip whose eFuse
/// holds nonsense starts as it did without them.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h` (`ldo_ll_voltage_to_dref_mul`: the
/// measured pair where neither code is zero, the computed one otherwise). The bound is ours.
pub fn psram_supply(measured: Option<MeasuredSupply>) -> (PsramSupplyLevel, SupplyTaken) {
    let Some(measured) = measured else {
        return (PSRAM.supply(), SupplyTaken::Computed);
    };
    let level = PsramSupplyLevel {
        dref: measured.reference,
        mul: measured.multiplier,
    };
    let codes = SupplyCodes {
        reference: measured.reference.to_u8(),
        multiplier: measured.multiplier.to_u8(),
    };
    let burnt = codes.reference != 0 && codes.multiplier != 0;
    if burnt && MEASURED_SUPPLY_NAMES.holds(level.voltage()) {
        (level, SupplyTaken::Measured(codes))
    } else {
        (PSRAM.supply(), SupplyTaken::Refused(codes))
    }
}

const _: () = {
    if !PSRAM_SUPPLY.holds(PSRAM.supply().voltage()) {
        panic!("the PSRAM runs at the computed supply");
    }
};

/// The PSRAM bring-up's waits.
pub const PSRAM_WAITS: psram::PsramWaits = psram::PsramWaits {
    // SOURCE: ESP-IDF 4d80c1b2
    // `components/esp_hw_support/port/esp32s31/Kconfig.ldo:35-38`
    // (1000 µs) and `components/esp_hw_support/ldo/esp_ldo_regulator.c:92-119`
    // (current limit off before the voltage-stable delay).
    supply_settle: const {
        match BootWait::new("psram-supply", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    // The vendor's `clk_ll_mpll_set_config` (ESP-IDF b30ad8ba `clk_tree_ll.h:551`)
    // polls without a limit; the CPU PLL's bound is kept for this one. From its power
    // to its calibration's end the PLL took 2591 cycles of the CPU, 8.1 us at 320 MHz
    // (HW_S31_MPLL_START_20261224).
    memory_pll_calibration: const {
        match BootWait::new("psram-mpll-calibration", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    // The longest a settle may be. SOURCE: ESP-IDF b30ad8ba `clk_tree_ll.h:549-553` and
    // what follows it: his code takes at least 8.7 us from the divider's last write to the
    // function clock, by a count of its instructions, and names no time.
    memory_pll_rate: const {
        match BootWait::new("psram-mpll-rate", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    // Ours, as the threshold's of the brownout: the vendor's `regi2c_write_mask` waits
    // without a bound.
    memory_pll_transaction: const {
        match BootWait::new("psram-mpll-analog", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    transaction: psram::TRANSACTION_WAIT,
    cache_sync: cache::SYNC,
};

const _: () = {
    let budget = oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET;
    if !budget.admits(PSRAM_WAITS.supply_settle)
        || !budget.admits(PSRAM_WAITS.memory_pll_calibration)
        || !budget.admits(PSRAM_WAITS.memory_pll_rate)
        || !budget.admits(PSRAM_WAITS.memory_pll_transaction)
        || !budget.admits(PSRAM_WAITS.transaction)
    {
        panic!("the boot budget admits the PSRAM bring-up's waits");
    }
};

/// SOURCE: ESP-IDF 4d59230d `brownout.c`, `brownout_hal.c`,
/// `esp32s31/brownout_ll.h`, `esp32s31/Kconfig.power`: mode 0 hardware
/// system reset, flash/RF power-down, waits 2/0x3ff, the threshold's
/// level `ESP_BROWNOUT_DET_LVL_SEL_7` (about 2.4 V), the S31 default.
/// The 1 ms bound is ours and bounds each of the threshold write's four
/// waits, under the boot's deadline; the vendor's `regi2c_write_mask` waits
/// without a bound.
pub const BROWNOUT: brownout::Profile = brownout::Profile {
    settings: brownout::Mode0Settings {
        interrupt_wait: U32::constant::<2>(),
        reset_wait: U32::constant::<0x3ff>(),
        flash: brownout::FlashAction::FlashSuspended,
        rf: brownout::RfAction::RfPoweredDown,
        reset: brownout::ResetAction::Reset,
        reset_level: brownout::ResetLevel::System,
    },
    level: brownout::Level::Mv2400,
    threshold_wait: const {
        match BootWait::new("bod-threshold", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero threshold bound"),
        }
    },
};

/// SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-178`:
/// noise source/position 0x10, repetition/adaptive cutoffs 0x1f/0x12,
/// 1024 startup health-test samples.
pub const ENTROPY: entropy::Profile<U32<5>, U32<9>> = entropy::Profile {
    noise_source: U32::constant::<0x10>(),
    noise_position: U32::constant::<0x10>(),
    repetition_cutoff: U32::constant::<0x1f>(),
    adaptive_cutoff: U32::constant::<0x12>(),
    startup_samples: 1024,
};

/// The RTC watchdog's timeout while the bootstrap runs: the reset follows
/// this long after the bootstrap arms it, and again after the hand-off feeds it,
/// unless the runtime arms its own first. A value of the owner's policy.
pub const RTC_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(9);

// The watchdog resets the chip only after the boot's deadline and the
// failure line that reports it: the deadline's budget plus the longest an
// early console record waits for room. A faster CPU waits shorter.
const _: () = {
    let deadline = oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET.duration();
    let record = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::EARLY_RECORD_LONGEST;
    if !deadline
        .saturating_add(record)
        .is_shorter_than(RTC_WATCHDOG_TIMEOUT)
    {
        panic!("the RTC watchdog's timeout lies past the boot's deadline and its failure line");
    }
};

/// What a start takes from its first wait to its hand-off beside its lines and its image's
/// staging, more than twice the longest that a stand has shown where the console was read,
/// with the search of the PSRAM's read point, some 16 ms where sixteen points read right and,
/// by its count of blocks, 30 ms where all 31 do.
///
/// SOURCE: the register evidence `HW_S31_START_UNREAD_20261224`,
/// `HW_S31_PSRAM_READ_POINT_AT_A_START_20261225`.
const BRING_UP: Duration = Duration::from_millis(240);

/// What the staging of 1 024 octets of an image takes, its two checksums and its copy, rounded
/// up from the 323 us that a stand has shown. Octets that are only zeroed take less.
///
/// Three quarters of it are the two reads of the flash, which is tuned after the staging.
///
/// SOURCE: the register evidence `HW_S31_STAGING_BY_A_TABLE_20261224`,
/// `HW_S31_STAGING_PARTS_20261227`.
const STAGING_OF_A_KIB: Duration = Duration::from_micros(350);

/// Whether a start whose image has `payload` octets, and `zeroed` more that it finds zero,
/// passes the boot's deadline where nobody reads its lines: each waits as long as a record may,
/// at the slowest rate of the CPU before the boot sets its clock up and at that clock after.
pub const fn is_in_time_unread(payload: usize, zeroed: usize) -> bool {
    use oer_soc_espressif_esp32s31_hal::{
        peripherals::usb_serial_jtag::{EARLY_RECORD_LONGEST, early_record_at},
        system::boot::{BOOT_BUDGET, CpuProfile},
    };
    use oer_soc_espressif_family_platform_bootstrap::line::Line;
    let slow = Line::CpuClock.before();
    let rest = Line::ALL.len().saturating_sub(slow);
    // One more at the most than they fill.
    let kibs = (payload.saturating_add(zeroed) / 1_024).saturating_add(1);
    BRING_UP
        .saturating_add(EARLY_RECORD_LONGEST.saturating_mul(slow as u64))
        .saturating_add(
            early_record_at(CpuProfile::DEFAULT.clock().rates.cpu).saturating_mul(rest as u64),
        )
        .saturating_add(CONSOLE_LEAVE.bound())
        .saturating_add(STAGING_OF_A_KIB.saturating_mul(kibs as u64))
        .is_shorter_than(BOOT_BUDGET.duration())
}

/// RC_SLOW's measurement against the 40 MHz crystal, over 1024 cycles of
/// RC_SLOW.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/Kconfig.rtc:14-19`
/// (`CONFIG_RTC_CLK_CAL_CYCLES`, 1024 for the internal RC by default);
/// `rtc_time.c:103-111,133-144`, which polls both ends without a limit:
/// the bounds are ours. The periodic calculation's end follows a threshold
/// of one crystal cycle: 1 ms. The count ends ready or at the counter's
/// own timeout, `cycles << 10` crystal cycles (26.2144 ms): its bound is
/// that rounded up to the millisecond.
///
/// The highest rate is the oscillator's own, of which RC_SLOW is the fourth
/// part, so no RC_SLOW runs as fast.
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/clk_tree_defs.h:24-27` (RC_SLOW
/// "generates from a ~600kHz clock signal with a divider of 4").
pub const SLOW_CLOCK: slow::Profile = slow::Profile::new(
    XTAL,
    U32::constant::<1024>(),
    Hertz::constant::<600_000>(),
    const {
        match BootWait::new("rc-slow-end-periodic", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero bound"),
        }
    },
    const {
        match BootWait::new("rc-slow-count", Duration::from_millis(27)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero bound"),
        }
    },
);

const _: () = {
    /// The crystal, whose cycles the count is of.
    enum Crystal {}
    let timeout =
        CounterRate::<Crystal>::new(XTAL).time_up(Ticks::new(SLOW_CLOCK.timeout().get()).wide());
    if !timeout.is_shorter_than(SLOW_CLOCK.count_wait().bound()) {
        panic!("the count's bound lies past the counter's own timeout");
    }
    if !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET
        .admits(SLOW_CLOCK.end_periodic_wait())
        || !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET
            .admits(SLOW_CLOCK.count_wait())
    {
        panic!("the boot budget admits the slow clock's waits");
    }
};

/// Measure RC_SLOW with the low-power clocks' driver over its two devices: a
/// wait that ran out is the boot's by its name, a count without a rate the
/// slow clock's.
///
/// # Errors
///
/// The driver's failure, as the bootstrap reports it.
pub fn measure_slow_clock<
    C: oer_portable_time_contracts_clock::Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized,
>(
    (counter, clock): &mut SlowClockDevices,
    deadline: &oer_soc_espressif_family_boot::wait::BootDeadline<'_, C>,
) -> Result<
    oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
    oer_soc_espressif_family_boot::BootFailure,
> {
    slow::measure(counter, clock, &SLOW_CLOCK, deadline).map_err(|failure| match failure {
        slow::MeasureFailure::Wait(wait) => oer_soc_espressif_family_boot::BootFailure::Wait(wait),
        slow::MeasureFailure::Count(count) => {
            oer_soc_espressif_family_boot::BootFailure::SlowClock(count)
        }
    })
}

/// The two devices RC_SLOW is measured with: the counter and its target word.
pub type SlowClockDevices = (
    oer_soc_espressif_esp32s31_hal::system::root::FrequencyCounter0,
    slow::CalibrationClock,
);

const _: () = {
    if !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET.admits(LP_FAST.settle)
        || !oer_soc_espressif_esp32s31_hal::system::boot::BOOT_BUDGET
            .admits(BROWNOUT.threshold_wait)
    {
        panic!("the unchanged L3 waits fit the unchanged boot budget");
    }
};

/// The boot's failure of a range the caches' sync engine does not take.
pub const fn lines_refused(
    refused: cache::LinesRefused,
) -> oer_soc_espressif_family_boot::BootFailure {
    oer_soc_espressif_family_boot::BootFailure::Cache(match refused {
        cache::LinesRefused::Empty => CacheFailure::EmptyRange,
        cache::LinesRefused::Overflow => CacheFailure::RangeOverflow,
        cache::LinesRefused::TooLarge => CacheFailure::RangeTooLarge,
    })
}

/// Whether `harts`, the runtime's mask of the harts it uses, holds the
/// second core.
pub const fn uses_second_core(harts: u32) -> bool {
    harts & (1 << cache::CORE_1) != 0
}

/// Apply the chip's brownout profile with its driver, the threshold over
/// the analog bus's master, lent with its clock on.
///
/// # Errors
///
/// The threshold's write did not end: the boot's failure by its named
/// wait.
pub fn apply_brownout<
    C: oer_portable_time_contracts_clock::Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized,
>(
    detector: &mut brownout::BrownoutDetector,
    bus: &mut oer_soc_espressif_esp32s31_hal::system::boot::AnalogBusOn<'_>,
    deadline: &oer_soc_espressif_family_boot::wait::BootDeadline<'_, C>,
) -> Result<(), oer_soc_espressif_family_boot::BootFailure> {
    brownout::apply(detector, bus.master(), &BROWNOUT, deadline)
        .map_err(|fault| oer_soc_espressif_family_boot::BootFailure::Wait(fault.exhausted))
}

/// The boot's failure of the PSRAM's: a wait by its name, the density as the PSRAM's, the mapping's
/// as it is, lines not dropped as the caches'; a window too narrow with the die's temperature,
/// which `sensor` reads.
pub fn psram_failure(
    failure: psram::PsramStartFailure,
    sensor: impl FnOnce() -> Result<SensorCode, oer_soc_espressif_family_boot::wait::WaitFailure>,
) -> oer_soc_espressif_family_boot::BootFailure {
    use oer_soc_espressif_family_boot::{BootFailure, PsramFailure};
    use psram::PsramStartFailure;
    match failure {
        PsramStartFailure::Wait(wait) => BootFailure::Wait(wait),
        PsramStartFailure::Analog(fault) => BootFailure::Wait(fault.exhausted),
        PsramStartFailure::UnsupportedDensity(code) => {
            BootFailure::Psram(PsramFailure::UnsupportedDensity(code))
        }
        PsramStartFailure::DensityMismatch { found } => {
            BootFailure::Psram(PsramFailure::DensityMismatch {
                found: found.to_u32(),
            })
        }
        PsramStartFailure::ReadWindow { found } => match sensor() {
            Ok(sensor) => BootFailure::Psram(PsramFailure::ReadWindow {
                found: found.map(read_window),
                sensor,
            }),
            Err(wait) => BootFailure::Wait(wait),
        },
        PsramStartFailure::Mapping(failure) => failure,
        PsramStartFailure::NotDropped(refused) => lines_refused(refused),
    }
}

/// The window as the boot's record has it: its ends by their numbers in the walk.
fn read_window(
    window: psram::read_point::ReadWindow,
) -> oer_soc_espressif_family_boot::psram::ReadWindow {
    oer_soc_espressif_family_boot::psram::ReadWindow {
        first: window.first().number().to_u8(),
        last: window.last().number().to_u8(),
    }
}

/// The read point that the search took, as the boot's record has it, with the die's
/// temperature at the search.
pub fn read_point(
    taken: psram::read_point::ReadPointTaken,
    sensor: SensorCode,
) -> oer_soc_espressif_family_boot::psram::ReadPointTaken {
    oer_soc_espressif_family_boot::psram::ReadPointTaken {
        window: read_window(taken.window),
        chosen: taken.point.number().to_u8(),
        sensor,
    }
}

/// The boot's failure of the CPU clock's: a wait by its name, a readback
/// as the clock's.
pub const fn cpu_clock_failure(
    failure: oer_soc_espressif_esp32s31_drivers_cpu_clock::CpuClockFailure,
) -> oer_soc_espressif_family_boot::BootFailure {
    use oer_soc_espressif_esp32s31_drivers_cpu_clock::CpuClockFailure;
    use oer_soc_espressif_family_boot::{BootFailure, ClockFailure};
    match failure {
        CpuClockFailure::Wait(wait) => BootFailure::Wait(wait),
        CpuClockFailure::Readback => BootFailure::Clock(ClockFailure::Readback),
    }
}

#[cfg(test)]
mod tests;

#[cfg(target_arch = "riscv32")]
mod startup;
#[cfg(target_arch = "riscv32")]
pub use startup::S31;
