//! The takeover of the ground that the bootstrap left, without a cold boot: from the root's
//! unstarted parts to the program's devices. A watchdog is armed at each step: the bootstrap's,
//! which it handed over fed, until the program's own is.
use super::rights::{ConsoleEvents, Hart1Mail, Hart1Work};
use super::{
    AddressFuseRegisters, BrownoutOn, CoreControlRegisters, EntropyRegisters, Group0, Group1,
    InterruptBlocks, L1Cache, MacInterruptEventRegisters, MainWatchdog0, MainWatchdog1, RadioParts,
    ResetCauseRegisters, SleepParts, SoftwareInterrupts, SystemTimer, Uart0ClockRegisters,
};
use crate::peripherals::cache::CacheCounters;
pub use crate::peripherals::system_timer::Gate;
use crate::peripherals::system_timer::{SystimerClock, system_timer};
use crate::peripherals::timer_group::{ShutAlarm, ShutAlarm0, ShutAlarm1};
use crate::system::boot::{Clocks, EarlyConsole};
use oer_ip_espressif_rtc_wdt_block::{ArmedRtcWatchdog, RtcWatchdog, SuperWatchdog};
use oer_portable_memory_placement::Right;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    TimerGroup0Clock, TimerGroup1Clock, TimerGroup1Found,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::WatchdogPlaced;
use oer_soc_espressif_esp32s31_pac::ownership::DebugPeripherals;
use oer_soc_espressif_esp32s31_platform::cores::{self, Cores};
use oer_soc_espressif_esp32s31_platform::rights::{ClockCounter, Cpu1Line};
use oer_soc_espressif_esp32s31_platform::software_interrupt::{FromCpu1, FromCpu1Irq, WakeLine};
use oer_soc_espressif_family_boot::slow_clock::NoSlowClock;
use oer_soc_espressif_family_contracts_platform::HartLine;
use oer_soc_espressif_family_interrupt_table::TableRight;

/// The root's parts as the runtime's split gives them, no word of them written.
#[must_use = "the program has its devices of these parts alone"]
pub struct Unadopted {
    pub(super) console: EarlyConsole,
    pub(super) core_control: CoreParts,
    pub(super) debug: DebugParts,
    pub(super) watchdogs: WatchdogParts,
    pub(super) resources: RuntimeResources,
}

/// Uninstalled fatal/core-control owners.
pub(super) struct CoreParts {
    pub(super) core: CoreControlRegisters,
    pub(super) uart0: Uart0ClockRegisters,
    pub(super) core_right: Right<oer_soc_espressif_esp32s31_platform::rights::CoreControl>,
    pub(super) uart0_right: Right<oer_soc_espressif_esp32s31_platform::rights::Uart0Clock>,
}
/// Unpublished per-hart debug observers.
pub(super) struct DebugParts(
    pub(super) DebugPeripherals,
    pub(super) Right<oer_soc_espressif_esp32s31_platform::rights::DebugStatus>,
);

/// The watchdogs and the timer groups' clock words as the runtime's split
/// gives them, unwritten: the composition's arming step takes them.
pub struct WatchdogParts {
    pub main0: MainWatchdog0,
    pub main1: MainWatchdog1,
    pub group0: TimerGroup0Clock,
    pub group1: TimerGroup1Found,
    pub rtc: RtcWatchdog<WatchdogPlaced>,
    pub super_watchdog: SuperWatchdog<WatchdogPlaced>,
}

/// The watchdogs as the runtime's arming leaves them: both main watchdogs
/// stopped, the RTC watchdog armed, the super watchdog fed by the hardware.
pub struct Watchdogs {
    pub main0: MainWatchdog0,
    pub main1: MainWatchdog1,
    pub rtc: ArmedRtcWatchdog<WatchdogPlaced>,
    pub super_watchdog: SuperWatchdog<WatchdogPlaced>,
}

/// What the arming gives: the watchdogs, and the timer groups' clock words, each group shut behind its watchdog's stop.
pub struct Armed {
    pub watchdogs: Watchdogs,
    pub group0: TimerGroup0Clock,
    pub group1: TimerGroup1Clock,
}

/// The system timer as the split gives it, no word of it read.
pub(super) struct ShutSystemTimer {
    pub(super) clock: SystimerClock,
    pub(super) timer: oer_soc_espressif_esp32s31_pac::ownership::SystemTimerPeripherals,
    pub(super) counter: Right<ClockCounter>,
}

/// How the start found the gates that the bootstrap opened for it. One found shut was opened anew, and is
/// the bootstrap's fault, which the start tells.
#[derive(Clone, Copy, Debug)]
pub struct HandedOver {
    pub system_timer: Gate,
}

/// Remaining unstarted resources.
pub(super) struct RuntimeResources {
    pub(super) clocks: Clocks,
    pub(super) kept: super::Kept,
    pub(super) psram: crate::system::boot::PsramParts,
    pub(super) rights: super::ProgramRights,
    pub(super) console_events: Right<ConsoleEvents>,
    pub(super) table: Right<TableRight>,
    pub(super) brownout: BrownoutOn,
    pub(super) aes: crate::peripherals::aes::AesParts,
    pub(super) crypto_clocks: crate::peripherals::crypto_clocks::CryptoClockWords,
    pub(super) ecc: crate::peripherals::ecc::EccParts,
    pub(super) sha: crate::peripherals::sha::ShaParts,
    pub(super) system_timer: ShutSystemTimer,
    pub(super) timg0_alarm: ShutAlarm<Group0, ()>,
    pub(super) slow_clock: super::SlowClockParts,
    pub(super) timg1_alarm: ShutAlarm<Group1, ()>,
    pub(super) monitor_clock: crate::peripherals::bus_monitor::BusMonitorClock,
    pub(super) counters: crate::peripherals::bus_monitor::Counters,
    pub(super) cache_counters: CacheCounters,
    pub(super) software_interrupts: SoftwareInterrupts,
    pub(super) interrupt_matrix:
        oer_soc_espressif_esp32s31_platform::interrupt_controller::MatrixParts,
    pub(super) pend_lines: oer_soc_espressif_esp32s31_platform::PendLines<'static>,
    pub(super) efuse: AddressFuseRegisters,
    pub(super) entropy: EntropyRegisters,
    pub(super) sleep: SleepParts,
    pub(super) core_voltage: super::CoreVoltageParts,
    pub(super) reset_cause: ResetCauseRegisters,
    pub(super) hart1: Hart1Parts,
    pub(super) mac_events: MacInterruptEventRegisters,
    pub(super) radio: RadioParts,
    pub(super) flash: FlashParts,
    pub(super) cache: L1Cache,
}

/// The flash's two controllers' partitions, at rest: the cache's side
/// (`SPI0`) and the command port (`SPI1`), with the word of their clock and
/// reset. The runtime writes none of them; a probe reads them and pulses the reset.
pub struct FlashParts {
    pub clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashControllerClock,
    pub cache_side: oer_ip_espressif_spi_mem_c_block::registers::Controller<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashControllerPlaced,
    >,
    pub command_port: oer_ip_espressif_spi1_mem_c_block::registers::CommandPort<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashPortPlaced,
    >,
}

/// Adopted hardware owners, also usable by an isolated verifier session.
/// This is not the staged runtime: it contains no handoff or mapping proof.
#[must_use = "the initialized owners belong to a session or the staged runner"]
pub struct PlatformParts {
    pub hardware: Hardware,
    pub interrupts: InterruptBlocks,
    /// The right to the tokens of the program's interrupt table
    /// ([`Table::tokens`](oer_soc_espressif_family_interrupt_table::Table::tokens)).
    pub table: Right<TableRight>,
    /// What hart 1 is brought up with, for an image that runs it.
    pub hart1: Hart1Parts,
    /// What the program has no hand in, for the platform to keep.
    pub kept: super::Kept,
}

/// The system timer, and the one right to the cell in which every clock finds its counter.
pub struct SystemTimerParts {
    pub timer: SystemTimer,
    pub clock: Right<ClockCounter>,
}

/// What an image's start brings hart 1 up with.
#[must_use = "without its parts hart 1 is not started before the next reset"]
pub struct Hart1Parts {
    /// The one-shot authority to start the hart (`Cores::start_secondary`):
    /// its interrupt grant (its route bank and CLIC parts) and the ROM's
    /// wake-stub word.
    pub permit: oer_soc_espressif_esp32s31_platform::cores::LaunchPermit,
    /// The hart's own software line, which wakes it where it rests.
    pub line: HartLine<WakeLine<FromCpu1>, Right<Cpu1Line>>,
    /// That line's part for its handler.
    pub irq: FromCpu1Irq,
    /// The place of what the hart is handed at its bring-up.
    pub mail: Right<Hart1Mail>,
    /// The place of what crosses between a program and the hart.
    pub work: Right<Hart1Work>,
}

/// The console as the start hands it on: the early writer, until its device is made of both.
pub struct ConsoleAtStart {
    pub early: EarlyConsole,
    /// The right to the one place of what its handler tells.
    pub events: Right<ConsoleEvents>,
}

/// Hardware consumed by tasks or a verifier session after driver adoption.
pub struct Hardware {
    /// The clock tree, whose shares say who runs from it.
    pub clocks: Clocks,
    /// The console, as the early writer until its device is made of it.
    pub console: ConsoleAtStart,
    /// The program's rights to its places.
    pub rights: super::ProgramRights,
    /// The owner of the cores: a secondary hart's state, park and start. It stays
    /// on the boot hart.
    pub cores: Cores,
    /// The brownout detector, which watches the supply since the bootstrap set it up. Its driver
    /// switches it off and on (`drivers/brownout`); let go, it watches on.
    pub brownout: BrownoutOn,
    /// The CPU AES block.
    pub aes: crate::peripherals::aes::AesParts,
    /// The gates, the resets and the sources of the crypto blocks, whose group is made with the
    /// share of the reference.
    pub crypto_clocks: crate::peripherals::crypto_clocks::CryptoClockWords,
    /// The ECC accelerator (`ip/espressif/ecc`).
    pub ecc: crate::peripherals::ecc::EccParts,
    /// The SHA accelerator (`ip/espressif/sha`).
    pub sha: crate::peripherals::sha::ShaParts,
    pub watchdogs: Watchdogs,
    pub system_timer: SystemTimerParts,
    /// How the start found what the bootstrap handed over running.
    pub found: HandedOver,
    /// The alarm of timer group zero, the group shut: its taker opens it.
    pub timg0_alarm: ShutAlarm0,
    /// What the slow clock is measured by, its group opened by [`ShutAlarm0::open`].
    pub slow_clock: super::SlowClockParts,
    /// The alarm of timer group one, the group shut.
    pub timg1_alarm: ShutAlarm1,
    /// The bus monitor's clocks, open as the program has them: the monitor records each hart that runs.
    pub monitor_clock: crate::peripherals::bus_monitor::BusMonitorClock,
    /// Where each hart is while it runs: a HIL image's sampler sees hart 1 by it.
    pub counters: crate::peripherals::bus_monitor::Counters,
    /// The L1 cache's access counters and geometry; no product owner
    /// uses them.
    pub cache_counters: CacheCounters,
    pub software_interrupts: SoftwareInterrupts,
    /// Hart 0's pend lines: the pend handle of a level task's line, fixed
    /// at build, from either hart.
    pub pend_lines: oer_soc_espressif_esp32s31_platform::PendLines<'static>,
    pub efuse: AddressFuseRegisters,
    pub entropy: EntropyRegisters,
    /// The PMU's light-sleep request and the LP timer that wakes it.
    pub sleep: SleepParts,
    /// The regulators of the harts and of the LP system, and on a calibrated chip the loop
    /// that drives them, running, as the bootstrap handed it over. A read of the codes writes
    /// nothing; to let the parts go writes nothing either, and the loop runs on.
    pub core_voltage: super::CoreVoltageParts,
    pub reset_cause: ResetCauseRegisters,
    pub mac_events: MacInterruptEventRegisters,
    pub radio: RadioParts,
    /// The settle counter at the harts' rate ([`Clocks::HARTS`]): a copy for each driver
    /// that settles.
    pub cycles: oer_soc_espressif_esp32s31_platform::cycles::CycleCounter,
    /// The flash's controllers' partitions, at rest, with the word of their clock.
    pub flash: FlashParts,
    /// The PSRAM that the program runs from, as its bootstrap brought it up: who takes it out of its clocks
    /// lends these to its driver, and runs from the SRAM meanwhile.
    pub psram: crate::system::boot::PsramParts,
    /// The L1 caches' suspension and sync engine, at rest. The
    /// runtime calls neither; a probe reads the flash under it.
    pub cache: L1Cache,
}

impl Unadopted {
    /// Take the ground over: the core-control words installed, the watchdogs armed by
    /// `arm_watchdogs`, the debug status published, and the devices given. This neither resets nor
    /// remaps the PSRAM nor starts a second cold boot. The boot hart's interrupts are in what it
    /// gives and nowhere else, so no interrupt context is made before the program's own watchdog runs.
    ///
    /// The core-control words come first: a refusal's fatal path resets the chip by them, and the
    /// watchdog is what does it where they do not. So `arm_watchdogs` is shown their owner.
    ///
    /// # Errors
    /// [`NoSlowClock`], `arm_watchdogs`'s. The chip can be reset by then, and the bootstrap's
    /// watchdog is armed, so a refusal never ends in a halt.
    pub fn adopt(
        self,
        arm_watchdogs: impl FnOnce(WatchdogParts, &Cores) -> Result<Armed, NoSlowClock>,
    ) -> Result<PlatformParts, NoSlowClock> {
        let Self {
            console,
            core_control:
                CoreParts {
                    core,
                    uart0,
                    core_right,
                    uart0_right,
                },
            debug: DebugParts(debug, debug_right),
            watchdogs,
            resources,
        } = self;
        let cores = cores::install((core, core_right), (uart0, uart0_right));
        let Armed {
            watchdogs,
            group0,
            group1,
        } = arm_watchdogs(watchdogs, &cores)?;
        oer_soc_espressif_esp32s31_platform::publish_debug_status(debug, debug_right);
        let RuntimeResources {
            clocks,
            kept,
            psram,
            rights,
            console_events,
            table,
            brownout,
            aes,
            crypto_clocks,
            ecc,
            sha,
            system_timer,
            timg0_alarm,
            slow_clock,
            timg1_alarm,
            monitor_clock,
            counters,
            cache_counters,
            software_interrupts,
            interrupt_matrix,
            pend_lines,
            efuse,
            entropy,
            sleep,
            core_voltage,
            reset_cause,
            hart1,
            mac_events,
            radio,
            flash,
            cache,
        } = resources;
        // Before the first read of the counter, which the start's first line makes.
        let (clock, timer_gate) = system_timer.clock.taken();
        let system_timer = SystemTimerParts {
            timer: self::system_timer(system_timer.timer, &clock),
            clock: system_timer.counter,
        };
        Ok(PlatformParts {
            table,
            kept,
            hart1,
            interrupts: InterruptBlocks::new(interrupt_matrix),
            hardware: Hardware {
                console: ConsoleAtStart {
                    early: console,
                    events: console_events,
                },
                clocks,
                rights,
                cores,
                brownout,
                aes,
                crypto_clocks,
                ecc,
                sha,
                watchdogs,
                system_timer,
                found: HandedOver {
                    system_timer: timer_gate,
                },
                timg0_alarm: timg0_alarm.beside(group0),
                slow_clock,
                timg1_alarm: timg1_alarm.beside(group1),
                monitor_clock,
                counters,
                cache_counters,
                software_interrupts,
                pend_lines,
                efuse,
                entropy,
                sleep,
                core_voltage,
                reset_cause,
                mac_events,
                radio,
                cycles: oer_soc_espressif_esp32s31_platform::cycles::CycleCounter::new(
                    oer_portable_time_values::CounterRate::new(Clocks::HARTS),
                ),
                flash,
                psram,
                cache,
            },
        })
    }
}
