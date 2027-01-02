//! The words of a sleep, the power unit's and the LP timer's, with its waits at the slow clock's rate: what the request
//! ([`request`](crate::request)) runs on.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/private_include/pmu_param.h:22-56,258-275,361-534` (the
//! light sleep's defaults and machine constants).

use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Hertz, Ticks};
use oer_soc_espressif_esp32s31_ip_pmu_block::{
    self as pmu, Depth, RawOutcome, RejectCauses, SleepClocks, SleepControl, SleepState,
    SleepWaits, WakeBy, WakeCauses,
};
use oer_soc_espressif_esp32s31_ip_rtc_timer_block::{
    self as rtc_timer, Count, Counts, SlowClock, WakeTimer,
};

use crate::request::{Access, Registers};

#[cfg(test)]
mod tests;

/// The fast RC oscillator, the PMU's work clock.
enum FastClock {}

/// Its nominal rate: nobody measured it, so a wait counted on it is as long as it is told
/// only as far as the clock keeps that rate.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clk_tree_defs.h:51`
/// (`SOC_CLK_RC_FAST_FREQ_APPROX` 17.5 MHz). The vendor converts with a calibrated period.
const FAST: CounterRate<FastClock> = CounterRate::new(Hertz::constant::<17_500_000>());

/// The PMU's minimum sleep, HP and LP, on the slow clock.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/private_include/pmu_param.h:499-503,512`
/// (`min_slp_time_us` 450, LP and HP).
const MIN_SLEEP: Duration = Duration::from_micros(450);
/// The LP regulator's power-up wait, on the slow clock.
///
/// SOURCE: `pmu_param.h:502` (`lp.analog_wait_time_us` 154).
const LP_ANALOG_WAIT: Duration = Duration::from_micros(154);
/// `$wait` as its field counts it on the fast clock, rounded up; checked where the crate
/// compiles.
macro_rules! fast {
    ($wait:expr) => {
        const {
            match field(FAST.ticks_up($wait)) {
                Some(field) => field,
                None => panic!("a wait wider than its field"),
            }
        }
    };
}

/// `counts` as a field of `WIDTH` bits; none where it is wider.
const fn field<C, const WIDTH: u32>(counts: Ticks<C, u64>) -> Option<U32<WIDTH>> {
    match counts.narrow() {
        Some(counts) => match U32::new(counts.count()) {
            Ok(field) => Some(field),
            Err(_) => None,
        },
        None => None,
    }
}

/// The HP regulator's power-up wait.
///
/// SOURCE: `pmu_param.h:515` (`hp.analog_wait_time_us` 154).
const HP_ANALOG_WAIT: U32<16> = fast!(Duration::from_micros(154));
/// The main crystal's stabilization as a wake brings it back.
///
/// SOURCE: `pmu_param.h:527` (`hp.xtal_wait_stable_time_us` 250) and `pmu_sleep.c:195-199` (cycles of the
/// fast clock where the crystal was off).
const XTAL_STABLE: U32<16> = fast!(XTAL_WAIT);
const XTAL_WAIT: Duration = Duration::from_micros(250);
/// The PLLs' stabilization.
///
/// SOURCE: `pmu_param.h:528` (`hp.pll_wait_stable_time_us` 50).
const PLL_STABLE: U32<16> = fast!(Duration::from_micros(50));
/// The digital power supply and power-up waits, HP and LP.
///
/// SOURCE: `pmu_param.h:508-509,520-521` (`power_supply_wait_time_us`,
/// `power_up_wait_time_us` 2).
const POWER_WAIT: Duration = Duration::from_micros(2);
/// The isolation and reset waits, HP and LP.
///
/// SOURCE: `pmu_param.h:506-507,518-519` (`isolate_wait_time_us`,
/// `reset_wait_time_us` 1).
const CONTROL_WAIT: U32<8> = fast!(Duration::from_micros(1));

/// The waits of a sleep that the slow clock counts, at the rate it was measured at: each at
/// least as long as it is told. At a nominal rate they were not: the clock runs above it on
/// each board that was measured, and 450 us took 403 to 433.
///
/// SOURCE: HW_S31_RC_SLOW_THREE_BOARDS_20261225.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowWaits {
    min_sleep: U32<8>,
    lp_analog: U32<8>,
    /// The crystal's, where it stays on: the slow clock counts it then.
    crystal: U32<16>,
}

impl SlowWaits {
    /// The waits at `rate`, or none where a field is too narrow for one: at 566 kHz and
    /// above, four times what any board runs at.
    pub const fn at(rate: Hertz) -> Option<Self> {
        let rate = CounterRate::<SlowClock>::new(rate);
        match (
            field(rate.ticks_up(MIN_SLEEP)),
            field(rate.ticks_up(LP_ANALOG_WAIT)),
            field(rate.ticks_up(XTAL_WAIT)),
        ) {
            (Some(min_sleep), Some(lp_analog), Some(crystal)) => Some(Self {
                min_sleep,
                lp_analog,
                crystal,
            }),
            _ => None,
        }
    }
}

/// The power unit's words of a sleep and the LP timer's.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SleepRegisters<
    P: Placement = pmu::Placed,
    Q: Placement = pmu::Placed,
    T: Placement = rtc_timer::Placed,
> {
    state: SleepState<P>,
    control: SleepControl<Q>,
    timer: WakeTimer<T>,
}

impl<P: Placement, Q: Placement, T: Placement> SleepRegisters<P, Q, T> {
    /// The words of the three devices, as the chip's root gives them.
    pub const fn new(state: SleepState<P>, control: SleepControl<Q>, timer: WakeTimer<T>) -> Self {
        Self {
            state,
            control,
            timer,
        }
    }

    /// One sleep to `depth`, whose slow waits are `waits`: those of the slow clock as it was measured for it.
    pub const fn with_waits(&mut self, waits: SlowWaits, depth: Depth) -> Sleep<'_, P, Q, T> {
        Sleep {
            registers: self,
            waits,
            depth,
        }
    }
}

/// The sleep's words with the waits of this chip's slow clock: what the request
/// runs on.
pub struct Sleep<
    'r,
    P: Placement = pmu::Placed,
    Q: Placement = pmu::Placed,
    T: Placement = rtc_timer::Placed,
> {
    registers: &'r mut SleepRegisters<P, Q, T>,
    waits: SlowWaits,
    depth: Depth,
}

impl<P: Placement, Q: Placement, T: Placement> Registers for Sleep<'_, P, Q, T> {
    /// Twice the PMU's minimum sleep: the minimum and the entry.
    fn min_sleep(&self) -> Counts {
        Counts::new(u64::from(self.waits.min_sleep.get())).saturating_mul(2)
    }

    fn configure_state(&mut self, _: Access<'_>, clocks: SleepClocks) {
        self.registers.state.configure(self.depth, clocks);
    }

    fn configure_waits(&mut self, _: Access<'_>) {
        self.registers.control.set_waits(&SleepWaits {
            min_sleep: self.waits.min_sleep,
            hp_analog: HP_ANALOG_WAIT,
            lp_analog: self.waits.lp_analog,
            hp_power: fast!(POWER_WAIT),
            lp_power_up: fast!(POWER_WAIT),
            lp_supply: fast!(POWER_WAIT),
            control: CONTROL_WAIT,
            crystal: match self.depth {
                Depth::Shallow => self.waits.crystal,
                Depth::Deep => XTAL_STABLE,
            },
            pll: PLL_STABLE,
        });
    }

    fn capture_rtc(&mut self, _: Access<'_>) {
        self.registers.timer.capture();
    }

    fn captured_rtc(&self, _: Access<'_>) -> Count {
        self.registers.timer.captured()
    }

    fn acknowledge_rtc_wake(&mut self, _: Access<'_>) {
        self.registers.timer.acknowledge();
    }

    fn rtc_wake_pending(&mut self, _: Access<'_>) -> bool {
        self.registers.timer.is_pending()
    }

    fn arm_rtc_target(&mut self, _: Access<'_>, at: Count) {
        self.registers.timer.arm(at);
    }

    fn select_wake(&mut self, _: Access<'_>, by: WakeBy) {
        self.registers.control.select_wake(by);
    }

    fn disable_reject(&mut self, _: Access<'_>) {
        self.registers.control.disable_reject();
    }

    fn acknowledge_outcome(&mut self, _: Access<'_>) {
        self.registers.control.acknowledge_outcome();
    }

    fn request_sleep(&mut self, _: Access<'_>) {
        self.registers.control.request();
    }

    fn outcome(&mut self, _: Access<'_>) -> RawOutcome {
        self.registers.control.outcome()
    }

    fn wake_causes(&self, _: Access<'_>) -> WakeCauses {
        self.registers.control.wake_causes()
    }

    fn reject_causes(&self, _: Access<'_>) -> RejectCauses {
        self.registers.control.reject_causes()
    }
}
