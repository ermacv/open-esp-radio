//! The sleep itself, with the hart's interrupts masked.

use oer_hil_services_light_sleep::{Ended, Sleep as Asked};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_hal::power::sleep::{Sleep, SleepRegisters, SlowWaits};
use oer_soc_espressif_family_drivers_pmu::sleep::{
    self, Counts, Outcome, RejectCauses, SleepClocks, SleepError, SleepRequest, SlowClock,
    WakeCauses,
};

use crate::record::Kept;

/// The sleeper: the power unit's words and the slow clock's rate.
pub struct Sleeper {
    sleep: Sleep,
    rate: Hertz,
}

/// How long past its target a sleep may be without an outcome before it is told so.
const LATE: Duration = Duration::from_millis(1_000);

impl Sleeper {
    /// None where the slow clock's rate was not measured, or runs too fast for a wait's field.
    pub fn new(registers: SleepRegisters, rate: Option<Hertz>) -> Option<Self> {
        let rate = rate?;
        Some(Self {
            sleep: registers.with_waits(SlowWaits::at(rate)?),
            rate,
        })
    }

    pub const fn rate(&self) -> Hertz {
        self.rate
    }

    /// Sleep as `asked`, each told to `kept` before it begins and as it ends.
    pub fn sleep(&mut self, asked: Asked, kept: &mut Kept) {
        let rate = CounterRate::<SlowClock>::new(self.rate);
        let length = rate.ticks_up(Duration::from_millis(asked.for_ms));
        let late = rate.ticks_up(LATE);
        for _ in 0..asked.times {
            kept.begins();
            let (ended, steps) =
                oer_portable_machine_riscv::interrupt_free(|| once(&mut self.sleep, length, late));
            kept.ended(ended, steps);
        }
    }
}

/// One sleep until `length` from now.
fn once(sleep: &mut Sleep, length: Counts, late: Counts) -> (Ended, u32) {
    let wake_at = sleep::now(sleep).after(length);
    let request = SleepRequest {
        wake_at,
        give_up_after: wake_at.after(late),
        clocks: SleepClocks::Running,
    };
    match sleep::sleep_until(sleep, request) {
        Ok(slept) => {
            let steps = slept.resumed.since(slept.requested).count();
            let ended = match slept.outcome {
                Outcome::Woke {
                    causes: WakeCauses(causes),
                } => Ended::Woke(causes),
                Outcome::Rejected {
                    causes: RejectCauses(causes),
                } => Ended::Refused(causes),
            };
            (ended, u32::try_from(steps).unwrap_or(u32::MAX))
        }
        Err(SleepError::NoOutcome { .. }) => (Ended::NoOutcome, 0),
        Err(SleepError::Bound | SleepError::TooSoon { .. } | SleepError::BeyondCounter) => {
            (Ended::NotAsked, 0)
        }
    }
}
