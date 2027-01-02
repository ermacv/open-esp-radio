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
use oer_soc_espressif_esp32s31_drivers_lp_clocks::{
    fast::{LpFastClock, RcFast},
    slow::{self, FrequencyCounter, MeasureFailure},
};
use oer_soc_espressif_esp32s31_drivers_psram::PsramStartFailure;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{system_timer::Enables, timer_group::ShutAlarm0},
    power::sleep::{Depth, Sleep, SleepRegisters, SlowWaits},
    system::{
        boot::{BootClockTree, CpuProfile},
        radio_parts::RadioParts,
        root::{Hart1Parts, SlowClockParts},
    },
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference160Open;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, CoreSupply};
use oer_soc_espressif_family_boot::{
    slow_clock::SlowClockFailure,
    wait::{BootDeadline, WaitFailure},
};
use oer_soc_espressif_family_drivers_pmu::sleep::{
    self as asleep, SleepClocks, SleepError, SleepRequest, Slept, SlowClock,
};

use crate::{
    SLOW_CLOCK, TRIES, missed,
    psram::{Lent, Psram},
};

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
    /// The power unit's words of a sleep, and the LP timer's.
    pub registers: &'a mut SleepRegisters,
    /// What the slow clock is measured by, and the group that it lies in, whose alarm is off.
    pub slow_clock: &'a mut SlowClockParts,
    pub timer_group: &'a mut ShutAlarm0,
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
    /// The slow clock has no rate that a sleep can be counted by: no level was gone down.
    SlowClock(MeasureFailure),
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
        /// The slow clock's rate, measured ahead of it; none where that failed.
        rate: Option<Hertz>,
        /// The time that the system timer was given back.
        given: Duration,
        /// From the first step awake to the PSRAM, and to the end.
        memory: Duration,
        all: Duration,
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
            registers,
            slow_clock,
            timer_group,
        } = owners;
        let (hertz, waits) = match measured(slow_clock, timer_group, clock) {
            Ok(measured) => measured,
            Err(failure) => {
                // The PLL runs on: no level was gone down.
                return Ended::Up {
                    outcome: Err(Failure::SlowClock(failure)),
                    reference: tree.clocks.open_reference_160m(),
                    calibrated: Duration::ZERO,
                    rate: None,
                    given: Duration::ZERO,
                    memory: Duration::ZERO,
                    all: Duration::ZERO,
                };
            }
        };
        let rate = CounterRate::<SlowClock>::new(hertz);
        let mut words = registers.with_waits(waits, asked.depth);
        let sleep = &mut words;
        let slow = asleep::now(sleep);
        let began = clock.now();
        let request = |sleep: &mut Sleep<'_>| {
            let wake_at = asleep::now(sleep).after(rate.ticks_up(asked.length));
            SleepRequest {
                wake_at,
                give_up_after: wake_at.after(rate.ticks_up(asked.late)),
                clocks: match asked.depth {
                    Depth::Shallow | Depth::Mapped { .. } => SleepClocks::Running,
                    Depth::Deep => SleepClocks::Gated,
                },
            }
        };
        let mut active = ActivePower::new(radio.radio_phy.pmu_active_ck_power.lent());
        let mut woke = began;
        let mut memory = clock.now().saturating_duration_since(began);
        let (outcome, back) = match asked.depth {
            Depth::Shallow | Depth::Mapped { .. } => {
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
                                    |_| {
                                        let slept = asleep::sleep_until(sleep, request);
                                        woke = clock.now();
                                        slept
                                    },
                                    lost,
                                );
                                memory = clock.now().saturating_duration_since(woke);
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
        let all = clock.now().saturating_duration_since(woke);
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
                rate: Some(hertz),
                given,
                memory: Duration::from_micros(memory.as_micros()),
                all: Duration::from_micros(all.as_micros()),
            },
            Err(lost) => Ended::Down { outcome, lost },
        }
    })
}

/// The slow clock's rate now, and the waits that it counts. On the crystal and the harts' PLL, ahead of every level.
fn measured<K: Clock>(
    slow_clock: &mut SlowClockParts,
    timer_group: &mut ShutAlarm0,
    clock: &K,
) -> Result<(Hertz, SlowWaits), MeasureFailure> {
    let group = timer_group.open();
    let SlowClockParts {
        counter,
        clock: target,
    } = slow_clock;
    let mut counter = FrequencyCounter::new(counter.opened(&group));
    let deadline = BootDeadline::start(clock, TRIES.each);
    let rate = slow::measure(&mut counter, target, &SLOW_CLOCK, &deadline)?.rate();
    let waits =
        SlowWaits::at(rate).ok_or(MeasureFailure::Count(SlowClockFailure::RateOutOfRange))?;
    Ok((rate, waits))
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
