//! TIMG0 T0's relative one-shot alarm with disjoint program and IRQ owners.
//! No state or lock is shared between them.
//!
//! Runtime startup selects/enables XTAL through the watchdog's retained
//! clock/reset word. Adopting these parts performs no hardware writes. The
//! level task's alarm (`oer-soc-espressif-esp32s31-composition`'s
//! `level_alarm`) programs it, and the image binds its IRQ owner as a
//! `Hardware` entry above the task it pends.

use oer_ip_espressif_timg_block::{
    Divider,
    registers::{
        InterruptEnable, InterruptEvents, Outputs, Timer0, int_ena_timers::T0IntEna, t0alarmhi,
        t0alarmlo,
    },
};
use oer_portable_machine_mmio::{At, Fence, InterruptSource, Placement};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{instances, ownership::TimerGroup0Peripherals};
use oer_soc_espressif_family_interrupt_table::EventAuthority;

#[cfg(test)]
mod tests;

/// Where timer group zero lies.
pub type TimerPlacement = At<instances::Timg0>;

/// The divider of every alarm's clock: one count a microsecond of the
/// crystal, the clock their groups' words select.
pub(super) const MICROSECOND: Divider = match Divider::new(crate::system::boot::XTAL_HZ / 1_000_000)
{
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

/// The requested interval is zero or cannot fit the hardware counter. No write occurred.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidDelay {
    pub requested: Duration,
}

/// T0 RAW followed by ST, not an atomic snapshot or authority for another lane.
#[must_use = "retain the pending observation acknowledged by this operation"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub pending: bool,
    pub asserted: bool,
}

/// Independent owners: the program part travels in the actor's transaction
/// bundle; only the interrupt part is permanently bound to the handler.
pub struct Timg0AlarmParts {
    pub program: Timg0AlarmProgram,
    pub interrupt: Timg0AlarmInterrupt,
}

impl Timg0AlarmParts {
    /// Adopt the root's parts without enabling, arming or acknowledging T0.
    pub(crate) fn new(parts: TimerGroup0Peripherals) -> Self {
        Self {
            program: Timg0AlarmProgram(Program {
                timer: parts.timg0_timer0,
                enable: parts.timg0_interrupt_enable,
            }),
            interrupt: Timg0AlarmInterrupt(parts.timg0_interrupt_events),
        }
    }
}

/// A group's T0 with the group's whole interrupt-enable word.
pub(super) struct Program<P: Placement> {
    pub(super) timer: Timer0<P>,
    pub(super) enable: InterruptEnable<P>,
}

/// T0 configuration, alarm, load and the whole interrupt-enable word.
/// This affine owner moves between actor and handler; it cannot acknowledge.
#[must_use = "dropping the program part permanently loses its register authority"]
pub struct Timg0AlarmProgram<P: Placement = TimerPlacement>(Program<P>);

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

impl Timg0AlarmProgram {
    /// Replace the old target with a positive interval counted from a fresh zero.
    /// Stops and masks, loads zero and the target, starts, then unmasks.
    /// Does not acknowledge pending: the handler uses its interrupt part for that.
    /// The actor can arm before depositing the bundle; the handler can rearm
    /// after acknowledging its event, without lending its permanent IRQ owner.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// components/esp_hal_timg/esp32s31/include/hal/timer_ll.h:293-321
    /// (reload value and software reload), :236-239 (counter enable), :279-283
    /// (alarm value). SOURCE: HW23_S31_TIMG0_RELOAD_20261027 confirms the
    /// stop/load-zero/strobe/start sequence on S31 at XTAL/divider40 for
    /// 10/100/1000 us and with old pending retained across rearm. A separate
    /// acknowledgement is still required; arm does not consume old pending.
    /// HW7_S31_TIMG0_20261026 qualifies one-shot expiry, masked RAW retention
    /// and ENA redelivery, not clear/arrival collisions or an IRQ latency bound.
    ///
    /// The delay is in the alarm's range by its type, so the arm refuses
    /// nothing.
    pub fn arm_after(
        &mut self,
        delay: AlarmDelay,
        _authority: &impl EventAuthority<Timg0AlarmInterrupt>,
    ) {
        arm(&mut self.0, delay);
    }
}

impl<P: Placement> Timg0AlarmProgram<P> {
    /// Stop and mask T0 without acknowledging RAW. Pending remains available
    /// to the handler's interrupt part even though ST becomes zero.
    /// SOURCE: HW7_S31_TIMG0_20261026, stop/mask/CLR phases.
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
// the unit's division is one type for both.
pub(super) trait ProgramRegisters {
    fn stop(&mut self);
    /// Set the lane, then order the store.
    fn enable(&mut self, lane: T0IntEna);
    fn load_interval(&mut self, micros: u64);
    /// Start the counter with its alarm on, then order the stores.
    fn start(&mut self);
}

pub(super) trait InterruptRegisters {
    fn observe(&self) -> Observation;
    /// Strobe the clear, then order the store.
    fn clear_timer0(&mut self);
}

pub(super) fn arm_after(
    registers: &mut impl ProgramRegisters,
    delay: Duration,
) -> Result<(), InvalidDelay> {
    let micros = delay.as_micros();
    if micros == 0 || micros > MAX_DELAY_MICROS {
        return Err(InvalidDelay { requested: delay });
    }
    arm(registers, AlarmDelay { micros });
    Ok(())
}

/// Arm for `delay`, in the alarm's range by its type.
pub(super) fn arm(registers: &mut impl ProgramRegisters, delay: AlarmDelay) {
    disarm(registers);
    registers.load_interval(delay.micros);
    // An expiry under the mask remains in RAW for ENA to deliver (HW7).
    registers.start();
    registers.enable(T0IntEna::Enabled);
}

pub(super) fn disarm(registers: &mut impl ProgramRegisters) {
    registers.stop();
    registers.enable(T0IntEna::Disabled);
}

pub(super) fn acknowledge(registers: &mut impl InterruptRegisters) -> Observation {
    let observation = registers.observe();
    if observation.pending {
        registers.clear_timer0();
    }
    observation
}

impl<P: Placement> ProgramRegisters for Program<P> {
    fn stop(&mut self) {
        self.timer.stop(MICROSECOND);
    }

    fn enable(&mut self, lane: T0IntEna) {
        // Preserve T1, WDT, reserved and unknown lanes. No RAW/CLR authority.
        self.enable.modify_int_ena_timers(|w| {
            w.set_t0_int_ena(lane);
        });
        self.enable.order(Fence::All);
    }

    fn load_interval(&mut self, micros: u64) {
        // The vendor's stores; admission above proves `micros` fits them.
        self.timer.modify_t0alarmlo(|w| {
            w.set_t_alarm_lo_window(micros);
        });
        self.timer.modify_t0alarmhi(|w| {
            w.set_t_alarm_hi_window(micros);
        });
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
