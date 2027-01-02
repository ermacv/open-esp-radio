//! The block over its divisions: the words its start writes once
//! ([`SystemTimer::start`]), each comparator whole ([`Alarm`]: its target, which its one user
//! loads, and the interrupt's part, which its handler holds), and the counter latch every
//! context reads ([`Counter`]).

use oer_ip_espressif_systimer_access_order::{
    AlarmPart, AlarmTarget, Count, CounterLatch, CounterLoad, Forwarded, LatchStuck, Rate, check,
    forward, silence,
};
use oer_portable_machine_mmio::{At, InterruptSource, Placement, SourceNumber};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;

use crate::registers::{self, Outputs};

#[cfg(test)]
mod tests;

/// The block's divisions, as its owner has them.
pub struct Divisions<P: Placement> {
    pub group: registers::Group<P>,
    pub target0: registers::Target0<P>,
    pub target1: registers::Target1<P>,
    pub target2: registers::Target2<P>,
    pub latch: registers::CounterLatch<P>,
    pub events: registers::InterruptEvents<P>,
}

/// The words the comparators share, which [`SystemTimer::start`] writes once: their enables
/// and their modes.
struct Group<P: Placement>(registers::Group<P>);

/// The counter latch of unit zero, which every context reads: a strobe
/// latches the counter, a flag says when the latched words are valid. The counter steps
/// `STEPS` times a microsecond, which its chip says.
pub struct Counter<P: Placement, const STEPS: u64>(registers::CounterLatch<P>);

macro_rules! alarm {
    (
        $(#[$doc:meta])* $target:ident, $words:ident, $high:ident, $low:ident, $load:ident;
        $(#[$irq_doc:meta])* $name:ident, $source:ident, $trigger:ident, $raised:ident
    ) => {
        $(#[$doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $target<P: Placement>(registers::$words<P>);

        /// The three steps of a load, for who measures them apart.
        impl<P: Placement> $target<P> {
            /// The comparator over its division, untouched.
            pub const fn new(words: registers::$words<P>) -> Self {
                Self(words)
            }
            pub fn write_high(&mut self, at: Count) {
                self.0.$high(|target| {
                    target.set_hi_window(at.count());
                });
            }
            pub fn write_low(&mut self, at: Count) {
                self.0.$low(|target| {
                    target.set_lo_window(at.count());
                });
            }
            pub fn strobe(&mut self) {
                self.0.$load();
            }
        }

        impl<P: Placement> AlarmTarget for $target<P> {
            /// The two words, then the load's strobe, the comparator enabled. The vendor
            /// takes its enable off around them, which lies in a word that the comparators
            /// share.
            ///
            /// SOURCE(esp32s31): ESP-IDF 4d80c1b2 `esp_hal_systimer/systimer_hal.c`
            /// (`systimer_hal_set_alarm_target`); HW33_S31_SYSTIMER_LOAD_20261123.
            fn load(&mut self, at: Count) {
                self.write_high(at);
                self.write_low(at);
                self.strobe();
            }
        }

        $(#[$irq_doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $name<P: Placement>(registers::InterruptEvents<P>);

        impl<P: Placement> $name<P> {
            /// Whether its cause stands, enabled or not.
            pub fn raised(&self) -> bool {
                self.0.read_int_raw().$raised()
            }
        }

        impl<I: Outputs> InterruptSource for $name<At<I>> {
            /// Its instance's output of this comparator.
            const SOURCE: SourceNumber = I::$source;
        }

        impl<P: Placement> AlarmPart for $name<P> {
            type Target = $target<P>;

            #[inline(always)]
            fn acknowledge(&mut self) {
                self.0.$trigger();
            }
        }
    };
}

alarm!(
    /// Comparator 0's target.
    Target0, Target0, modify_target0_hi, modify_target0_lo, trigger_comp0_load_load;
    /// Comparator 0's interrupt.
    Interrupt0, TARGET0, trigger_int_clr_target0_int_clr, target0_int_raw
);
alarm!(
    /// Comparator 1's target.
    Target1, Target1, modify_target1_hi, modify_target1_lo, trigger_comp1_load_load;
    /// Comparator 1's interrupt.
    Interrupt1, TARGET1, trigger_int_clr_target1_int_clr, target1_int_raw
);
alarm!(
    /// Comparator 2's target.
    Target2, Target2, modify_target2_hi, modify_target2_lo, trigger_comp2_load_load;
    /// Comparator 2's interrupt.
    Interrupt2, TARGET2, trigger_int_clr_target2_int_clr, target2_int_raw
);

/// A comparator whole: its target, for who waits by it, and its interrupt, for its handler.
#[must_use = "a comparator that nobody has raises nothing"]
pub struct Alarm<I: AlarmPart> {
    pub target: I::Target,
    pub interrupt: I,
}

/// The three of them.
pub struct Alarms<P: Placement> {
    pub alarm0: Alarm<Interrupt0<P>>,
    pub alarm1: Alarm<Interrupt1<P>>,
    pub alarm2: Alarm<Interrupt2<P>>,
}

/// The system timer as the root has it: its counter runs since the bootstrap, and no
/// comparator is set up.
pub struct SystemTimer<P: Placement, const STEPS: u64> {
    /// The latch, which a start's own waits are counted by before the timer is started.
    pub counter: Counter<P, STEPS>,
    group: Group<P>,
    alarms: Alarms<P>,
}

/// The system timer, started: its enables are written, and nobody writes them again.
#[must_use = "a started timer's comparators raise nothing until one is loaded"]
pub struct Started<P: Placement, const STEPS: u64> {
    pub counter: Counter<P, STEPS>,
    pub alarms: Alarms<P>,
    pub enables: Enables<P>,
}

/// What the start wrote for good, the enables of the comparators, and the counter's load beside them: who has this
/// moves the time ([`Enables::forward`]).
#[must_use = "the enables are read by whoever asks whether they stand"]
pub struct Enables<P: Placement>(Group<P>);

impl<P: Placement> Enables<P> {
    /// Whether each comparator compares, by its number.
    pub fn work(&self) -> [bool; 3] {
        use crate::registers::dictionaries::ComparatorWork::Enabled;
        let conf = self.0.0.read_conf();
        [
            conf.target0_work_en(),
            conf.target1_work_en(),
            conf.target2_work_en(),
        ]
        .map(|enable| enable == Enabled)
    }

    /// Whether each comparator raises its source, by its number.
    pub fn interrupts(&self) -> [bool; 3] {
        use crate::registers::dictionaries::ComparatorInterrupt::Enabled;
        let enable = self.0.0.read_int_ena();
        [
            enable.target0_int_ena(),
            enable.target1_int_ena(),
            enable.target2_int_ena(),
        ]
        .map(|enable| enable == Enabled)
    }

    /// The counter of `latch` forward by `span`, for a time in which it stood
    /// ([`forward`](oer_ip_espressif_systimer_access_order::forward)).
    pub fn forward(&mut self, latch: &impl CounterLatch, span: Duration) -> Forwarded {
        forward(latch, &mut self.0, span)
    }
}

impl<P: Placement> CounterLoad for Group<P> {
    /// SOURCE(esp32s31): ESP-IDF b30ad8ba `components/esp_hal_systimer/esp32s31/include/hal/systimer_ll.h`
    /// (`systimer_ll_set_counter_value`, `systimer_ll_apply_counter_value`).
    #[inline(always)]
    fn load(&mut self, at: Count) {
        self.0.modify_unit0_load_hi(|load| {
            load.set_timer_unit0_load_hi_window(at.count());
        });
        self.0.modify_unit0_load_lo(|load| {
            load.set_timer_unit0_load_lo_window(at.count());
        });
        self.0.trigger_unit0_load_timer_unit0_load();
    }
}

impl<P: Placement, const STEPS: u64> SystemTimer<P, STEPS> {
    /// The timer over its divisions, untouched.
    pub fn new(divisions: Divisions<P>) -> Self {
        let Divisions {
            group,
            target0,
            target1,
            target2,
            latch,
            events,
        } = divisions;
        Self {
            counter: Counter(latch),
            group: Group(group),
            alarms: Alarms {
                alarm0: Alarm {
                    target: Target0(target0),
                    interrupt: Interrupt0(events),
                },
                alarm1: Alarm {
                    target: Target1(target1),
                    interrupt: Interrupt1(events),
                },
                alarm2: Alarm {
                    target: Target2(target2),
                    interrupt: Interrupt2(events),
                },
            },
        }
    }

    /// Start the comparators, all three in one-shot mode on unit zero: each with a target
    /// that stands for none, enabled, its stale cause cleared, then its interrupt enabled.
    /// These are the enables' one write. The counter runs already and is not touched.
    ///
    /// # Errors
    /// [`LatchStuck`]: the counter's latch does not settle. Nothing is written.
    pub fn start(self) -> Result<Started<P, STEPS>, LatchStuck> {
        let Self {
            counter,
            mut group,
            mut alarms,
        } = self;
        check(&counter)?;
        group.modes();
        silence(&mut alarms.alarm0.target, &counter);
        silence(&mut alarms.alarm1.target, &counter);
        silence(&mut alarms.alarm2.target, &counter);
        group.work();
        alarms.alarm0.interrupt.acknowledge();
        alarms.alarm1.interrupt.acknowledge();
        alarms.alarm2.interrupt.acknowledge();
        group.interrupts();
        Ok(Started {
            counter,
            alarms,
            enables: Enables(group),
        })
    }
}

impl<P: Placement> Group<P> {
    /// Each comparator raises once, at its target, on unit zero's count.
    fn modes(&mut self) {
        use crate::registers::target_conf::{PeriodMode, TimerUnitSel};
        for index in Index::every() {
            self.0.modify_target_conf(index, |conf| {
                conf.set_period_mode(PeriodMode::Target)
                    .set_timer_unit_sel(TimerUnitSel::Unit0);
            });
        }
    }

    /// Every comparator compares.
    fn work(&mut self) {
        use crate::registers::dictionaries::ComparatorWork::Enabled;
        self.0.modify_conf(|conf| {
            conf.set_target0_work_en(Enabled)
                .set_target1_work_en(Enabled)
                .set_target2_work_en(Enabled);
        });
    }

    /// Every comparator raises its source.
    fn interrupts(&mut self) {
        use crate::registers::dictionaries::ComparatorInterrupt::Enabled;
        self.0.modify_int_ena(|enable| {
            enable
                .set_target0_int_ena(Enabled)
                .set_target1_int_ena(Enabled)
                .set_target2_int_ena(Enabled);
        });
    }
}

impl<P: Placement, const STEPS: u64> Counter<P, STEPS> {
    /// Latch the counter's current value.
    ///
    /// SOURCE(esp32s31): ESP-IDF 4d80c1b2 `systimer_ll.h:120`
    /// (`systimer_ll_counter_snapshot`).
    #[inline(always)]
    pub fn update(&self) {
        self.0.trigger_unit0_op_timer_unit0_update();
    }

    /// Whether the latched words hold the value of the last update.
    ///
    /// SOURCE(esp32s31): ESP-IDF 4d80c1b2 `systimer_ll.h:125`
    /// (`systimer_ll_is_counter_value_valid`).
    #[inline(always)]
    pub fn valid(&self) -> bool {
        self.0.read_unit0_op().timer_unit0_value_valid()
    }

    /// The latched value's high 20 bits.
    #[inline(always)]
    pub fn high(&self) -> u32 {
        self.0.read_unit0_value_hi().timer_unit0_value_hi().get()
    }

    /// The latched value's low 32 bits.
    #[inline(always)]
    pub fn low(&self) -> u32 {
        self.0.read_unit0_value_lo().timer_unit0_value_lo()
    }
}

impl<P: Placement, const STEPS: u64> CounterLatch for Counter<P, STEPS> {
    const RATE: Rate = Rate::constant::<STEPS>();
    #[inline(always)]
    fn update(&self) {
        Self::update(self);
    }
    #[inline(always)]
    fn valid(&self) -> bool {
        Self::valid(self)
    }
    #[inline(always)]
    fn high(&self) -> u32 {
        Self::high(self)
    }
    #[inline(always)]
    fn low(&self) -> u32 {
        Self::low(self)
    }
}
