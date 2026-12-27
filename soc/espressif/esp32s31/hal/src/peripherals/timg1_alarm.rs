//! TIMG1 T0's relative one-shot alarm with disjoint program and IRQ owners,
//! the same operations as [`timg0_alarm`](super::timg0_alarm) on timer group
//! one's words. No product timer uses it; a HIL image's PC sampler does. The
//! program part moves with whoever arms it; the handler retains its interrupt
//! part for the image's lifetime. No state or lock is shared.
//!
//! T0's program part owns the group's one enable word. Nobody has T1.
//!
//! Runtime startup selects/enables XTAL for the group's timers through the
//! watchdog's retained clock/reset word (group one's watchdog is the system
//! deadline's). Adopting these parts performs no hardware writes.
//!
//! SOURCE: ESP_IDF_4D59230D_S31_TIMER0_LL in the register model: the
//! ESP-IDF timer interface takes the group as a parameter, so the T0
//! sequences and fixed configurations are the same for both groups. The
//! TIMG0 stand observations (HW7, HW23) were not repeated on TIMG1.

use super::timg0_alarm::{
    InterruptRegisters, InvalidDelay, MAX_DELAY_MICROS, MICROSECOND, Observation, Program,
    acknowledge, arm_after, disarm,
};
use oer_ip_espressif_timg_block::registers::{InterruptEvents, Outputs, int_ena_timers::T0IntEna};
use oer_portable_machine_mmio::{At, Fence, InterruptSource, Placement};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_pac::{instances, ownership::TimerGroup1Peripherals};

/// Where timer group one lies.
pub type TimerPlacement = At<instances::Timg1>;

/// Independent owners: the program part moves with whoever arms the alarm;
/// only the interrupt part is permanently bound to the handler.
pub struct Timg1AlarmParts {
    pub program: Timg1AlarmProgram,
    pub interrupt: Timg1AlarmInterrupt,
}

impl Timg1AlarmParts {
    /// Adopt the root's parts without enabling, arming or acknowledging the timer.
    pub(crate) const fn new(parts: TimerGroup1Peripherals) -> Self {
        Self {
            program: Timg1AlarmProgram(Program {
                timer: parts.timg1_timer0,
                enable: parts.timg1_interrupt_enable,
            }),
            interrupt: Timg1AlarmInterrupt(parts.timg1_interrupt_events),
        }
    }
}

/// T0 configuration, alarm, load and the whole interrupt-enable word.
/// This affine owner can move to the handler; it cannot acknowledge.
#[must_use = "dropping the program part permanently loses its register authority"]
pub struct Timg1AlarmProgram<P: Placement = TimerPlacement>(Program<P>);

/// The group's RAW, ST and CLR words, of which it strobes T0's CLR alone.
/// This affine owner stays in the handler for the image's lifetime; it cannot
/// program or enable.
#[must_use = "the interrupt table retains this owner for the image's lifetime"]
pub struct Timg1AlarmInterrupt<P: Placement = TimerPlacement>(InterruptEvents<P>);

impl InterruptSource for Timg1AlarmInterrupt {
    // SOURCE: generated TIMERGRP1_T0/source28 and ESP-IDF 4d80c1b2
    // interrupt facts in the register model.
    const SOURCE: oer_portable_machine_mmio::SourceNumber = <instances::Timg1 as Outputs>::T0;
}

impl Timg1AlarmProgram {
    /// Replace the old target with a positive interval counted from a fresh
    /// zero: stop and mask, load zero and the target, start, then unmask.
    /// Does not acknowledge pending: the handler's interrupt part does that.
    ///
    /// # Errors
    /// [`InvalidDelay`] before any mutation, preserving the previous alarm.
    pub fn arm_after(&mut self, delay: Duration) -> Result<(), InvalidDelay> {
        arm_after(&mut self.0, delay)
    }

    /// Move the alarm of the counter [`arm_after`](Self::arm_after) started
    /// to `target` microseconds from that zero and enable it again, without
    /// stopping, reloading or resetting the divider: a periodic schedule
    /// keeps its phase whatever the handler's latency. A target the counter
    /// already passed fires at once.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_TIMER0_LL (`timer_ll_set_alarm_value`,
    /// `timer_ll_enable_alarm` on a counting timer); HW7_S31_TIMG0_20261026
    /// observed a past target firing on TIMG0, not repeated on TIMG1.
    ///
    /// # Errors
    /// [`InvalidDelay`] for a target past the counter's range, before any
    /// write.
    pub fn alarm_at(&mut self, target: Duration) -> Result<(), InvalidDelay> {
        alarm_at(self, target)
    }
}

impl<P: Placement> Timg1AlarmProgram<P> {
    /// Stop and mask T0 without acknowledging RAW.
    pub fn disarm(&mut self) {
        disarm(&mut self.0);
    }

    /// Whether T0's peripheral delivery lane is enabled.
    pub fn enabled(&self) -> bool {
        matches!(
            self.0.enable.read_int_ena_timers().t0_int_ena(),
            T0IntEna::Enabled
        )
    }
}

impl<P: Placement> Timg1AlarmInterrupt<P> {
    /// Observe RAW, then ST, and acknowledge a sampled pending T0 through CLR.
    /// Neither ENA nor counter/alarm programming changes; this never rearms.
    /// A spurious entry with RAW zero issues no clear.
    pub fn acknowledge(&mut self) -> Observation {
        acknowledge(&mut self.0)
    }

    /// Read T0 RAW/ST, including pending hidden by masking.
    pub fn observe(&self) -> Observation {
        InterruptRegisters::observe(&self.0)
    }
}

fn alarm_at<P: Placement>(
    program: &mut Timg1AlarmProgram<P>,
    target: Duration,
) -> Result<(), InvalidDelay> {
    let micros = target.as_micros();
    if micros > MAX_DELAY_MICROS {
        return Err(InvalidDelay { requested: target });
    }
    program.set_alarm(micros);
    program.0.timer.enable_alarm(MICROSECOND);
    program.0.timer.order(Fence::All);
    Ok(())
}

impl<P: Placement> Timg1AlarmProgram<P> {
    /// The alarm words, the vendor's stores; the caller proved `micros`
    /// fits them.
    fn set_alarm(&mut self, micros: u64) {
        self.0.timer.modify_t0alarmlo(|w| {
            w.set_t_alarm_lo_window(micros);
        });
        self.0.timer.modify_t0alarmhi(|w| {
            w.set_t_alarm_hi_window(micros);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_ip_espressif_timg_block::registers::{InterruptEnable, Timer0, t0config};

    const WORDS: usize = instances::timg1::SIZE / 4;

    /// T0's program over `words`, the group's enable word over `enables`.
    fn program<'w>(
        words: &'w mut [u32],
        enables: &'w mut [u32],
    ) -> Timg1AlarmProgram<oer_portable_machine_mmio::Host<'w>> {
        Timg1AlarmProgram(Program {
            timer: Timer0::host(words).expect("host memory holds the block"),
            enable: InterruptEnable::host(enables).expect("host memory holds the block"),
        })
    }

    #[test]
    fn a_running_alarm_moves_its_target_and_reenables_it_without_a_reload() {
        let mut words = [0; WORDS];
        let mut enables = [0; WORDS];
        let mut timer = program(&mut words, &mut enables);
        timer.0.timer.arm(MICROSECOND);
        timer.0.timer.modify_t0loadlo(|w| {
            w.set_t_load_lo(7);
        });
        alarm_at(&mut timer, Duration::from_micros(0x1_2345_6789)).expect("the target fits");
        assert_eq!(timer.0.timer.read_t0alarmlo().t_alarm_lo(), 0x2345_6789);
        assert_eq!(timer.0.timer.read_t0alarmhi().t_alarm_hi().get(), 1);
        let config = timer.0.timer.read_t0config();
        assert_eq!(config.t_en(), t0config::TEn::Enabled);
        assert_eq!(config.t_increase(), t0config::TIncrease::Increment);
        assert_eq!(config.t_alarm_en(), t0config::TAlarmEn::Enabled);
        assert_eq!(config.t_autoreload(), t0config::TAutoreload::Disabled);
        assert_eq!(config.t_divider(), 40, "the divider stays");
        assert_eq!(
            timer.0.timer.read_t0loadlo().t_load_lo(),
            7,
            "no reload value is written"
        );
    }

    #[test]
    fn a_target_past_the_counter_s_range_writes_nothing() {
        let mut words = [0; WORDS];
        let before = words;
        let mut enables = [0; WORDS];
        let mut timer = program(&mut words, &mut enables);
        let target = Duration::from_micros(MAX_DELAY_MICROS + 1);
        assert_eq!(
            alarm_at(&mut timer, target),
            Err(InvalidDelay { requested: target })
        );
        drop(timer);
        assert_eq!(words, before);
    }
}
