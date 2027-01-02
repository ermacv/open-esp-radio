#![no_std]
//! The reset root: [`Root::take`] claims the chip for the program's first right
//! ([`oer_soc_espressif_esp32s31_pac::take`]) and splits its partitions by domain, for
//! the bootstrap image ([`Root::into_bootstrap`]) or for stage two
//! ([`Root::into_runtime`]). Each image has its own root; stage two adopts
//! the platform the bootstrap initialized without repeating cold boot.
//!
//! The radio's partitions stay together in [`RadioParts`]; what the radio does not use is in
//! none of them.
//!
//! Only one root exists per image, since its entry begins the program's rights once:
//!
//! ```compile_fail,E0382
//! use oer_portable_memory_placement::{Program, Rights};
//! use oer_soc_espressif_esp32s31_root::Root;
//! fn twice(rights: Rights<Program>) {
//!     let first = Root::take(rights);
//!     let second = Root::take(rights);
//! }
//! ```
//!
//! Beside the split lie the joinings that it gives out, each of a block with what this chip has
//! around it ([`aes`], [`ecc`], [`sha`], [`timer_group`], [`system_timer`], [`temperature_sensor`],
//! [`usb_serial_jtag`], [`analog_bus`]); the bootstrap's devices ([`boot`]); the radio's
//! partitions as they are ([`radio_parts`]), whose drivers lie above; and the statics of the DMA
//! window ([`memory`]). It stands above the blocks and what the code runs on
//! (`oer_soc_espressif_esp32s31_platform`), and below every driver of the radio, the bootstrap and
//! the composition.
//!
//! What lies above a block and may not name it, or the PAC, has its names from here.

#[cfg(any(test, all(feature = "test-support", not(target_arch = "riscv32"))))]
extern crate std;

#[cfg(any(test, feature = "test-support"))]
extern crate alloc;

pub mod aes;
pub mod analog_bus;
pub mod boot;
pub mod ecc;
pub mod memory;
pub mod radio_parts;
pub mod sha;
pub mod system_timer;
pub mod temperature_sensor;
pub mod timer_group;
pub mod usb_serial_jtag;

/// The memory layouts the radio hardware reads and writes in RAM, from the
/// PAC: the protocol layers above reach them through these types only.
pub use oer_soc_espressif_esp32s31_pac::layouts;

/// The names of the chip's instances, from the PAC: by them a driver above says where its blocks lie.
pub use oer_soc_espressif_esp32s31_pac::instances;

/// The rates of the clock sources that the chip fixes, the crystal's among them, from the PAC: what
/// may not depend on it reads them here.
pub use oer_soc_espressif_esp32s31_pac::clock_sources;

/// The names of the analog registers behind the I2C master, from the PAC: their addresses, their
/// fields and the fields' values, for the drivers that write them over the bus.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c;

#[doc(hidden)]
pub use oer_soc_espressif_family_contracts_layout::section;

/// What the MAC's cold start takes of the modem's power block.
pub use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;

/// What the bus monitor keeps of each hart over a reset, and its device.
pub use oer_ip_espressif_bus_monitor_block::{Exception, Lockup};
/// The bus monitor at the chip's place.
pub type BusMonitor = oer_ip_espressif_bus_monitor_block::BusMonitor<At<instances::BusMonitor>>;
/// Where each hart is while it runs, by the bus monitor.
pub type Counters = oer_ip_espressif_bus_monitor_block::Counters<At<instances::BusMonitor>>;

/// The crypto blocks' clocks as their supplies take them.
pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{AesClock, ShaClock};

/// Where the word of the crypto blocks' clocks lies.
pub type CryptoClocksPlacement = At<instances::HpSysClkrst>;

/// Whose accesses a counter of the L1 cache counts.
pub type CacheBus = oer_ip_espressif_cache_block::counters::Bus;
/// What the counters of a bus of each kind read.
pub use oer_ip_espressif_cache_block::counters::{DataBus, InstructionBus};

/// The access counters of the L1 cache at the chip's place of the caches.
pub type CacheCounters = oer_ip_espressif_cache_block::counters::CacheCounters<CachesPlaced>;

/// Why each hart last left reset: its words and their reading.
pub use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::reset_cause::{
    HpcoreResetCause, ResetCause, ResetCauseRegisters, ResetCauses,
};

/// The factory's address in the eFuse.
pub use oer_soc_espressif_esp32s31_ip_efuse_block::AddressFuseRegisters;
use oer_soc_espressif_esp32s31_ip_efuse_block::{CoreFuseRegisters, SupplyFuseRegisters};

use core::mem::MaybeUninit;
use oer_ip_espressif_timg_block::{
    ShutWatchdog,
    registers::{Calibration, clocks},
};
use oer_portable_machine_mmio::{At, Shut};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup0Clock;

use oer_ip_espressif_pvt_block::VoltageMonitor;
use oer_ip_riscv_clic_block::{
    Parts,
    registers::{Enables, Pending},
};
use oer_portable_memory_placement::{Place, Program, Right, Rights};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, CacheClock, FlashControllerClock, PsramControllerClock, Trunk, VoltageMonitorClock,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{
    CpllDivider, LpFastClock, MemoryPllDivider,
};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, LpCore};
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys, hp_apm, hp_mem_apm, hp_sys_clkrst, iomux_mspi_pin, lp_aonclkrst, lp_apm,
    ownership::{
        AxiDmaPeripherals, BluetoothControllerPeripherals, BluetoothInterruptPeripherals,
        BootPeripherals, CoreVoltagePeripherals, Ieee802154Peripherals, InterruptMatrixPeripherals,
        ModemEtmPeripherals, Partitions, PmuWakePeripherals, RadioClockPeripherals,
        RadioPhyPeripherals, SharedBasebandPeripherals, SlowClockCalibrationPeripherals,
        SocPeripherals, SupplyFusesPeripherals, UnreachedPhyPeripherals,
        UnreadCoexistencePeripherals, WatchdogPeripherals,
    },
    pmu,
};

use oer_soc_espressif_esp32s31_ip_pmu_block::{SleepControl, SleepState};
use oer_soc_espressif_esp32s31_ip_rtc_timer_block::WakeTimer;
use oer_soc_espressif_esp32s31_ip_trng_block::{EntropyRegisters, Generator};

use oer_soc_espressif_esp32s31_platform::{
    InterruptBlocks,
    core_control::{CoreControlRegisters, Uart0ClockRegisters},
    rights as platform_rights,
    software_interrupt::{FromCpu1, WakeLine},
};

use crate::{
    boot::{
        AnalogBus, BootClockTree, Clocks, EarlyConsole, FlashParts as BootFlashParts, PsramParts,
        SharedClockTree, Soc,
    },
    radio_parts::RadioParts,
    system_timer::{BootstrapTimer, SystemTimer, SystimerClock},
    timer_group::{Group0, Group1},
    usb_serial_jtag as usb,
};

/// Timer group zero's main watchdog, which guards a boot from the flash.
pub type MainWatchdog0 = ShutWatchdog<At<instances::Timg0>>;
/// Timer group one's main watchdog.
pub type MainWatchdog1 = ShutWatchdog<At<instances::Timg1>>;
/// The L1 caches' device.
pub type L1Cache = oer_ip_espressif_cache_block::L1Cache<CachesPlaced>;
/// The brownout detector, off or being set up.
pub type BrownoutDetector =
    oer_ip_espressif_lp_ana_block::BrownoutDetector<At<instances::LpAnaPeri>>;
/// The brownout detector while it watches the supply.
pub type BrownoutOn = oer_ip_espressif_lp_ana_block::BrownoutOn<At<instances::LpAnaPeri>>;
/// The words of timer group zero's frequency counter, which measures the slow clocks.
pub type FrequencyCounter0 = Shut<Calibration<At<instances::Timg0>>, clocks::Bus>;

/// What a sleep is asked by: the power unit's state of it and its request, and the LP timer that wakes it.
pub struct SleepParts {
    pub state: SleepState,
    pub control: SleepControl,
    pub timer: WakeTimer,
}

/// What RC_SLOW is measured by: the counter, whose group is shut without its guard, and its target word. The bootstrap
/// measures it once, and a sleep before each.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SlowClockParts {
    pub counter: FrequencyCounter0,
    pub clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock,
}

impl SlowClockParts {
    fn new(parts: SlowClockCalibrationPeripherals) -> Self {
        Self {
            counter: parts.timg0_calibration,
            clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock::new(
                parts.hp_sys_clkrst_timg0_calibration,
            ),
        }
    }
}

/// Each hart's CLIC pending and enable bytes, in the static place every
/// context of that hart stores them from: claimed with the root, once. Hart 0's pending bytes lie
/// there with hart 1's way to them.
type PendingPlace = (
    (
        oer_soc_espressif_esp32s31_platform::interrupt_controller::Hart0Pending,
        Pending<1, At<instances::Clic>>,
    ),
    (
        Enables<0, At<instances::Clic>>,
        Enables<1, At<instances::Clic>>,
    ),
);

static PENDING: Place<platform_rights::PendingBytes, MaybeUninit<PendingPlace>> =
    Place::new(MaybeUninit::uninit());

/// The chip's reset root: every claimed part, once.
#[must_use = "dropping the root permanently loses every register authority"]
pub struct Root {
    partitions: Partitions,
    /// The place of the pending bytes, claimed with the root.
    pending: &'static mut MaybeUninit<PendingPlace>,
    table: Right<oer_soc_espressif_family_interrupt_table::TableRight>,
    core_control: Right<platform_rights::CoreControl>,
    uart0_clock: Right<platform_rights::Uart0Clock>,
    debug_status: Right<platform_rights::DebugStatus>,
    pending_sources: Right<platform_rights::PendingSources>,
    unserved_lines: Right<platform_rights::UnservedLines>,
    cpu0_line: Right<platform_rights::Cpu0Line>,
    cpu1_line: Right<platform_rights::Cpu1Line>,
    clock_counter: Right<platform_rights::ClockCounter>,
    hart1_mail: Right<rights::Hart1Mail>,
    hart1_work: Right<rights::Hart1Work>,
    console_events: Right<rights::ConsoleEvents>,
    /// The program's rights to its own places.
    rights: ProgramRights,
}

/// The words of the first interrupt bank of the chip's Wi-Fi MAC that its handler has.
pub type MacInterruptEventRegisters =
    oer_ip_espressif_wifi_mac_block::events::MacInterruptEventRegisters<
        oer_portable_machine_mmio::At<oer_soc_espressif_esp32s31_pac::instances::WifiMac>,
    >;

mod adoption;
mod software_interrupts;
pub use software_interrupts::SoftwareInterrupts;
mod rights;
pub use adoption::{
    Armed, ConsoleAtStart, FlashParts, Gate, HandedOver, Hardware, Hart1Parts, PlatformParts,
    SystemTimerParts, Unadopted, WatchdogParts, Watchdogs,
};
use oer_soc_espressif_family_contracts_platform::HartLine;
pub use rights::{ConsoleEvents, Hart1Mail, Hart1Work, ProgramRight, ProgramRights};

impl Root {
    /// The root, for the program's rights from their beginning: the chip is the
    /// first, and the pending bytes' static place comes by another ([`rights`]).
    pub fn take(rights: Rights<Program>) -> Self {
        let rights::Told {
            chip,
            table,
            pending_bytes,
            core_control,
            uart0_clock,
            debug_status,
            pending_sources,
            unserved_lines,
            cpu0_line,
            cpu1_line,
            clock_counter,
            hart1_mail,
            hart1_work,
            console_events,
            program,
        } = rights::Told::of(rights);
        Self {
            partitions: oer_soc_espressif_esp32s31_pac::take(chip),
            pending: PENDING.take(pending_bytes),
            table,
            core_control,
            uart0_clock,
            debug_status,
            pending_sources,
            unserved_lines,
            cpu0_line,
            cpu1_line,
            clock_counter,
            hart1_mail,
            hart1_work,
            console_events,
            rights: program,
        }
    }

    /// Why each hart last left reset. The words hold until the next reset, and whoever
    /// splits the root has their owner still.
    pub fn reset_causes(&self) -> ResetCauses {
        ResetCauses::held(&self.partitions.reset_cause.lp_aon_reset_cause)
    }

    /// What the bus monitor keeps of `hart`'s last lock-up, however long ago it was. It
    /// writes nothing: the block's gate is open as the ROM hands the chip over
    /// (HW_S31_WORDS_BEHIND_THE_ROM_20261230).
    pub fn lockup(&self, hart: oer_soc_espressif_esp32s31_platform::Hart) -> crate::Lockup {
        crate::Lockup::held(&self.partitions.bus_monitor.bus_monitor_harts, hart.index())
    }

    /// Split the reset claim into bootstrap owners without installing the
    /// console, opening clocks or checking the timer. Startup belongs to the
    /// family platform-bootstrap runner. What it does not use is in [`Bootstrap::rest`].
    pub fn into_bootstrap(self) -> Bootstrap<impl Sized> {
        let Partitions {
            usb_serial_jtag,
            core_control,
            watchdog,
            system_timer,
            radio_clocks,
            radio_phy,
            boot,
            soc,
            analog_bus,
            slow_clock_calibration,
            supply_fuses,
            core_voltage,
            temperature_sensor,
            // What the bootstrap has no hand in: the program takes it anew, by its own root.
            uart0_clock,
            efuse,
            entropy,
            reset_cause,
            timer_group0,
            timer_group1,
            software_interrupt_0,
            software_interrupt_1,
            software_interrupt_2,
            software_interrupt_3,
            interrupt_matrix,
            wifi_mac,
            wifi_rx_dma,
            wifi_interrupts,
            mac_local_time,
            sleep,
            pmu_wake,
            secondary_launch,
            cache_counters,
            unread_coexistence,
            coexistence,
            bluetooth,
            bluetooth_interrupts,
            shared_radio,
            shared_baseband,
            unreached_phy,
            modem_etm,
            ieee802154,
            debug,
            bus_monitor,
            crypto_clock,
            ecc,
            aes,
            sha,
            axi_dma,
        } = self.partitions;
        let console = usb::parts(usb_serial_jtag);
        let SocPeripherals {
            lp_apm_filter,
            hp_apm_filter,
            hp_mem_apm_filter,
            hp_sys_clkrst_systimer,
        } = soc;
        let timer = BootstrapTimer::new(SystimerClock::new(hp_sys_clkrst_systimer), system_timer);
        let BootPeripherals {
            hp_sys_clkrst_boot_clock,
            hp_sys_clkrst_flash_clock,
            hp_sys_clkrst_psram_clock,
            hp_sys_clkrst_cache_clock,
            lp_aon_clkrst_cpll,
            lp_aon_clkrst_memory_pll,
            pmu_boot_clock,
            pmu_lp_core,
            hp_alive_sys_pll_clock,
            cache_boot,
            spi0_flash,
            spi1_flash,
            memspi2_psram,
            memspi2_psram_mmu,
            memspi3_psram,
            iomux_mspi_psram_pins,
            lp_ana_brownout,
        } = boot;
        let WatchdogPeripherals {
            timg0_wdt,
            lp_wdt,
            lp_wdt_swd,
            timg1_wdt,
            hp_sys_clkrst_timg0,
            hp_sys_clkrst_timg1,
        } = watchdog;
        let RadioClockPeripherals {
            hp_sys_clkrst_radio,
            pmu_modem_gating,
            modem_syscon_clocks,
            modem_syscon_resets,
            modem_lpcon_chip_clocks,
            modem_lpcon_power,
            lp_aon_radio_clock,
        } = radio_clocks;
        let RadioPhyPeripherals {
            pmu_radio,
            pmu_active_ck_power,
            modem_syscon_radio,
            phy_agc_oracle_fe,
            phy_agc_oracle_wifi_bb,
            phy_agc_oracle_wifi_bb_brx,
            phy_baseband_config_oracle_fe,
            phy_baseband_config_oracle_wifi_mac,
            phy_baseband_config_oracle_wifi_bb,
            phy_clock_oracle_fe,
            phy_clock_oracle_wifi_bb,
            phy_fedata_recovered,
            phy_frequency_channel_oracle_fe,
            phy_frequency_channel_oracle_wifi_mac,
            phy_frequency_channel_oracle_wifi_bb,
            phy_iq_estimator_oracle,
            modem_lpcon_phy_tick,
            lp_aon_clkrst,
            phy_memory,
            phy_pbus,
            phy_rx_dco_oracle,
        } = radio_phy;
        let rest = (
            (
                uart0_clock,
                efuse,
                entropy,
                reset_cause,
                timer_group0,
                timer_group1,
                software_interrupt_0,
                software_interrupt_1,
                software_interrupt_2,
                software_interrupt_3,
            ),
            (
                interrupt_matrix,
                wifi_mac,
                wifi_rx_dma,
                wifi_interrupts,
                mac_local_time,
                sleep,
                pmu_wake,
                secondary_launch,
                cache_counters,
                unread_coexistence,
            ),
            (
                coexistence,
                bluetooth,
                bluetooth_interrupts,
                shared_radio,
                shared_baseband,
                unreached_phy,
                modem_etm,
                ieee802154,
                debug,
                bus_monitor,
                crypto_clock,
                ecc,
                aes,
                sha,
                axi_dma,
            ),
            (timg1_wdt, hp_sys_clkrst_timg1),
            (hp_sys_clkrst_radio, modem_syscon_resets, modem_lpcon_power),
            (
                modem_syscon_radio,
                phy_agc_oracle_fe,
                phy_agc_oracle_wifi_bb,
                phy_agc_oracle_wifi_bb_brx,
                phy_baseband_config_oracle_fe,
                phy_baseband_config_oracle_wifi_mac,
                phy_baseband_config_oracle_wifi_bb,
                phy_clock_oracle_fe,
                phy_clock_oracle_wifi_bb,
                phy_fedata_recovered,
            ),
            (
                phy_frequency_channel_oracle_fe,
                phy_frequency_channel_oracle_wifi_mac,
                phy_frequency_channel_oracle_wifi_bb,
                phy_iq_estimator_oracle,
                modem_lpcon_phy_tick,
                lp_aon_clkrst,
                phy_memory,
                phy_pbus,
                phy_rx_dco_oracle,
            ),
            (
                self.pending,
                self.table,
                self.core_control,
                self.uart0_clock,
                self.debug_status,
            ),
            (
                self.pending_sources,
                self.unserved_lines,
                self.cpu0_line,
                self.cpu1_line,
                self.clock_counter,
            ),
            (self.hart1_mail, self.hart1_work, self.console_events),
        );
        let (sensor, sensor_supply) = crate::temperature_sensor::parts(temperature_sensor);
        Bootstrap {
            rest,
            rights: self.rights,
            sensor,
            sensor_supply,
            console,
            lp_core: LpCore::new(pmu_lp_core),
            timer,
            soc: Soc::new(
                lp_apm_filter,
                hp_apm_filter,
                hp_mem_apm_filter,
                CoreControlRegisters::new(core_control),
            ),
            radio_power: RadioPower {
                supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::new(pmu_radio),
                gating: oer_soc_espressif_esp32s31_ip_pmu_block::ModemGating::new(pmu_modem_gating),
            },
            brownout: oer_ip_espressif_lp_ana_block::BrownoutDetector::new(lp_ana_brownout),
            analog: AnalogBus::new(
                crate::analog_bus::AnalogBus::new(
                    analog_bus.i2c_ana_mst,
                    analog_bus.phy_i2c_command_ram,
                ),
                crate::boot::AnalogMasterClock::new(modem_lpcon_chip_clocks, modem_syscon_clocks),
            ),
            timer_group0: TimerGroup0Clock::new(hp_sys_clkrst_timg0),
            main_watchdog0: timg0_wdt,
            rtc_watchdog: oer_ip_espressif_rtc_wdt_block::RtcWatchdog::new(lp_wdt),
            super_watchdog: oer_ip_espressif_rtc_wdt_block::SuperWatchdog::new(lp_wdt_swd),
            clock: clock_tree(
                hp_sys_clkrst_boot_clock,
                lp_aon_clkrst_cpll,
                lp_aon_clkrst_memory_pll,
                hp_alive_sys_pll_clock,
                pmu_boot_clock,
            ),
            active_power: ActivePower::new(pmu_active_ck_power),
            lp_fast_clock: LpFastClock::new(lp_aon_radio_clock),
            psram: psram_parts(
                hp_sys_clkrst_psram_clock,
                memspi2_psram,
                memspi2_psram_mmu,
                memspi3_psram,
                iomux_mspi_psram_pins,
            ),
            supply_fuses: SupplyFuseRegisters::new(supply_fuses.supply_fuses),
            core_voltage: CoreVoltageParts::new(core_voltage),
            cache: L1Cache::new(cache_boot),
            cache_clock: CacheClock::new(hp_sys_clkrst_cache_clock),
            flash: BootFlashParts {
                clock: FlashControllerClock::new(hp_sys_clkrst_flash_clock),
                controller: oer_ip_espressif_spi_mem_c_block::FlashController::new(spi0_flash),
                port: oer_ip_espressif_spi1_mem_c_block::FlashCommandPort::new(spi1_flash),
            },
            frequency_counter: slow_clock_calibration.timg0_calibration,
            calibration_clock:
                oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock::new(
                    slow_clock_calibration.hp_sys_clkrst_timg0_calibration,
                ),
        }
    }

    /// Split the claim into unstarted runtime owners. No register access,
    /// global installation, clock adoption or watchdog arming occurs here.
    /// [`Unadopted::adopt`] consumes these parts. Cold boot is never repeated.
    ///
    /// `speaks` is where the console's writer goes on from: the bootstrap spoke before it. `dma` is
    /// the image's whole DMA memory, as its link gives it: the MAC is held to it.
    pub fn into_runtime(
        self,
        speaks: oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks,
        dma: core::ops::Range<usize>,
    ) -> Unadopted {
        // Every part that the program has no hand in is named here and goes into `kept`, with who
        // left it as it is. To keep one writes nothing: what ran runs on.
        let Partitions {
            usb_serial_jtag,
            core_control,
            uart0_clock,
            efuse,
            // The measured supply: the bootstrap read it for the memory this program runs
            // from.
            supply_fuses,
            core_voltage,
            entropy,
            reset_cause,
            watchdog,
            system_timer,
            software_interrupt_0,
            software_interrupt_1,
            software_interrupt_2,
            software_interrupt_3,
            interrupt_matrix,
            wifi_mac,
            wifi_rx_dma,
            wifi_interrupts,
            mac_local_time,
            // Read-only status words: nothing runs by them.
            pmu_wake,
            radio_clocks,
            radio_phy,
            coexistence,
            // The arbiter's words of a second radio, which is not in the build.
            unread_coexistence,
            // Neither Bluetooth nor IEEE 802.15.4 has code here: neither the
            // bootstrap nor this stage writes the four partitions' words, nor the
            // event matrix's.
            bluetooth,
            bluetooth_interrupts,
            shared_radio,
            // The baseband of the two radios that are not in the build, and what of the PHY no
            // operation reaches: whole, as they came.
            shared_baseband,
            unreached_phy,
            modem_etm,
            ieee802154,
            boot,
            soc,
            analog_bus,
            temperature_sensor,
            debug,
            bus_monitor,
            timer_group0,
            timer_group1,
            aes,
            ecc,
            sha,
            crypto_clock,
            secondary_launch,
            cache_counters,
            sleep,
            slow_clock_calibration,
            // Nothing transfers by this controller.
            axi_dma,
        } = self.partitions;
        let BootPeripherals {
            hp_sys_clkrst_boot_clock,
            hp_sys_clkrst_flash_clock,
            hp_sys_clkrst_psram_clock,
            // The clocks of the caches, which the bootstrap opened and this program runs
            // through.
            hp_sys_clkrst_cache_clock,
            lp_aon_clkrst_cpll,
            lp_aon_clkrst_memory_pll,
            pmu_boot_clock,
            // The third core, which the bootstrap holds for the program's life.
            pmu_lp_core,
            hp_alive_sys_pll_clock,
            cache_boot,
            spi0_flash,
            spi1_flash,
            memspi2_psram,
            memspi2_psram_mmu,
            memspi3_psram,
            iomux_mspi_psram_pins,
            lp_ana_brownout,
        } = boot;
        let SocPeripherals {
            // The access paths' filters, which the bootstrap opened.
            lp_apm_filter,
            hp_apm_filter,
            hp_mem_apm_filter,
            hp_sys_clkrst_systimer,
        } = soc;
        let WatchdogPeripherals {
            timg0_wdt,
            timg1_wdt,
            hp_sys_clkrst_timg0,
            hp_sys_clkrst_timg1,
            lp_wdt,
            lp_wdt_swd,
        } = watchdog;
        // Each hart's CLIC parts go with its own route bank: hart 0's to the
        // interrupt blocks, hart 1's to the launch permit.
        let InterruptMatrixPeripherals {
            clic_lines: (clic0, clic1),
            clic_config: (clic_config0, clic_config1),
            clic_pending: (pending0, pending1),
            // Hart 0's way to hart 1's bytes has no user.
            clic_pending_other: (pending1_from_hart_0, pending0_from_hart_1),
            clic_enables,
            interrupt_core0,
            interrupt_core0_status,
            interrupt_core1_status,
        } = interrupt_matrix;
        // Each hart's pending bytes in their static place, which every
        // context of that hart reaches: hart 0's to its grant and to its
        // pend lines, hart 1's to the launch permit.
        let pending0 = oer_soc_espressif_esp32s31_platform::interrupt_controller::Hart0Pending::new(
            pending0,
            pending0_from_hart_1,
        );
        let ((pending0, pending1), (enables0, enables1)) =
            &*self.pending.write(((pending0, pending1), clic_enables));
        let interrupt_matrix =
            oer_soc_espressif_esp32s31_platform::interrupt_controller::MatrixParts {
                clic: clic0,
                clic_config: clic_config0,
                clic_pending: pending0,
                clic_enables: enables0,
                interrupt_core0,
                interrupt_core0_status,
                interrupt_core1_status,
                pending_right: self.pending_sources,
                unserved_right: self.unserved_lines,
                clic_enables1: enables1,
            };
        // The program's own bootstrap switched the tree on.
        let (trunk, shares) = Trunk::handed_over(hp_sys_clkrst_boot_clock);
        let psram = psram_parts(
            hp_sys_clkrst_psram_clock,
            memspi2_psram,
            memspi2_psram_mmu,
            memspi3_psram,
            iomux_mspi_psram_pins,
        );
        let kept = Kept {
            cache_clock: hp_sys_clkrst_cache_clock,
            lp_core: pmu_lp_core,
            lp_apm_filter,
            hp_apm_filter,
            hp_mem_apm_filter,
            supply_fuses,
            pmu_wake,
            pending1_from_hart_0,
            unread_coexistence,
            bluetooth,
            bluetooth_interrupts,
            shared_baseband,
            unreached_phy,
            modem_etm,
            ieee802154,
            axi_dma,
        };
        Unadopted {
            console: EarlyConsole::new(usb::parts(usb_serial_jtag), speaks),
            core_control: adoption::CoreParts {
                core: CoreControlRegisters::new(core_control),
                uart0: Uart0ClockRegisters::new(uart0_clock),
                core_right: self.core_control,
                uart0_right: self.uart0_clock,
            },
            debug: adoption::DebugParts(debug, self.debug_status),
            watchdogs: adoption::WatchdogParts {
                main0: timg0_wdt,
                main1: timg1_wdt,
                group0: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup0Clock::new(
                    hp_sys_clkrst_timg0,
                ),
                group1: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup1Found::new(
                    hp_sys_clkrst_timg1,
                ),
                rtc: oer_ip_espressif_rtc_wdt_block::RtcWatchdog::new(lp_wdt),
                super_watchdog: oer_ip_espressif_rtc_wdt_block::SuperWatchdog::new(lp_wdt_swd),
            },
            resources: adoption::RuntimeResources {
                clocks: Clocks::handed_over(
                    SharedClockTree {
                        trunk,
                        divider: CpllDivider::new(lp_aon_clkrst_cpll),
                        memory_divider: MemoryPllDivider::new(lp_aon_clkrst_memory_pll),
                        gates: PllGates::new(hp_alive_sys_pll_clock),
                        power: BootPower::new(pmu_boot_clock),
                    },
                    shares,
                ),
                kept,
                psram,
                rights: self.rights,
                console_events: self.console_events,
                table: self.table,
                // Running since the bootstrap set it up (`drivers/brownout`).
                brownout: oer_ip_espressif_lp_ana_block::BrownoutOn::handed_over(
                    oer_ip_espressif_lp_ana_block::BrownoutDetector::new(lp_ana_brownout),
                ),
                aes: crate::aes::AesParts::new(aes),
                crypto_clocks:
                    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CryptoClockWords::new(
                        crypto_clock.crypto_clock,
                        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference240::new(
                            crypto_clock.reference240,
                        ),
                    ),
                ecc: crate::ecc::EccParts::new(ecc),
                sha: crate::sha::ShaParts::new(sha),
                system_timer: adoption::ShutSystemTimer {
                    clock: SystimerClock::new(hp_sys_clkrst_systimer),
                    timer: system_timer,
                    counter: self.clock_counter,
                },
                timg0_alarm: timer_group::alarm0(timer_group0),
                slow_clock: SlowClockParts::new(slow_clock_calibration),
                timg1_alarm: timer_group::alarm1(timer_group1),
                monitor_clock:
                    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BusMonitorClock::new(
                        bus_monitor.hp_sys_clkrst_bus_monitor,
                    ),
                counters: crate::Counters::new(bus_monitor.bus_monitor_counters),
                cache_counters: CacheCounters::new(cache_counters.cache_access_counters),
                software_interrupts: SoftwareInterrupts::new(
                    self.cpu0_line,
                    software_interrupt_0,
                    software_interrupt_2,
                    software_interrupt_3,
                ),
                interrupt_matrix,
                pend_lines: oer_soc_espressif_esp32s31_platform::PendLines::new(pending0),
                efuse: AddressFuseRegisters::new(efuse.efuse),
                entropy: EntropyRegisters::new(
                    entropy.trng,
                    Generator::new(entropy.trng_init, entropy.lp_periclkrst_rng_init),
                ),
                sleep: SleepParts {
                    state: SleepState::new(sleep.pmu_sleep_state),
                    control: SleepControl::new(sleep.pmu_sleep_control),
                    timer: WakeTimer::new(sleep.rtc_timer_wake),
                },
                core_voltage: CoreVoltageParts::new(core_voltage),
                reset_cause: ResetCauseRegisters::new(reset_cause.lp_aon_reset_cause),
                hart1: {
                    let (line, irq) = FromCpu1::new(software_interrupt_1.from_cpu1);
                    let line = HartLine {
                        line: WakeLine::new(line),
                        right: self.cpu1_line,
                    };
                    Hart1Parts {
                        permit: oer_soc_espressif_esp32s31_platform::cores::LaunchPermit::new(
                            secondary_launch,
                            Parts::new(clic1, Some(clic_config1)),
                            pending1,
                            enables1,
                            crate::BusMonitor::new(bus_monitor.bus_monitor_harts),
                        ),
                        line,
                        irq,
                        mail: self.hart1_mail,
                        work: self.hart1_work,
                    }
                },
                mac_events: MacInterruptEventRegisters::new(wifi_mac.wifi_mac_interrupt_events),
                flash: adoption::FlashParts {
                    clock: FlashControllerClock::new(hp_sys_clkrst_flash_clock),
                    cache_side: spi0_flash,
                    command_port: spi1_flash,
                },
                cache: L1Cache::new(cache_boot),
                radio: RadioParts {
                    wifi_mac,
                    wifi_rx_dma,
                    wifi_interrupts,
                    mac_local_time,
                    radio_clocks,
                    radio_phy,
                    coexistence,
                    shared_radio,
                    analog_bus,
                    temperature_sensor,
                    dma,
                },
            },
        }
    }
}

/// The clock tree's devices over their partitions.
const fn clock_tree(
    clocks: hp_sys_clkrst::HpSysClkrstBootClock,
    divider: lp_aonclkrst::LpAonClkrstCpll,
    memory_divider: lp_aonclkrst::LpAonClkrstMemoryPll,
    gates: hp_alive_sys::HpAliveSysPllClock,
    power: pmu::PmuBootClock,
) -> BootClockTree {
    BootClockTree {
        clocks: BootClocks::new(clocks),
        divider: CpllDivider::new(divider),
        memory_divider: MemoryPllDivider::new(memory_divider),
        gates: PllGates::new(gates),
        power: BootPower::new(power),
    }
}

/// The PSRAM's devices over their partitions.
const fn psram_parts(
    clock: hp_sys_clkrst::HpSysClkrstPsramClock,
    controller: oer_ip_espressif_spi_mem_s_block::registers::Controller<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced,
    >,
    mmu: oer_ip_espressif_spi_mem_s_block::registers::Mmu<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced,
    >,
    port: oer_ip_espressif_spi1_mem_s_block::registers::CommandPort<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramPortPlaced,
    >,
    pads: iomux_mspi_pin::IomuxMspiPsramPins,
) -> PsramParts {
    PsramParts {
        clock: PsramControllerClock::new(clock),
        controller: oer_ip_espressif_spi_mem_s_block::PsramController::new(controller),
        port: oer_ip_espressif_spi1_mem_s_block::PsramCommandPort::new(port),
        pads: oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PsramPads::new(pads),
        mmu: oer_ip_espressif_spi_mem_s_block::PsramMmu::new(mmu),
    }
}

/// The parts of the chip that the program has no hand in: what its bootstrap set and leaves, and the blocks that
/// nothing uses. It has no operation:
/// who has it keeps it, and with it every part of the root is somebody's. It has no size.
#[must_use = "the platform keeps what the program has no hand in"]
#[expect(
    dead_code,
    reason = "nobody has a use of a part for as long as the program runs: they are kept for its end, which makes the root of them again (tasks/761)"
)]
pub struct Kept {
    cache_clock: hp_sys_clkrst::HpSysClkrstCacheClock,
    lp_core: pmu::PmuLpCore,
    lp_apm_filter: lp_apm::LpApmFilter,
    hp_apm_filter: hp_apm::HpApmFilter,
    hp_mem_apm_filter: hp_mem_apm::HpMemApmFilter,
    supply_fuses: SupplyFusesPeripherals,
    pmu_wake: PmuWakePeripherals,
    pending1_from_hart_0: Pending<0, At<instances::ClicOther>>,
    unread_coexistence: UnreadCoexistencePeripherals,
    bluetooth: BluetoothControllerPeripherals,
    bluetooth_interrupts: BluetoothInterruptPeripherals,
    shared_baseband: SharedBasebandPeripherals,
    unreached_phy: UnreachedPhyPeripherals,
    modem_etm: ModemEtmPeripherals,
    ieee802154: Ieee802154Peripherals,
    axi_dma: AxiDmaPeripherals,
}

const _: () = {
    if size_of::<Kept>() != 0 {
        panic!("to keep a part costs a program nothing");
    }
};

/// What supplies the harts' domain and the LP system.
pub struct CoreVoltageParts {
    /// The two regulators in the active state.
    pub supply: CoreSupply,
    /// The voltage monitor, whose loop moves the regulators' codes.
    pub monitor: VoltageMonitor<At<instances::Pvt>>,
    /// The monitor's clocks.
    pub clock: VoltageMonitorClock,
    /// What the chip's maker measured of the two codes.
    pub fuses: CoreFuseRegisters,
}

impl CoreVoltageParts {
    /// The devices over their partitions, as they stand.
    const fn new(parts: CoreVoltagePeripherals) -> Self {
        Self {
            supply: CoreSupply::new(parts.pmu_core_supply),
            monitor: VoltageMonitor::new(parts.pvt_loop),
            clock: VoltageMonitorClock::new(parts.hp_sys_clkrst_pvt),
            fuses: CoreFuseRegisters::new(parts.core_fuses),
        }
    }
}
/// The PMU's radio words in the bootstrap, which puts them at rest once.
pub struct RadioPower {
    supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply,
    gating: oer_soc_espressif_esp32s31_ip_pmu_block::ModemGating,
}

impl RadioPower {
    /// [`RadioSupply::rest`](oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::rest).
    pub fn rest(&mut self) {
        self.supply.rest(&mut self.gating);
    }
}

/// The bootstrap's unstarted owners: console, timer, the SoC initializer,
/// the brownout detector, the analog bus, the three watchdogs the bootstrap takes over, the
/// clock, PLL power, PSRAM, cache and flash owners, and the MMU windows.
#[must_use = "the bootstrap's owners bring the chip up"]
pub struct Bootstrap<R> {
    /// Every part of the root that the bootstrap has no hand in, kept until it jumps. The program
    /// makes a root of its own, so these are joined with nobody and have no names.
    pub rest: R,
    /// The bootstrap's rights to its own places.
    pub rights: ProgramRights,
    /// The early writer's parts, not yet installed.
    pub console: crate::usb_serial_jtag::ConsoleParts,
    /// The third core, as the program before left it.
    pub lp_core: LpCore,
    /// The timer clock and latch, not yet started.
    pub timer: BootstrapTimer,
    /// The SoC initialization.
    pub soc: Soc,
    /// The PMU's radio words, put at rest before any program runs.
    pub radio_power: RadioPower,
    /// The brownout detector's IP device.
    pub brownout: BrownoutDetector,
    /// The analog bus with its master's clock, off, for the bootstrap's
    /// users of the analog registers.
    pub analog: AnalogBus,
    /// The clock word of timer group zero, whose first word the boot reaches behind its opening.
    pub timer_group0: TimerGroup0Clock,
    /// Timer group 0's main watchdog's IP device.
    pub main_watchdog0: MainWatchdog0,
    /// The RTC watchdog's IP device, as the loader left it.
    pub rtc_watchdog: oer_ip_espressif_rtc_wdt_block::RtcWatchdog<
        oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::WatchdogPlaced,
    >,
    /// The super watchdog's IP device.
    pub super_watchdog: oer_ip_espressif_rtc_wdt_block::SuperWatchdog<
        oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::WatchdogPlaced,
    >,
    /// The clock tree's boot devices: the CPU clock's root, dividers,
    /// update and PLL, the flash clock, the memory PLL and the PSRAM
    /// supply.
    pub clock: crate::boot::BootClockTree,
    /// Explicit LP-fast root selection, before any LP consumer starts.
    pub lp_fast_clock: LpFastClock,
    /// The active state's words and the PLLs' power in it.
    pub active_power: ActivePower<oer_soc_espressif_esp32s31_ip_pmu_block::Plls>,
    /// The PSRAM's controller, command port, pads and MMU.
    pub psram: PsramParts,
    /// The temperature sensor, read once beside the search of the PSRAM's read point.
    pub sensor: crate::temperature_sensor::ShutSensor<crate::temperature_sensor::SensorPlacement>,
    /// What the sensor stands on.
    pub sensor_supply: crate::temperature_sensor::SensorSupply,
    /// The eFuse's word with the PSRAM supply's level as the chip's maker measured it.
    pub supply_fuses: SupplyFuseRegisters,
    /// What supplies the harts and the LP system, and what moves its codes.
    pub core_voltage: CoreVoltageParts,
    /// The L1 caches, which their driver takes.
    pub cache: L1Cache,
    /// The caches' clocks.
    pub cache_clock: CacheClock,
    /// The flash's two controllers, for its driver.
    pub flash: BootFlashParts,
    /// Timer group zero's frequency counter, which measures RC_SLOW.
    pub frequency_counter: FrequencyCounter0,
    /// The frequency counter's target word.
    pub calibration_clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CalibrationClock,
}
