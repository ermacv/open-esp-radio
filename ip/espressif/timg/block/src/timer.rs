//! A timer's states: what its configuration word holds in each. The word is
//! stored whole (its facts say why), so a state gives every field a value;
//! what the caller chooses, the divider of the timer's clock, is its
//! [`Divider`].
//!
//! In each state the timer counts up and does not reload at its alarm: an
//! alarm is one shot. The hardware clears the alarm's enable when it comes.
//!
//! SOURCE: the unit's `ESP_IDF_4D59230D_S31_TIMER0_LL` (the field
//! configurations the vendor's timer interface composes),
//! `ESP_IDF_4D80C1B2_S31_TIMER1_LL` (one layout for both timers) and
//! `HW23_S31_TIMG0_RELOAD_20261027`.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U16;
use oer_portable_values_counter::Hertz;

use crate::registers::{
    InterruptEnable, Timer0, Timer1, int_ena_timers::T0IntEna, t0config, t1config,
};

#[cfg(test)]
mod tests;

/// How many cycles of the timer's clock one count takes: 2 to 65536.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_timg/esp32s31/include/hal/timer_ll.h:189-199`
/// (`timer_ll_set_clock_prescale`): zero and one are not valid, and 65536
/// is stored as zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Divider {
    field: u16,
}

impl Divider {
    /// The divider by `cycles`, none outside 2 to 65536.
    pub const fn new(cycles: u32) -> Option<Self> {
        match cycles {
            // 65536 loses its one bit above the field: the zero it is
            // stored as.
            2..=65536 => Some(Self {
                field: U16::<16>::field_u32::<0>(cycles).get(),
            }),
            _ => None,
        }
    }
}

/// A divider that makes one count of a timer a microsecond.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Microseconds(Divider);

impl Microseconds {
    /// Of a timer that `clock` drives; none where a microsecond is no whole number of its cycles, or
    /// no divider.
    pub const fn of(clock: Hertz) -> Option<Self> {
        const MEGAHERTZ: u32 = 1_000_000;
        if !clock.get().is_multiple_of(MEGAHERTZ) {
            return None;
        }
        match Divider::new(clock.get() / MEGAHERTZ) {
            Some(divider) => Some(Self(divider)),
            None => None,
        }
    }

    pub(crate) const fn divider(self) -> Divider {
        self.0
    }
}

/// The states of one timer over its division.
macro_rules! states {
    ($timer:ident, $config:ident, $store:ident) => {
        impl<P: Placement> $timer<P> {
            /// Stopped: the counter holds its value, the alarm is off and
            /// the divider starts its count again.
            pub fn stop(&mut self, divider: Divider) {
                self.$store($config::Whole {
                    t_alarm_en: $config::TAlarmEn::Disabled,
                    t_divcnt_rst: $config::TDivcntRst::Reset,
                    t_divider: divider.field,
                    t_autoreload: $config::TAutoreload::Disabled,
                    t_increase: $config::TIncrease::Increment,
                    t_en: $config::TEn::Disabled,
                });
            }

            /// Armed: the counter counts from the value it holds, the alarm
            /// is on and the divider starts its count again, so the first
            /// count is a whole one.
            pub fn arm(&mut self, divider: Divider) {
                self.$store($config::Whole {
                    t_alarm_en: $config::TAlarmEn::Enabled,
                    t_divcnt_rst: $config::TDivcntRst::Reset,
                    t_divider: divider.field,
                    t_autoreload: $config::TAutoreload::Disabled,
                    t_increase: $config::TIncrease::Increment,
                    t_en: $config::TEn::Enabled,
                });
            }

            /// Running: the alarm on again on a counter that counts, with
            /// the divider's count kept, so the counter keeps its phase.
            /// `divider` is the one the counter was armed with.
            pub fn enable_alarm(&mut self, divider: Divider) {
                self.$store($config::Whole {
                    t_alarm_en: $config::TAlarmEn::Enabled,
                    t_divcnt_rst: $config::TDivcntRst::NoEffect,
                    t_divider: divider.field,
                    t_autoreload: $config::TAutoreload::Disabled,
                    t_increase: $config::TIncrease::Increment,
                    t_en: $config::TEn::Enabled,
                });
            }
        }
    };
}

states!(Timer0, t0config, store_t0config);
states!(Timer1, t1config, store_t1config);

/// The group's enable word has two values: one lane's while its owner is on, and none. Every
/// lane gets its value each time, whatever an earlier stage left there. It lets nobody in by
/// itself: the way to the hart is the handler's line.
impl<P: Placement> InterruptEnable<P> {
    /// Timer 0's alarm and no other.
    pub fn enable_timer0(&mut self) {
        self.modify_int_ena_timers(|w| {
            w.set_t0_int_ena(T0IntEna::Enabled)
                .clear_t1_int_ena()
                .clear_wdt_int_ena();
        });
    }

    /// None: the word as a reset leaves it.
    pub fn mask(&mut self) {
        self.modify_int_ena_timers(|w| {
            w.set_t0_int_ena(T0IntEna::Disabled)
                .clear_t1_int_ena()
                .clear_wdt_int_ena();
        });
    }
}
