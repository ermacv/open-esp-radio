//! What the chip says of its two timer groups' alarms: their instances, and the
//! crystal that drives each group's timer 0. The alarm is the timer group's own
//! (`oer_ip_espressif_timg_block::Alarm`).
//!
//! A group is shut behind the runtime's start, which stops its watchdog
//! (`oer-soc-espressif-esp32s31-drivers-watchdog`). Who takes its alarm opens it ([`ShutAlarm0::take`]) and
//! shuts it with the alarm's two parts ([`Alarm0On::shut`]); an image that takes none leaves it shut. T0 of
//! group zero is a level task's timer, that of group one the profiler's. Nobody has a T1.

use oer_ip_espressif_timg_block::Microseconds;
use oer_ip_espressif_timg_block::registers::{InterruptEnable, InterruptEvents, Timer0, clocks};
pub use oer_ip_espressif_timg_block::{Alarm, AlarmInterrupt, AlarmOn, AlarmParts, Target};
use oer_portable_machine_mmio::{At, Placement, Shut};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    TimerGroup0Clock, TimerGroup0Lent, TimerGroup0Running, TimerGroup1Clock, TimerGroup1Running,
};
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{TimerGroup0Peripherals, TimerGroup1Peripherals},
};

use oer_soc_espressif_esp32s31_pac::clock_sources::XTAL;

/// Where timer group zero lies.
pub type Group0 = At<instances::Timg0>;
/// Where timer group one lies.
pub type Group1 = At<instances::Timg1>;

const MICROSECONDS: Microseconds = match Microseconds::of(XTAL) {
    Some(microseconds) => microseconds,
    None => panic!("the crystal has a whole number of cycles in a microsecond"),
};

/// A group's alarm with the group shut, and `C`, the group's clock word, which its taker opens it by.
#[must_use = "dropping the alarm permanently loses its register authority"]
pub struct ShutAlarm<P: Placement, C> {
    timer: Shut<Timer0<P>, clocks::Bus>,
    enable: Shut<InterruptEnable<P>, clocks::Bus>,
    events: InterruptEvents<P>,
    clock: C,
}

/// Group zero's alarm, its group shut.
pub type ShutAlarm0 = ShutAlarm<Group0, TimerGroup0Clock>;
/// Group one's.
pub type ShutAlarm1 = ShutAlarm<Group1, TimerGroup1Clock>;

impl<P: Placement> ShutAlarm<P, ()> {
    /// Beside the group's clock word, which the runtime's start gives back once it has stopped the watchdog.
    pub(crate) fn beside<C>(self, clock: C) -> ShutAlarm<P, C> {
        let Self {
            timer,
            enable,
            events,
            clock: (),
        } = self;
        ShutAlarm {
            timer,
            enable,
            events,
            clock,
        }
    }
}

impl ShutAlarm0 {
    /// Group zero open for as long as the guard lives, for another of its devices: its alarm stays off.
    pub fn open(&mut self) -> TimerGroup0Lent<'_> {
        self.clock.open()
    }
}

macro_rules! taken {
    ($shut:ident, $on:ident, $running:ident, $group:ident, $which:literal) => {
        #[doc = concat!("Timer group ", $which, ", open for its alarm.")]
        #[must_use = "it shuts the group again"]
        pub struct $on($running);

        impl $shut {
            /// Open the group, its timer from the crystal, and have the alarm: its parts lie in the
            /// interrupt table and with a level's task from here on.
            pub fn take(self) -> (AlarmParts<$group>, $on) {
                let running = self.clock.run_timer();
                let parts = AlarmParts::new(
                    self.timer.by_states(&running),
                    self.enable.by_states(&running),
                    self.events,
                    MICROSECONDS,
                );
                (parts, $on(running))
            }
        }

        impl $on {
            /// Shut the group. Its alarm is off by then, since both parts of it are here.
            pub fn shut(self, parts: AlarmParts<$group>) -> $shut {
                let (timer, enable, events) = parts.into_words();
                ShutAlarm {
                    timer: Shut::new(timer),
                    enable: Shut::new(enable),
                    events,
                    clock: self.0.shut(),
                }
            }
        }
    };
}

taken!(ShutAlarm0, Alarm0On, TimerGroup0Running, Group0, "zero");
taken!(ShutAlarm1, Alarm1On, TimerGroup1Running, Group1, "one");

/// Group zero's alarm. This performs no MMIO.
pub(crate) const fn alarm0(parts: TimerGroup0Peripherals) -> ShutAlarm<Group0, ()> {
    ShutAlarm {
        timer: parts.timg0_timer0,
        enable: parts.timg0_interrupt_enable,
        events: parts.timg0_interrupt_events,
        clock: (),
    }
}

/// Group one's alarm. This performs no MMIO.
pub(crate) const fn alarm1(parts: TimerGroup1Peripherals) -> ShutAlarm<Group1, ()> {
    ShutAlarm {
        timer: parts.timg1_timer0,
        enable: parts.timg1_interrupt_enable,
        events: parts.timg1_interrupt_events,
        clock: (),
    }
}
