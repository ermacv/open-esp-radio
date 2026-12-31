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
//! use oer_soc_espressif_esp32s31_hal::system::root::Root;
//! fn twice(rights: Rights<Program>) {
//!     let first = Root::take(rights);
//!     let second = Root::take(rights);
//! }
//! ```

use core::mem::MaybeUninit;
use oer_ip_espressif_timg_block::{
    ShutWatchdog,
    registers::{Calibration, clocks},
};
use oer_portable_machine_mmio::{At, Shut};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup0Clock;

use oer_portable_memory_placement::{Place, Program, Right, Rights};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, CacheClock, FlashControllerClock, PsramControllerClock, VoltageMonitorClock,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{
    CpllDivider, LpFastClock, MemoryPllDivider,
};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, LpCore};
use oer_soc_espressif_esp32s31_ip_pvt_block::VoltageMonitor;
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys, hp_sys_clkrst, instances, iomux_mspi_pin, lp_aonclkrst,
    ownership::{
        BootPeripherals, CoreVoltagePeripherals, InterruptMatrixPeripherals, Partitions,
        SocPeripherals, WatchdogPeripherals,
    },
    pmu,
};

use crate::{
    peripherals::{
        cache::CacheCounters,
        efuse::{AddressFuseRegisters, CoreFuseRegisters, SupplyFuseRegisters},
        entropy::{EntropyRegisters, Generator},
        reset_cause::{ResetCauseRegisters, ResetCauses},
        software_interrupt::{FromCpu1, WakeLine},
        system_timer::{BootstrapTimer, SystemTimer, SystimerClock},
        timer_group::{self, Group0, Group1},
        usb_serial_jtag as usb,
    },
    system::boot::{
        AnalogBus, BootClockTree, Clocks, EarlyConsole, FlashParts as BootFlashParts, PsramParts,
        Soc,
    },
    system::platform::{
        InterruptBlocks,
        core_control::{CoreControlRegisters, Uart0ClockRegisters},
    },
    system::radio_parts::RadioParts,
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

/// Each hart's CLIC pending and enable bytes, in the static place every
/// context of that hart stores them from: claimed with the root, once. Hart 0's pending bytes lie
/// there with hart 1's way to them.
type PendingPlace = (
    (
        crate::system::platform::interrupt_controller::Hart0Pending,
        oer_soc_espressif_esp32s31_pac::clic::ClicPending<1>,
    ),
    (
        oer_soc_espressif_esp32s31_pac::clic::ClicEnables<0>,
        oer_soc_espressif_esp32s31_pac::clic::ClicEnables<1>,
    ),
);

static PENDING: Place<rights::PendingBytes, MaybeUninit<PendingPlace>> =
    Place::new(MaybeUninit::uninit());

/// The chip's reset root: every claimed part, once.
#[must_use = "dropping the root permanently loses every register authority"]
pub struct Root {
    partitions: Partitions,
    /// The place of the pending bytes, claimed with the root.
    pending: &'static mut MaybeUninit<PendingPlace>,
    table: Right<oer_soc_espressif_family_interrupt_table::TableRight>,
    core_control: Right<rights::CoreControl>,
    uart0_clock: Right<rights::Uart0Clock>,
    debug_status: Right<rights::DebugStatus>,
    pending_sources: Right<rights::PendingSources>,
    unserved_lines: Right<rights::UnservedLines>,
    cpu0_line: Right<rights::Cpu0Line>,
    cpu1_line: Right<rights::Cpu1Line>,
    clock_counter: Right<rights::ClockCounter>,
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
pub(crate) mod rights;
pub use adoption::{
    Armed, ConsoleAtStart, FlashParts, Gate, HandedOver, Hardware, Hart1Parts, PlatformParts,
    RuntimePort, RuntimeResources, SystemTimerParts, WatchdogParts, Watchdogs,
};
use oer_soc_espressif_family_contracts_platform::HartLine;
pub use rights::{
    ClockCounter, ConsoleEvents, Cpu0Line, Cpu1Line, Hart1Mail, Hart1Work, ProgramRight,
    ProgramRights,
};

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
    pub fn lockup(
        &self,
        hart: crate::system::platform::Hart,
    ) -> crate::peripherals::bus_monitor::Lockup {
        crate::peripherals::bus_monitor::Lockup::held(
            &self.partitions.bus_monitor.bus_monitor_harts,
            hart,
        )
    }

    /// Split the reset claim into bootstrap owners without installing the
    /// console, opening clocks or checking the timer. Startup belongs to the
    /// family platform-bootstrap runner. Unused partitions are dropped.
    pub fn into_bootstrap(self) -> Bootstrap {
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
            ..
        } = self.partitions;
        let console = usb::parts(usb_serial_jtag);
        let SocPeripherals {
            lp_apm_filter,
            hp_apm_filter,
            hp_mem_apm_filter,
            trng_init,
            lp_periclkrst_rng_init,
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
        // The bootstrap leaves timer group one alone: its parts end here.
        let WatchdogPeripherals {
            timg0_wdt,
            lp_wdt,
            lp_wdt_swd,
            timg1_wdt: _,
            hp_sys_clkrst_timg0,
            hp_sys_clkrst_timg1: _,
        } = watchdog;
        let (sensor, sensor_supply) =
            crate::peripherals::temperature_sensor::parts(temperature_sensor);
        Bootstrap {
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
                Generator::new(trng_init, lp_periclkrst_rng_init),
                CoreControlRegisters::new(core_control),
            ),
            radio_power: RadioPower {
                supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::new(
                    radio_phy.pmu_radio,
                ),
                gating: oer_soc_espressif_esp32s31_ip_pmu_block::ModemGating::new(
                    radio_clocks.pmu_modem_gating,
                ),
            },
            brownout: oer_ip_espressif_lp_ana_block::BrownoutDetector::new(lp_ana_brownout),
            analog: AnalogBus::new(
                crate::peripherals::analog_bus::AnalogBus::new(
                    analog_bus.i2c_ana_mst,
                    analog_bus.phy_i2c_command_ram,
                ),
                crate::system::boot::AnalogMasterClock::new(
                    radio_clocks.modem_lpcon_chip_clocks,
                    radio_clocks.modem_syscon_clocks,
                ),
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
            active_power: ActivePower::new(radio_phy.pmu_active_ck_power),
            lp_fast_clock: LpFastClock::new(radio_clocks.lp_aon_radio_clock),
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
    /// The family adoption driver consumes these owners; staged images use
    /// it through the platform-runtime runner. Cold boot is never repeated.
    ///
    /// `speaks` is where the console's writer goes on from: the bootstrap spoke before it. `dma` is
    /// the image's whole DMA memory, as its link gives it: the MAC is held to it.
    pub fn into_runtime(
        self,
        speaks: oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks,
        dma: core::ops::Range<usize>,
    ) -> oer_soc_espressif_family_boot::adoption::Owners<RuntimePort> {
        // Every part the runtime does not take is named here, with who left it as it
        // is. To let one go writes nothing: what ran runs on, and no code reaches its
        // words until a reset.
        let Partitions {
            usb_serial_jtag,
            core_control,
            uart0_clock,
            efuse,
            // The measured supply: the bootstrap read it for the memory this program runs
            // from.
            supply_fuses: _,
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
            pmu_wake: _,
            radio_clocks,
            radio_phy,
            coexistence,
            // The arbiter's words of a second radio, which is not in the build.
            unread_coexistence: _,
            // Neither Bluetooth nor IEEE 802.15.4 has code here: neither the
            // bootstrap nor this stage writes the four partitions' words, nor the
            // event matrix's.
            bluetooth: _,
            bluetooth_interrupts: _,
            shared_radio,
            // The baseband of the two radios that are not in the build, and what of the PHY no
            // operation reaches: whole, as they came.
            shared_baseband: _,
            unreached_phy: _,
            modem_etm: _,
            ieee802154: _,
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
            // The bootstrap measured RC_SLOW by timer group zero's frequency counter
            // (`drivers/lp-clocks`); the runtime measures nothing.
            slow_clock_calibration: _,
            // Nothing transfers by this controller.
            axi_dma: _,
        } = self.partitions;
        let BootPeripherals {
            hp_sys_clkrst_boot_clock,
            hp_sys_clkrst_flash_clock,
            hp_sys_clkrst_psram_clock,
            // The clocks of the caches, which the bootstrap opened and this program runs
            // through.
            hp_sys_clkrst_cache_clock: _,
            lp_aon_clkrst_cpll,
            lp_aon_clkrst_memory_pll,
            pmu_boot_clock,
            // The third core, which the bootstrap holds for the program's life.
            pmu_lp_core: _,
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
            lp_apm_filter: _,
            hp_apm_filter: _,
            hp_mem_apm_filter: _,
            trng_init,
            lp_periclkrst_rng_init,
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
            clic: [clic0, clic1],
            clic_observer: [clic_observer0, clic_observer1],
            clic_pending: (pending0, pending1),
            // Hart 0's way to hart 1's bytes has no user.
            clic_pending_other: (_, pending0_from_hart_1),
            clic_enables,
            interrupt_core0,
            interrupt_core0_status,
            interrupt_core1_status,
        } = interrupt_matrix;
        // Each hart's pending bytes in their static place, which every
        // context of that hart reaches: hart 0's to its grant and to its
        // pend lines, hart 1's to the launch permit.
        let pending0 = crate::system::platform::interrupt_controller::Hart0Pending::new(
            pending0,
            pending0_from_hart_1,
        );
        let ((pending0, pending1), (enables0, enables1)) =
            &*self.pending.write(((pending0, pending1), clic_enables));
        let interrupt_matrix = crate::system::platform::interrupt_controller::MatrixParts {
            clic: clic0,
            clic_observer: clic_observer0,
            clic_pending: pending0,
            clic_enables: enables0,
            interrupt_core0,
            interrupt_core0_status,
            interrupt_core1_status,
            pending_right: self.pending_sources,
            unserved_right: self.unserved_lines,
            clic_enables1: enables1,
        };
        oer_soc_espressif_family_boot::adoption::Owners {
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
            resources: RuntimeResources {
                clocks: Clocks::received(clock_tree(
                    hp_sys_clkrst_boot_clock,
                    lp_aon_clkrst_cpll,
                    lp_aon_clkrst_memory_pll,
                    hp_alive_sys_pll_clock,
                    pmu_boot_clock,
                )),
                psram: ProgramMemory::received(psram_parts(
                    hp_sys_clkrst_psram_clock,
                    memspi2_psram,
                    memspi2_psram_mmu,
                    memspi3_psram,
                    iomux_mspi_psram_pins,
                )),
                rights: self.rights,
                console_events: self.console_events,
                table: self.table,
                // Running since the bootstrap set it up (`drivers/brownout`).
                brownout: oer_ip_espressif_lp_ana_block::BrownoutOn::handed_over(
                    oer_ip_espressif_lp_ana_block::BrownoutDetector::new(lp_ana_brownout),
                ),
                aes: crate::peripherals::aes::AesParts::new(aes),
                crypto_clocks: crate::peripherals::crypto_clocks::CryptoClockWords::new(
                    crypto_clock.crypto_clock,
                    crate::peripherals::crypto_clocks::Reference240::new(crypto_clock.reference240),
                ),
                ecc: crate::peripherals::ecc::EccParts::new(ecc),
                sha: crate::peripherals::sha::ShaParts::new(sha),
                system_timer: adoption::ShutSystemTimer {
                    clock: SystimerClock::new(hp_sys_clkrst_systimer),
                    timer: system_timer,
                    counter: self.clock_counter,
                },
                timg0_alarm: timer_group::alarm0(timer_group0),
                timg1_alarm: timer_group::alarm1(timer_group1),
                counters: crate::peripherals::bus_monitor::Counters::new(
                    bus_monitor.bus_monitor_counters,
                ),
                cache_counters: CacheCounters::new(cache_counters.cache_access_counters),
                software_interrupts: SoftwareInterrupts::new(
                    self.cpu0_line,
                    software_interrupt_0,
                    software_interrupt_2,
                    software_interrupt_3,
                ),
                interrupt_matrix,
                pend_lines: crate::system::platform::PendLines::new(pending0),
                efuse: AddressFuseRegisters::new(efuse.efuse),
                entropy: (
                    entropy.trng,
                    Generator::new(trng_init, lp_periclkrst_rng_init),
                ),
                sleep: crate::power::sleep::SleepRegisters::new(sleep),
                core_voltage: CoreVoltageParts::new(core_voltage),
                reset_cause: ResetCauseRegisters::new(reset_cause.lp_aon_reset_cause),
                hart1: {
                    let (line, irq) = FromCpu1::new(software_interrupt_1.from_cpu1);
                    let line = HartLine {
                        line: WakeLine(line),
                        right: self.cpu1_line,
                    };
                    Hart1Parts {
                        permit: crate::system::cores::LaunchPermit::new(
                            secondary_launch,
                            clic1,
                            clic_observer1,
                            pending1,
                            enables1,
                            crate::peripherals::bus_monitor::BusMonitor::new(
                                bus_monitor.bus_monitor_harts,
                            ),
                        ),
                        line,
                        irq,
                        monitor_clock: crate::peripherals::bus_monitor::BusMonitorClock::new(
                            bus_monitor.hp_sys_clkrst_bus_monitor,
                        ),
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

/// The PSRAM that a program runs from, as its bootstrap brought it up. It has no operation:
/// who has it keeps it.
#[must_use = "the platform keeps the memory that the program runs from"]
pub struct ProgramMemory {
    _psram: PsramParts,
}

impl ProgramMemory {
    const fn received(psram: PsramParts) -> Self {
        Self { _psram: psram }
    }
}

/// What supplies the harts' domain and the LP system.
pub struct CoreVoltageParts {
    /// The two regulators in the active state.
    pub supply: CoreSupply,
    /// The voltage monitor, whose loop moves the regulators' codes.
    pub monitor: VoltageMonitor,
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
    pub fn rest(
        &mut self,
        active: &mut ActivePower<oer_soc_espressif_esp32s31_ip_pmu_block::Plls>,
    ) {
        self.supply.rest(active, &mut self.gating);
    }
}

/// The bootstrap's unstarted owners: console, timer, the SoC initializer,
/// the brownout detector, the analog bus, the three watchdogs the bootstrap takes over, the
/// clock, PLL power, PSRAM, cache and flash owners, and the MMU windows.
#[must_use = "the bootstrap's owners bring the chip up"]
pub struct Bootstrap {
    /// The bootstrap's rights to its own places.
    pub rights: ProgramRights,
    /// The early writer's parts, not yet installed.
    pub console: crate::peripherals::usb_serial_jtag::ConsoleParts,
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
    pub clock: crate::system::boot::BootClockTree,
    /// Explicit LP-fast root selection, before any LP consumer starts.
    pub lp_fast_clock: LpFastClock,
    /// The active state's words and the PLLs' power in it.
    pub active_power: ActivePower<oer_soc_espressif_esp32s31_ip_pmu_block::Plls>,
    /// The PSRAM's controller, command port, pads and MMU.
    pub psram: PsramParts,
    /// The temperature sensor, read once beside the search of the PSRAM's read point.
    pub sensor: crate::peripherals::temperature_sensor::ShutSensor<
        crate::peripherals::temperature_sensor::SensorPlacement,
    >,
    /// What the sensor stands on.
    pub sensor_supply: crate::peripherals::temperature_sensor::SensorSupply,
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
