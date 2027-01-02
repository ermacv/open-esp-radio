//! The operation: down the levels, the request, and back.

use oer_ip_espressif_systimer_access_order::{CounterLatch, Forwarded};
use oer_portable_machine_mmio::{Placement, RegisterOwner as _};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_drivers_baseband_pll as baseband_pll;
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::{
    Back, CpuClockDevices, CpuClockFailure, OnCrystal,
};
use oer_soc_espressif_esp32s31_drivers_lp_clocks::fast::{LpFastClock, RcFast};
use oer_soc_espressif_esp32s31_drivers_psram::PsramStartFailure;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::system_timer::Enables,
    power::sleep::{Depth, Sleep, SleepRegisters, SlowWaits},
    system::{
        boot::{BOOT_BUDGET, BootClockTree, CpuProfile},
        radio_parts::RadioParts,
        root::Hart1Parts,
    },
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference160Open;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, CoreSupply, Plls};
use oer_soc_espressif_family_boot::wait::BootDeadline;
use oer_soc_espressif_family_drivers_pmu::sleep::{
    self as asleep, SleepClocks, SleepError, SleepRequest, Slept, SlowClock,
};

use crate::{
    missed,
    psram::{Lent, Psram},
};

/// The power unit's words of a sleep with the slow clock that its times are counted by.
pub struct Sleeper {
    sleep: Sleep,
    rate: Hertz,
}

impl Sleeper {
    /// The sleeper by a slow clock of `rate`, as the bootstrap measured it; none where that runs too fast for a wait's field.
    pub fn new(registers: SleepRegisters, rate: Hertz) -> Option<Self> {
        Some(Self {
            sleep: registers.with_waits(SlowWaits::at(rate)?, Depth::Shallow),
            rate,
        })
    }

    pub const fn rate(&self) -> Hertz {
        self.rate
    }
}

/// What a sleep stops and gives back. See the README for what each shows.
pub struct Owners<'a> {
    pub tree: &'a mut BootClockTree,
    pub supply: &'a mut CoreSupply,
    pub radio: &'a mut RadioParts,
    pub psram: &'a mut Psram,
    pub cache: &'a mut L1Cache,
    pub hart1: &'a Hart1Parts,
    /// The system timer's load.
    pub timer: &'a mut Enables,
}

/// A sleep as it is asked for.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub depth: Depth,
    /// From here to the wake.
    pub length: Duration,
    /// How long past the wake the power unit may be silent before it is told so.
    pub late: Duration,
}

/// Why a sleep was not asked of the power unit, or had no outcome.
#[derive(Clone, Copy, Debug)]
pub enum Failure {
    /// The harts did not get to the crystal.
    Harts(CpuClockFailure),
    /// The PSRAM or a cache was not quiet in time.
    Memory(PsramStartFailure),
    Request(SleepError),
}

/// A sleep's end. Every level is up again, whatever `outcome` says.
pub struct Ended {
    pub outcome: Result<Slept, Failure>,
    /// The 160 MHz reference, open since the 480 MHz PLL is back: the tree is shared out by it.
    pub reference: Reference160Open,
    /// How long the 480 MHz PLL took to calibrate behind it.
    pub calibrated: Duration,
    /// The time that the system timer was given back.
    pub given: Duration,
}

/// Sleep as `asked`. `clock` is the system timer's clock, and `latch` its counter's.
pub fn sleep<K: Clock>(
    owners: Owners<'_>,
    sleeper: &mut Sleeper,
    asked: Asked,
    clock: &K,
    latch: &impl CounterLatch,
) -> Ended {
    oer_portable_machine_riscv::interrupt_free(|| {
        let Owners {
            tree,
            supply,
            radio,
            psram,
            cache,
            hart1: _,
            timer,
        } = owners;
        let rate = CounterRate::<SlowClock>::new(sleeper.rate);
        let sleep = &mut sleeper.sleep;
        sleep.to(asked.depth);
        let slow = asleep::now(sleep);
        let began = clock.now();
        let request = |sleep: &mut Sleep| {
            let wake_at = asleep::now(sleep).after(rate.ticks_up(asked.length));
            SleepRequest {
                wake_at,
                give_up_after: wake_at.after(rate.ticks_up(asked.late)),
                clocks: match asked.depth {
                    Depth::Shallow => SleepClocks::Running,
                    Depth::Deep => SleepClocks::Gated,
                },
            }
        };
        let mut active = ActivePower::new(radio.radio_phy.pmu_active_ck_power.lent());
        let outcome = match asked.depth {
            Depth::Shallow => {
                let request = request(sleep);
                asleep::sleep_until(sleep, request).map_err(Failure::Request)
            }
            Depth::Deep => {
                let fast = RcFast::of(
                    LpFastClock::new(radio.radio_clocks.lp_aon_radio_clock.lent()),
                    BOOT_BUDGET,
                    clock,
                );
                let devices = CpuClockDevices {
                    clocks: &mut tree.clocks,
                    divider: &mut tree.divider,
                    gates: &mut tree.gates,
                    power: &mut tree.power,
                    active: &mut active,
                    supply,
                };
                let profile = CpuProfile::DEFAULT.clock();
                let back = Back {
                    root: profile.root,
                    dividers: profile.dividers,
                    pll: profile.pll,
                    budget: BOOT_BUDGET,
                };
                let outcome = OnCrystal::of(devices, back, clock)
                    .map_err(Failure::Harts)
                    .and_then(|harts| {
                        let request = request(sleep);
                        let lent = Lent {
                            clocks: harts.devices.clocks,
                            divider: &mut tree.memory_divider,
                            gates: harts.devices.gates,
                            power: harts.devices.power,
                            active: harts.devices.active,
                            low_power: &mut radio.radio_clocks.modem_lpcon_chip_clocks,
                            modem: &mut radio.radio_clocks.modem_syscon_clocks,
                            bus: &mut radio.analog_bus,
                            cache,
                        };
                        psram
                            .unclocked(
                                lent,
                                #[inline(always)]
                                |_| asleep::sleep_until(sleep, request),
                            )
                            .map_err(Failure::Memory)?
                            .map_err(Failure::Request)
                    });
                // Every level inside it is up again.
                drop(fast);
                outcome
            }
        };
        let calibrating = clock.now();
        let reference = baseband_pll_back(tree, &mut active, clock);
        let calibrated = clock.now().saturating_duration_since(calibrating);
        let passed = asleep::now(sleep).since(slow);
        let counted =
            Duration::from_micros(clock.now().saturating_duration_since(began).as_micros());
        let stood = missed(rate, passed, counted);
        let given = match timer.forward(latch, stood) {
            Forwarded::Moved => stood,
            Forwarded::TooShort => Duration::ZERO,
        };
        Ended {
            outcome,
            reference,
            calibrated: Duration::from_micros(calibrated.as_micros()),
            given,
        }
    })
}

/// The 480 MHz PLL calibrated behind the sleep, and its reference open.
///
/// SOURCE: HW_S31_DEEP_SLEEP_WAKES_20270102; ESP-IDF b30ad8ba calibrates it behind every wake too
/// (ESP_IDF_4D59230D_S31_BBPLL_CALIBRATION).
fn baseband_pll_back<P: Placement, K: Clock + ?Sized>(
    tree: &mut BootClockTree,
    active: &mut ActivePower<Plls, P>,
    clock: &K,
) -> Reference160Open {
    // The console and the flash run from it: a program without it is one that the watchdog ends.
    loop {
        let devices = baseband_pll::Devices {
            clocks: &mut tree.clocks,
            gates: &mut tree.gates,
            power: &mut tree.power,
            active: &mut *active,
        };
        let deadline = BootDeadline::start(clock, BOOT_BUDGET);
        if let Ok(open) = baseband_pll::bring_up(devices, &deadline) {
            return open;
        }
    }
}
