//! The operation: down the levels, the request, and back.

use oer_ip_espressif_systimer_access_order::{CounterLatch, Forwarded};
use oer_portable_machine_mmio::RegisterOwner as _;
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
        boot::{BootClockTree, CpuProfile},
        radio_parts::RadioParts,
        root::Hart1Parts,
    },
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference160Open;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, CoreSupply};
use oer_soc_espressif_family_boot::wait::WaitFailure;
use oer_soc_espressif_family_drivers_pmu::sleep::{
    self as asleep, SleepClocks, SleepError, SleepRequest, Slept, SlowClock,
};

use crate::{
    TRIES, missed,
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
    /// The LP system's fast clock did not get to its oscillator.
    LpClock(WaitFailure),
    /// The harts did not get to the crystal.
    Harts(CpuClockFailure),
    /// The PSRAM or a cache was not quiet in time.
    Memory(PsramStartFailure),
    Request(SleepError),
}

/// A sleep's end. The system timer has the slept time again in both.
pub enum Ended {
    /// Every level is up again, whatever `outcome` says.
    Up {
        outcome: Result<Slept, Failure>,
        /// The 160 MHz reference, open since the 480 MHz PLL is back: the tree is shared out by it.
        reference: Reference160Open,
        /// How long the 480 MHz PLL took to calibrate behind it.
        calibrated: Duration,
        /// The time that the system timer was given back.
        given: Duration,
    },
    /// One did not come back in any of its tries. The program goes on from the PSRAM, on the crystal where it is the
    /// harts'; there is no reference, so nothing that runs from the 480 MHz PLL goes on.
    Down {
        outcome: Result<Slept, Failure>,
        lost: Lost,
    },
}

/// What did not come back, the first of it, with what was observed.
#[derive(Clone, Copy, Debug)]
pub enum Lost {
    HartsPll(CpuClockFailure),
    LpClock(WaitFailure),
    BasebandPll(WaitFailure),
}

/// Sleep as `asked`. `clock` is the system timer's clock, and `latch` its counter's. `lost` is the way out of a program
/// whose PSRAM has no clock ([`Psram::unclocked`]).
pub fn sleep<K: Clock>(
    owners: Owners<'_>,
    sleeper: &mut Sleeper,
    asked: Asked,
    clock: &K,
    latch: &impl CounterLatch,
    lost: impl FnOnce(PsramStartFailure) -> !,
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
        let (outcome, back) = match asked.depth {
            Depth::Shallow => {
                let request = request(sleep);
                let outcome = asleep::sleep_until(sleep, request).map_err(Failure::Request);
                (outcome, Ok(()))
            }
            Depth::Deep => {
                let fast = LpFastClock::new(radio.radio_clocks.lp_aon_radio_clock.lent());
                match RcFast::of(fast, TRIES, clock) {
                    Err(not) => (
                        Err(Failure::LpClock(not.why)),
                        not.back.map_err(Lost::LpClock),
                    ),
                    Ok(fast) => {
                        let devices = CpuClockDevices {
                            clocks: &mut tree.clocks,
                            divider: &mut tree.divider,
                            gates: &mut tree.gates,
                            power: &mut tree.power,
                            active: &mut active,
                            supply,
                        };
                        let (outcome, harts) = match OnCrystal::of(devices, back(), clock) {
                            Err(not) => (
                                Err(Failure::Harts(not.why)),
                                not.back.map_err(Lost::HartsPll),
                            ),
                            Ok(harts) => {
                                let request = request(sleep);
                                let under = Lent {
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
                                let asked = psram.unclocked(
                                    under,
                                    #[inline(always)]
                                    |_| asleep::sleep_until(sleep, request),
                                    lost,
                                );
                                let outcome = asked
                                    .map_err(Failure::Memory)
                                    .and_then(|slept| slept.map_err(Failure::Request));
                                (outcome, harts.end().map_err(Lost::HartsPll))
                            }
                        };
                        let fast = fast.end().map_err(Lost::LpClock);
                        (outcome, harts.and(fast))
                    }
                }
            }
        };
        let calibrating = clock.now();
        let reference = back.and_then(|()| {
            let devices = baseband_pll::Devices {
                clocks: &mut tree.clocks,
                gates: &mut tree.gates,
                power: &mut tree.power,
                active: &mut active,
            };
            baseband_pll::bring_back(devices, TRIES, clock).map_err(Lost::BasebandPll)
        });
        let calibrated = clock.now().saturating_duration_since(calibrating);
        let passed = asleep::now(sleep).since(slow);
        let counted =
            Duration::from_micros(clock.now().saturating_duration_since(began).as_micros());
        let stood = missed(rate, passed, counted);
        let given = match timer.forward(latch, stood) {
            Forwarded::Moved => stood,
            Forwarded::TooShort => Duration::ZERO,
        };
        match reference {
            Ok(reference) => Ended::Up {
                outcome,
                reference,
                calibrated: Duration::from_micros(calibrated.as_micros()),
                given,
            },
            Err(lost) => Ended::Down { outcome, lost },
        }
    })
}

/// The harts' way back: the clock that the bootstrap gave them.
const fn back() -> Back {
    let profile = CpuProfile::DEFAULT.clock();
    Back {
        root: profile.root,
        dividers: profile.dividers,
        pll: profile.pll,
        tries: TRIES,
    }
}
