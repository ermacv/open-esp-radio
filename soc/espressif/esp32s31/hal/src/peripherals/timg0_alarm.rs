//! TIMG0 T0 as a one-shot alarm: a device that is off, and the same on
//! ([`AlarmOn`]), with the interrupt's part apart, which the handler holds.
//!
//! **On**, the group's enable word has T0's lane alone, one constant written
//! once; the alarm is armed and disarmed by the timer's own words. The end
//! masks, stops and clears. The enable lets nobody in by itself: the way to the
//! hart is the handler's line, which who switches the alarm on opens after it
//! and closes before its end.
//!
//! Runtime startup selects/enables XTAL through the watchdog's retained
//! clock/reset word. Adopting these parts performs no hardware writes.

use oer_ip_espressif_timg_block::{
    Divider,
    registers::{InterruptEnable, InterruptEvents, Outputs, Timer0, t0alarmhi, t0alarmlo},
};
use oer_portable_machine_mmio::{At, Fence, InterruptSource, Placement};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{instances, ownership::TimerGroup0Peripherals};

#[cfg(test)]
mod tests;

/// Where timer group zero lies.
pub type TimerPlacement = At<instances::Timg0>;

/// The divider of every alarm's clock: one count a microsecond of the
/// crystal, the clock their groups' words select.
pub(super) const MICROSECOND: Divider =
    match Divider::new(crate::system::boot::XTAL.get() / 1_000_000) {
        Some(divider) => divider,
        None => panic!("the crystal's cycles in a microsecond are a divider"),
    };

/// Largest relative delay at the configured one tick per microsecond.
/// Geometry comes from the generated alarm fields.
pub const MAX_DELAY_MICROS: u64 = ((t0alarmhi::T_ALARM_HI_MAX as u64)
    << t0alarmlo::T_ALARM_LO_WIDTH)
    | t0alarmlo::T_ALARM_LO_MAX as u64;

/// A delay T0's alarm holds: from one microsecond to [`MAX_DELAY_MICROS`].
/// Its constructor clamps into that range, so an arm with it cannot refuse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AlarmDelay {
    micros: u64,
}

impl AlarmDelay {
    /// `delay` clamped into the alarm's range: a zero delay is one
    /// microsecond, a delay past the longest the alarm holds is the longest.
    /// A wait asked past it is asked again when the alarm comes.
    pub const fn clamped(delay: Duration) -> Self {
        let micros = delay.as_micros();
        let micros = if micros == 0 {
            1
        } else if micros > MAX_DELAY_MICROS {
            MAX_DELAY_MICROS
        } else {
            micros
        };
        Self { micros }
    }

    /// The delay in microseconds.
    pub const fn micros(self) -> u64 {
        self.micros
    }
}

/// T0 RAW followed by ST, not an atomic snapshot or authority for another lane.
#[must_use = "retain the pending observation acknowledged by this operation"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub pending: bool,
    pub asserted: bool,
}

/// The alarm, off, and its interrupt's part, which is bound to the handler.
pub struct Timg0AlarmParts {
    pub program: Timg0AlarmProgram,
    pub interrupt: Timg0AlarmInterrupt,
}

impl Timg0AlarmParts {
    /// Adopt the root's parts without enabling, arming or acknowledging T0.
    pub(crate) const fn new(parts: TimerGroup0Peripherals) -> Self {
        Self {
            program: Timg0AlarmProgram(Program {
                timer: parts.timg0_timer0,
                enable: parts.timg0_interrupt_enable,
                events: parts.timg0_interrupt_events,
            }),
            interrupt: Timg0AlarmInterrupt(parts.timg0_interrupt_events),
        }
    }
}

/// A group's T0 with the group's whole interrupt-enable word, and its events, of which it
/// strobes T0's clear alone.
pub(super) struct Program<P: Placement> {
    pub(super) timer: Timer0<P>,
    pub(super) enable: InterruptEnable<P>,
    pub(super) events: InterruptEvents<P>,
}

/// TIMG0 T0, off: its configuration, alarm and load words and the group's
/// whole interrupt-enable word.
#[must_use = "dropping the program part permanently loses its register authority"]
pub struct Timg0AlarmProgram<P: Placement = TimerPlacement>(Program<P>);

impl<P: Placement> Timg0AlarmProgram<P> {
    /// Switch the alarm on for as long as the guard lives, disarmed.
    pub fn on(&mut self) -> AlarmOn<'_, P> {
        AlarmOn::of(&mut self.0)
    }
}

/// A timer group's T0, on: its lane is enabled and it is armed at will. Its end
/// switches it off. Its handler's line is opened after it was made and closed
/// before its end.
#[must_use = "the alarm is on for as long as its guard lives"]
pub struct AlarmOn<'d, P: Placement>(&'d mut Program<P>);

impl<'d, P: Placement> AlarmOn<'d, P> {
    pub(super) fn of(program: &'d mut Program<P>) -> Self {
        begin(program);
        Self(program)
    }

    /// Replace the old target with an interval counted from a fresh zero: stop,
    /// load zero and the target, start. An alarm that came before stays for the
    /// handler: nothing is acknowledged. The delay is in the alarm's range by its
    /// type, so the arm refuses nothing.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// components/esp_hal_timg/esp32s31/include/hal/timer_ll.h:293-321
    /// (reload value and software reload), :236-239 (counter enable), :279-283
    /// (alarm value). SOURCE: HW23_S31_TIMG0_RELOAD_20261027 confirms the
    /// stop/load-zero/strobe/start sequence on S31 at XTAL/divider40 for
    /// 10/100/1000 us and with old pending retained across rearm. A separate
    /// acknowledgement is still required; arm does not consume old pending.
    /// HW7_S31_TIMG0_20261026 qualifies one-shot expiry and RAW retention,
    /// not clear/arrival collisions or an IRQ latency bound.
    pub fn arm_after(&mut self, delay: AlarmDelay) {
        arm(self.0, delay);
    }

    /// Move the alarm of the counter [`arm_after`](Self::arm_after) started
    /// to `target` from that zero and enable it again, without
    /// stopping, reloading or resetting the divider: a periodic schedule
    /// keeps its phase whatever the handler's latency. A target the counter
    /// already passed fires at once.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_TIMER0_LL (`timer_ll_set_alarm_value`,
    /// `timer_ll_enable_alarm` on a counting timer); HW7_S31_TIMG0_20261026
    /// observed a past target firing on TIMG0.
    pub fn alarm_at(&mut self, target: AlarmDelay) {
        self.0.set_alarm(target);
        self.0.timer.enable_alarm(MICROSECOND);
        self.0.timer.order(Fence::All);
    }

    /// Stop T0. An alarm that came before the stop stays, and enters the handler.
    /// SOURCE: HW7_S31_TIMG0_20261026, stop phase.
    pub fn disarm(&mut self) {
        self.0.stop();
    }

    /// Clear T0's event, as its handler's part does.
    pub fn acknowledge(&mut self) {
        self.0.clear_timer0();
    }
}

impl<P: Placement> Drop for AlarmOn<'_, P> {
    fn drop(&mut self) {
        end(self.0);
    }
}

/// The group's RAW, ST and CLR words, of which it strobes T0's CLR alone.
/// This affine owner stays in the handler for the image's lifetime; it cannot
/// program or enable, nor clear another timer's:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::Timg0AlarmInterrupt;
/// fn clear(interrupt: &mut Timg0AlarmInterrupt) {
///     interrupt.trigger_int_clr_timers_t1_int_clr();
/// }
/// ```
#[must_use = "the interrupt table retains this owner for the image's lifetime"]
pub struct Timg0AlarmInterrupt<P: Placement = TimerPlacement>(InterruptEvents<P>);

impl InterruptSource for Timg0AlarmInterrupt {
    // SOURCE: generated TIMERGRP0_T0/source25, ESP-IDF 4d80c1b2 interrupt
    // facts and HW7_S31_TIMG0_20261026 in the register model.
    const SOURCE: oer_portable_machine_mmio::SourceNumber = <instances::Timg0 as Outputs>::T0;
}

impl<P: Placement> Timg0AlarmInterrupt<P> {
    /// Observe RAW, then ST, and acknowledge a sampled pending T0 through CLR.
    /// Neither ENA nor counter/alarm programming changes. Expiry self-clears
    /// alarm enable; this operation never rearms. A spurious entry with RAW zero
    /// issues no clear. Masking does not hide RAW from this owner.
    /// SOURCE: HW7_S31_TIMG0_20261026, repeated pending and CLR at ENA=0/1.
    pub fn acknowledge(&mut self) -> Observation {
        acknowledge(&mut self.0)
    }

    /// Read T0 RAW/ST, including pending hidden by masking.
    pub fn observe(&self) -> Observation {
        InterruptRegisters::observe(&self.0)
    }
}

// Separate private contracts preserve the production ownership split in the
// virtual hardware model. Neither backend nor PAC access escapes into protocols.
// TIMG1 T0 (`timg1_alarm`) runs the same operations on its own group's words:
// the unit's division is one type for both. Each orders what it stored.
pub(super) trait ProgramRegisters {
    fn stop(&mut self);
    fn enable(&mut self);
    fn mask(&mut self);
    fn load_interval(&mut self, delay: AlarmDelay);
    /// Start the counter with its alarm on.
    fn start(&mut self);
    /// Strobe the clear.
    fn discard(&mut self);
}

pub(super) trait InterruptRegisters {
    fn observe(&self) -> Observation;
    /// Strobe the clear, then order the store.
    fn clear_timer0(&mut self);
}

/// The one set-up: a timer that stands, no event of an earlier use, then its lane.
pub(super) fn begin(registers: &mut impl ProgramRegisters) {
    registers.stop();
    registers.discard();
    registers.enable();
}

/// The take-down. The handler's line is closed by then.
pub(super) fn end(registers: &mut impl ProgramRegisters) {
    registers.mask();
    registers.stop();
    registers.discard();
}

/// Arm for `delay`, in the alarm's range by its type.
pub(super) fn arm(registers: &mut impl ProgramRegisters, delay: AlarmDelay) {
    registers.stop();
    registers.load_interval(delay);
    registers.start();
}

pub(super) fn acknowledge(registers: &mut impl InterruptRegisters) -> Observation {
    let observation = registers.observe();
    if observation.pending {
        registers.clear_timer0();
    }
    observation
}

impl<P: Placement> Program<P> {
    /// The alarm words, the vendor's stores; the type of `target` proves that it fits them.
    fn set_alarm(&mut self, target: AlarmDelay) {
        self.timer.modify_t0alarmlo(|w| {
            w.set_t_alarm_lo_window(target.micros);
        });
        self.timer.modify_t0alarmhi(|w| {
            w.set_t_alarm_hi_window(target.micros);
        });
    }

    fn clear_timer0(&mut self) {
        InterruptRegisters::clear_timer0(&mut self.events);
    }
}

impl<P: Placement> ProgramRegisters for Program<P> {
    fn stop(&mut self) {
        self.timer.stop(MICROSECOND);
        self.timer.order(Fence::All);
    }

    fn enable(&mut self) {
        self.enable.enable_timer0();
        self.enable.order(Fence::All);
    }

    fn mask(&mut self) {
        self.enable.mask();
        self.enable.order(Fence::All);
    }

    fn load_interval(&mut self, delay: AlarmDelay) {
        self.set_alarm(delay);
        self.timer.modify_t0loadlo(|w| {
            w.set_t_load_lo(0);
        });
        self.timer.modify_t0loadhi(|w| {
            w.set_t_load_hi(U32::constant::<0>());
        });
        // SOURCE: ESP-IDF 4d80c1b2 components/esp_hal_timg/esp32s31/include/
        // hal/timer_ll.h:293-321 (set_reload_value / trigger_soft_reload).
        // SOURCE: HW23_S31_TIMG0_RELOAD_20261027 observes both counter halves
        // reload to zero and 10/100/1000-us expiry after this sequence on S31.
        self.timer.trigger_t0load_t_load(1);
    }

    fn start(&mut self) {
        self.timer.arm(MICROSECOND);
        self.timer.order(Fence::All);
    }

    fn discard(&mut self) {
        self.clear_timer0();
    }
}

impl<P: Placement> InterruptRegisters for InterruptEvents<P> {
    fn observe(&self) -> Observation {
        Observation {
            pending: self.read_int_raw_timers().t0_int_raw(),
            asserted: self.read_int_st_timers().t0_int_st(),
        }
    }

    fn clear_timer0(&mut self) {
        self.trigger_int_clr_timers_t0_int_clr();
        self.order(Fence::All);
    }
}
