//! A group's timer 0 as a one-shot alarm: a device that is off ([`Alarm`]), and the same
//! on ([`AlarmOn`]), with the interrupt's part apart ([`AlarmInterrupt`]), which the
//! handler holds.
//!
//! **On**, the group's enable word has T0's lane alone, one constant written
//! once; the alarm is armed and disarmed by the timer's own words. The end
//! masks, stops and clears. The enable lets nobody in by itself: the way to the
//! hart is the handler's line, which who switches the alarm on opens after it
//! and closes before its end.
//!
//! The counter counts microseconds from the zero that a start loads: so the divider
//! says ([`Microseconds`]), which the chip gives for the clock that it drives the timer by.
//! That clock runs by then, and nothing here switches it on.
//!
//! SOURCE: the unit's `ESP_IDF_4D59230D_S31_TIMER0_LL`: the vendor's timer interface takes
//! the group as a parameter, so the sequences are one for every group.

use oer_portable_machine_mmio::{At, Fence, InterruptSource, Placement, SourceNumber};
use oer_portable_time_values::{DomainDuration, DomainInstant, Duration};
use oer_portable_values_bounded::bits::U32;

use crate::{
    registers::{InterruptEnable, InterruptEvents, Outputs, Timer0, t0alarmhi, t0alarmlo},
    timer::Microseconds,
};

#[cfg(test)]
mod tests;

/// The clock of an alarm's counter: its epoch is the zero of its last start.
enum Counted {}

/// The last instant that the alarm words hold. Geometry comes from their generated fields.
const LAST: u64 = ((t0alarmhi::T_ALARM_HI_MAX as u64) << t0alarmlo::T_ALARM_LO_WIDTH)
    | t0alarmlo::T_ALARM_LO_MAX as u64;

/// An instant of the alarm's counter, from the first microsecond behind its start to the
/// last that the alarm words hold. Each making of one clamps into that range, so no
/// operation with it refuses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target(DomainInstant<Counted>);

impl Target {
    /// How long after a start the last target lies.
    pub const LONGEST: Duration = Duration::from_micros(LAST);

    /// `delay` after the start: the first microsecond for none, the last target for a
    /// longer one than the alarm holds. A wait asked past it is asked again when the
    /// alarm comes.
    pub const fn after_start(delay: Duration) -> Self {
        Self::clamped(DomainInstant::from_micros(delay.as_micros()))
    }

    /// `span` later, or the last target.
    #[must_use]
    pub const fn later(self, span: Duration) -> Self {
        match self
            .0
            .checked_add(DomainDuration::from_micros(span.as_micros()))
        {
            Some(at) => Self::clamped(at),
            None => Self(DomainInstant::from_micros(LAST)),
        }
    }

    const fn clamped(at: DomainInstant<Counted>) -> Self {
        Self(match at.as_micros() {
            0 => DomainInstant::from_micros(1),
            LAST.. => DomainInstant::from_micros(LAST),
            _ => at,
        })
    }

    /// The count, as the alarm words take it.
    const fn count(self) -> u64 {
        self.0.as_micros()
    }
}

/// T0's RAW followed by its ST: two reads, no atomic snapshot, and no authority for another lane.
#[must_use = "retain the pending observation acknowledged by this operation"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observation {
    /// No alarm came.
    Quiet,
    /// One came, and its lane was off as ST was read: it raises no line.
    Masked,
    /// One came, and raises its line.
    Raised,
}

impl Observation {
    /// Whether an alarm came.
    pub const fn came(self) -> bool {
        matches!(self, Self::Masked | Self::Raised)
    }
}

/// The alarm, off, and its interrupt's part, which is bound to the handler.
pub struct AlarmParts<P: Placement> {
    pub alarm: Alarm<P>,
    pub interrupt: AlarmInterrupt<P>,
}

impl<P: Placement> AlarmParts<P> {
    /// The two parts over the group's divisions, its timer 0 driven by the clock that
    /// `microseconds` divides. This performs no MMIO.
    pub const fn new(
        timer: Timer0<P>,
        enable: InterruptEnable<P>,
        events: InterruptEvents<P>,
        microseconds: Microseconds,
    ) -> Self {
        Self {
            alarm: Alarm {
                timer,
                enable,
                events,
                microseconds,
            },
            interrupt: AlarmInterrupt(events),
        }
    }

    /// The group's divisions again, of both parts. The alarm is off: what switches it on borrows
    /// it. This performs no MMIO.
    pub fn into_words(self) -> (Timer0<P>, InterruptEnable<P>, InterruptEvents<P>) {
        let Self {
            alarm,
            interrupt: AlarmInterrupt(events),
        } = self;
        (alarm.timer, alarm.enable, events)
    }
}

/// The alarm, off: T0's configuration, alarm and load words, the group's whole
/// interrupt-enable word, and the group's events, of which it strobes T0's clear alone.
///
/// Off, it is not armed:
///
/// ```compile_fail,E0599
/// # use oer_ip_espressif_timg_block::{Alarm, Target};
/// # use oer_portable_machine_mmio::Placement;
/// fn armed<P: Placement>(alarm: &mut Alarm<P>, target: Target) {
///     alarm.start(target);
/// }
/// ```
///
/// and it is on once at a time:
///
/// ```compile_fail,E0499
/// # use oer_ip_espressif_timg_block::Alarm;
/// # use oer_portable_machine_mmio::Placement;
/// fn twice<P: Placement>(alarm: &mut Alarm<P>) {
///     let first = alarm.on();
///     let second = alarm.on();
///     drop((first, second));
/// }
/// ```
#[must_use = "dropping the alarm permanently loses its register authority"]
pub struct Alarm<P: Placement> {
    timer: Timer0<P>,
    enable: InterruptEnable<P>,
    events: InterruptEvents<P>,
    microseconds: Microseconds,
}

impl<P: Placement> Alarm<P> {
    /// Switch the alarm on for as long as the guard lives, disarmed.
    pub fn on(&mut self) -> AlarmOn<'_, P> {
        begin(self);
        AlarmOn(self)
    }
}

/// The alarm, on: its lane is enabled and it is armed at will. Its end
/// switches it off. Its handler's line is opened after it was made and closed
/// before its end.
#[must_use = "the alarm is on for as long as its guard lives"]
pub struct AlarmOn<'d, P: Placement>(&'d mut Alarm<P>);

impl<P: Placement> AlarmOn<'_, P> {
    /// Count from a fresh zero, the alarm at `target`: stop, load zero and the target,
    /// start. An alarm that came before stays for the handler: nothing is acknowledged.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// components/esp_hal_timg/esp32s31/include/hal/timer_ll.h:293-321
    /// (reload value and software reload), :236-239 (counter enable), :279-283
    /// (alarm value). SOURCE: HW23_S31_TIMG0_RELOAD_20261027 confirms the
    /// stop/load-zero/strobe/start sequence on S31 at XTAL/divider40 for
    /// 10/100/1000 us and with old pending retained across rearm. A separate
    /// acknowledgement is still required; a start does not consume old pending.
    /// HW7_S31_TIMG0_20261026 qualifies one-shot expiry and RAW retention,
    /// not clear/arrival collisions or an IRQ latency bound.
    pub fn start(&mut self, target: Target) {
        arm(self.0, target);
    }

    /// Move the alarm of the counter that [`start`](Self::start) started
    /// to `target` and enable it again, without
    /// stopping, reloading or resetting the divider: a periodic schedule
    /// keeps its phase whatever the handler's latency. A target the counter
    /// already passed fires at once.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_TIMER0_LL (`timer_ll_set_alarm_value`,
    /// `timer_ll_enable_alarm` on a counting timer); HW7_S31_TIMG0_20261026
    /// observed a past target firing on TIMG0.
    pub fn move_to(&mut self, target: Target) {
        self.0.set_target(target);
        self.0.timer.enable_alarm(self.0.microseconds.divider());
        self.0.timer.order(Fence::All);
    }

    /// Stop the counter. An alarm that came before the stop stays, and enters the handler.
    /// SOURCE: HW7_S31_TIMG0_20261026, stop phase.
    pub fn disarm(&mut self) {
        self.0.stop();
    }

    /// Clear T0's event, as its handler's part does.
    pub fn acknowledge(&mut self) {
        self.0.discard();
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
/// # use oer_ip_espressif_timg_block::AlarmInterrupt;
/// # use oer_portable_machine_mmio::Placement;
/// fn clear<P: Placement>(interrupt: &mut AlarmInterrupt<P>) {
///     interrupt.trigger_int_clr_timers_t1_int_clr();
/// }
/// ```
///
/// ```compile_fail,E0599
/// # use oer_ip_espressif_timg_block::AlarmInterrupt;
/// # use oer_portable_machine_mmio::Placement;
/// fn switched_on<P: Placement>(interrupt: &mut AlarmInterrupt<P>) {
///     let _on = interrupt.on();
/// }
/// ```
#[must_use = "the interrupt table retains this owner for the image's lifetime"]
pub struct AlarmInterrupt<P: Placement>(InterruptEvents<P>);

impl<I: Outputs> InterruptSource for AlarmInterrupt<At<I>> {
    /// Its instance's output of timer 0.
    const SOURCE: SourceNumber = I::T0;
}

impl<P: Placement> AlarmInterrupt<P> {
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
// Each orders what it stored.
trait ProgramRegisters {
    fn stop(&mut self);
    fn enable(&mut self);
    fn mask(&mut self);
    fn load(&mut self, target: Target);
    /// Start the counter with its alarm on.
    fn start(&mut self);
    /// Strobe the clear.
    fn discard(&mut self);
}

trait InterruptRegisters {
    fn observe(&self) -> Observation;
    /// Strobe the clear, then order the store.
    fn clear_timer0(&mut self);
}

/// The one set-up: a timer that stands, no event of an earlier use, then its lane.
fn begin(registers: &mut impl ProgramRegisters) {
    registers.stop();
    registers.discard();
    registers.enable();
}

/// The take-down. The handler's line is closed by then.
fn end(registers: &mut impl ProgramRegisters) {
    registers.mask();
    registers.stop();
    registers.discard();
}

/// Count from zero, the alarm at `target`.
fn arm(registers: &mut impl ProgramRegisters, target: Target) {
    registers.stop();
    registers.load(target);
    registers.start();
}

fn acknowledge(registers: &mut impl InterruptRegisters) -> Observation {
    let observation = registers.observe();
    if observation.came() {
        registers.clear_timer0();
    }
    observation
}

impl<P: Placement> Alarm<P> {
    /// The alarm words, the vendor's stores; the type of `target` proves that it fits them.
    fn set_target(&mut self, target: Target) {
        self.timer.modify_t0alarmlo(|w| {
            w.set_t_alarm_lo_window(target.count());
        });
        self.timer.modify_t0alarmhi(|w| {
            w.set_t_alarm_hi_window(target.count());
        });
    }
}

impl<P: Placement> ProgramRegisters for Alarm<P> {
    fn stop(&mut self) {
        self.timer.stop(self.microseconds.divider());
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

    fn load(&mut self, target: Target) {
        self.set_target(target);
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
        self.timer.arm(self.microseconds.divider());
        self.timer.order(Fence::All);
    }

    fn discard(&mut self) {
        InterruptRegisters::clear_timer0(&mut self.events);
    }
}

impl<P: Placement> InterruptRegisters for InterruptEvents<P> {
    fn observe(&self) -> Observation {
        let raw = self.read_int_raw_timers().t0_int_raw();
        match (raw, self.read_int_st_timers().t0_int_st()) {
            (true, true) => Observation::Raised,
            (true, false) => Observation::Masked,
            (false, _) => Observation::Quiet,
        }
    }

    fn clear_timer0(&mut self) {
        self.trigger_int_clr_timers_t0_int_clr();
        self.order(Fence::All);
    }
}
