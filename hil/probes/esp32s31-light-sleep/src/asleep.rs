//! The sleep itself, asked for from the SRAM while the PSRAM has no clock.

use oer_hil_services_light_sleep::{Ended, How, Part};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_hal::power::sleep::{
    Depth, Domains, Forces, Sleep, SleepRegisters, SlowWaits, State, Words,
};
use oer_soc_espressif_family_drivers_pmu::sleep::{
    self, Counts, Outcome, RejectCauses, SleepClocks, SleepError, SleepRequest, SlowClock,
    WakeCauses,
};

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
            sleep: registers.with_waits(SlowWaits::at(rate)?, state(How::Deep)),
            rate,
        })
    }

    pub const fn rate(&self) -> Hertz {
        self.rate
    }

    /// One sleep of `for_ms`, as it is asked of the power unit; what it is asked by is reckoned here, over the
    /// PSRAM.
    pub fn next(&mut self, for_ms: u32, how: How) -> Next<'_> {
        self.sleep.to(state(how));
        let rate = CounterRate::<SlowClock>::new(self.rate);
        Next {
            length: rate.ticks_up(Duration::from_millis(for_ms)),
            late: rate.ticks_up(LATE),
            sleep: &mut self.sleep,
            how,
        }
    }
}

/// A sleep about to be asked for.
pub struct Next<'a> {
    sleep: &'a mut Sleep,
    length: Counts,
    late: Counts,
    how: How,
}

/// Whether a sleep asked for so has the vendor's words of `part`.
pub fn with(how: How, part: Part) -> bool {
    match how {
        How::Shallow => false,
        How::ShallowReleased => part == Part::Forces,
        How::Deep | How::DeepDomainsDown | How::DeepWordsAlone => true,
        How::DeepWithout(out) => out != part && out != Part::All,
    }
}

/// Whether the PLLs and the crystal go off.
pub fn deep(how: How) -> bool {
    !matches!(how, How::Shallow | How::ShallowReleased)
}

/// The words of a sleep asked for so.
fn state(how: How) -> State {
    let words = |part| {
        if with(how, part) {
            Words::AsVendor
        } else {
            Words::AsReset
        }
    };
    State {
        depth: if deep(how) {
            Depth::Deep
        } else {
            Depth::Shallow
        },
        forces: if with(how, Part::Forces) {
            Forces::Released
        } else {
            Forces::AsReset
        },
        domains: if how == How::DeepDomainsDown {
            Domains::ModemAndLpPeripheralsDown
        } else {
            Domains::Powered
        },
        modem: words(Part::ModemState),
        retention: words(Part::Retention),
    }
}

impl Next<'_> {
    /// Ask for it, and its end. A deep one is called from the SRAM, on the harts' crystal.
    #[inline(always)]
    pub fn take(self) -> (Ended, u32) {
        once(self.sleep, self.length, self.late, self.how)
    }
}

/// One sleep until `length` from now.
#[inline(always)]
fn once(sleep: &mut Sleep, length: Counts, late: Counts, how: How) -> (Ended, u32) {
    let wake_at = sleep::now(sleep).after(length);
    let request = SleepRequest {
        wake_at,
        give_up_after: wake_at.after(late),
        clocks: if deep(how) {
            SleepClocks::Gated
        } else {
            SleepClocks::Running
        },
    };
    if how == How::DeepWordsAlone {
        sleep::prepare(sleep, request);
        return (Ended::NotAsked, 0);
    }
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
