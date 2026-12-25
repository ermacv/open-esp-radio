//! The system timer over the root's parts: the words its start writes once
//! ([`SystemTimer::start`]), each comparator whole ([`Alarm`]: its target, which its one user
//! loads, and the interrupt's part, which its handler holds), and the counter latch every
//! context reads ([`SystimerCounter`]). The register sequences are here; when a target is
//! loaded is the executor's.

use oer_portable_machine_mmio::{At, InterruptSource, Placement};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    Interrupt, hp_sys_clkrst::HpSysClkrstSystimer, instances, ownership::SystemTimerPeripherals,
    systimer,
};
use oer_soc_espressif_family_drivers_system_timer::{
    AlarmPart, AlarmTarget, Count, CounterLatch, LatchStuck, Rate, check, silence,
};

#[cfg(test)]
mod tests;

/// Where the system timer lies.
pub type SystimerPlacement = At<instances::Systimer>;

/// The bootstrap's unstarted timer clock and counter latch.
#[must_use = "the bootstrap must open the timer before checking its latch"]
pub struct BootstrapTimer {
    clock: HpSysClkrstSystimer<At<instances::HpSysClkrst>>,
    counter: SystimerCounter,
}

impl BootstrapTimer {
    pub(crate) fn new(
        clock: HpSysClkrstSystimer<At<instances::HpSysClkrst>>,
        counter: SystimerCounter,
    ) -> Self {
        Self { clock, counter }
    }

    /// Open the sourced timer gates and retire their owner, returning the latch.
    pub fn open_clock(mut self) -> SystimerCounter {
        open_clock(&mut self.clock);
        self.counter
    }
}

/// The words the comparators share, which [`SystemTimer::start`] writes once: their enables
/// and their modes.
struct Group<P: Placement = SystimerPlacement>(systimer::SystimerGroup<P>);

/// The counter latch of unit zero, which every context reads: a strobe
/// latches the counter, a flag says when the latched words are valid.
pub struct SystimerCounter<P: Placement = SystimerPlacement>(systimer::SystimerCounter<P>);

macro_rules! alarm {
    (
        $(#[$doc:meta])* $target:ident, $words:ident, $high:ident, $low:ident, $load:ident;
        $(#[$irq_doc:meta])* $name:ident, $source:ident, $trigger:ident, $raised:ident
    ) => {
        $(#[$doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $target<P: Placement = SystimerPlacement>(systimer::$words<P>);

        /// The three steps of a load, for who measures them apart.
        impl<P: Placement> $target<P> {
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
            /// SOURCE: ESP-IDF 4d80c1b2 `esp_hal_systimer/systimer_hal.c`
            /// (`systimer_hal_set_alarm_target`); HW33_S31_SYSTIMER_LOAD_20261123.
            fn load(&mut self, at: Count) {
                self.write_high(at);
                self.write_low(at);
                self.strobe();
            }
        }

        $(#[$irq_doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $name<P: Placement = SystimerPlacement>(systimer::SystimerInterrupts<P>);

        impl<P: Placement> $name<P> {
            /// Whether its cause stands, enabled or not.
            pub fn raised(&self) -> bool {
                self.0.read_int_raw().$raised()
            }
        }

        impl<P: Placement> InterruptSource for $name<P> {
            const SOURCE: oer_portable_machine_mmio::SourceNumber = Interrupt::$source.source();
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
    SystimerTarget0, SystimerTarget0, modify_target0_hi, modify_target0_lo, trigger_comp0_load_load;
    /// Comparator 0's interrupt.
    SystimerAlarm0, SYSTIMER_TARGET0, trigger_int_clr_target0_int_clr, target0_int_raw
);
alarm!(
    /// Comparator 1's target.
    SystimerTarget1, SystimerTarget1, modify_target1_hi, modify_target1_lo, trigger_comp1_load_load;
    /// Comparator 1's interrupt.
    SystimerAlarm1, SYSTIMER_TARGET1, trigger_int_clr_target1_int_clr, target1_int_raw
);
alarm!(
    /// Comparator 2's target.
    SystimerTarget2, SystimerTarget2, modify_target2_hi, modify_target2_lo, trigger_comp2_load_load;
    /// Comparator 2's interrupt.
    SystimerAlarm2, SYSTIMER_TARGET2, trigger_int_clr_target2_int_clr, target2_int_raw
);

/// A comparator whole: its target, for who waits by it, and its interrupt, for its handler.
#[must_use = "a comparator that nobody has raises nothing"]
pub struct Alarm<I: AlarmPart> {
    pub target: I::Target,
    pub interrupt: I,
}

/// The three of them.
pub struct Alarms<P: Placement = SystimerPlacement> {
    pub alarm0: Alarm<SystimerAlarm0<P>>,
    pub alarm1: Alarm<SystimerAlarm1<P>>,
    pub alarm2: Alarm<SystimerAlarm2<P>>,
}

/// The system timer as the root has it: its counter runs since the bootstrap, and no
/// comparator is set up.
pub struct SystemTimer<P: Placement = SystimerPlacement> {
    /// The latch, which a start's own waits are counted by before the timer is started.
    pub counter: SystimerCounter<P>,
    group: Group<P>,
    alarms: Alarms<P>,
}

/// The system timer, started: its enables are written, and nobody writes them again.
#[must_use = "a started timer's comparators raise nothing until one is loaded"]
pub struct Started<P: Placement = SystimerPlacement> {
    pub counter: SystimerCounter<P>,
    pub alarms: Alarms<P>,
    pub enables: Enables<P>,
}

/// The enables of the comparators, as the start wrote them. They are read alone.
#[must_use = "the enables are read by whoever asks whether they stand"]
pub struct Enables<P: Placement = SystimerPlacement>(Group<P>);

impl<P: Placement> Enables<P> {
    /// Whether each comparator compares, by its number.
    pub fn work(&self) -> [bool; 3] {
        use oer_soc_espressif_esp32s31_pac::systimer::dictionaries::ComparatorWork::Enabled;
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
        use oer_soc_espressif_esp32s31_pac::systimer::dictionaries::ComparatorInterrupt::Enabled;
        let enable = self.0.0.read_int_ena();
        [
            enable.target0_int_ena(),
            enable.target1_int_ena(),
            enable.target2_int_ena(),
        ]
        .map(|enable| enable == Enabled)
    }
}

impl<P: Placement> SystemTimer<P> {
    fn of(
        group: systimer::SystimerGroup<P>,
        targets: (
            systimer::SystimerTarget0<P>,
            systimer::SystimerTarget1<P>,
            systimer::SystimerTarget2<P>,
        ),
        counter: systimer::SystimerCounter<P>,
        interrupts: systimer::SystimerInterrupts<P>,
    ) -> Self {
        Self {
            counter: SystimerCounter(counter),
            group: Group(group),
            alarms: Alarms {
                alarm0: Alarm {
                    target: SystimerTarget0(targets.0),
                    interrupt: SystimerAlarm0(interrupts),
                },
                alarm1: Alarm {
                    target: SystimerTarget1(targets.1),
                    interrupt: SystimerAlarm1(interrupts),
                },
                alarm2: Alarm {
                    target: SystimerTarget2(targets.2),
                    interrupt: SystimerAlarm2(interrupts),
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
    pub fn start(self) -> Result<Started<P>, LatchStuck> {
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

impl SystemTimer {
    /// Split the root's system timer partition.
    pub(crate) fn new(peripherals: SystemTimerPeripherals) -> Self {
        let SystemTimerPeripherals {
            systimer_group,
            systimer_target0,
            systimer_target1,
            systimer_target2,
            systimer_counter,
            systimer_interrupts,
        } = peripherals;
        Self::of(
            systimer_group,
            (systimer_target0, systimer_target1, systimer_target2),
            systimer_counter,
            systimer_interrupts,
        )
    }
}

impl<P: Placement> Group<P> {
    /// Each comparator raises once, at its target, on unit zero's count.
    fn modes(&mut self) {
        use oer_soc_espressif_esp32s31_pac::systimer::target_conf::{PeriodMode, TimerUnitSel};
        for index in Index::every() {
            self.0.modify_target_conf(index, |conf| {
                conf.set_period_mode(PeriodMode::Target)
                    .set_timer_unit_sel(TimerUnitSel::Unit0);
            });
        }
    }

    /// Every comparator compares.
    fn work(&mut self) {
        use oer_soc_espressif_esp32s31_pac::systimer::dictionaries::ComparatorWork::Enabled;
        self.0.modify_conf(|conf| {
            conf.set_target0_work_en(Enabled)
                .set_target1_work_en(Enabled)
                .set_target2_work_en(Enabled);
        });
    }

    /// Every comparator raises its source.
    fn interrupts(&mut self) {
        use oer_soc_espressif_esp32s31_pac::systimer::dictionaries::ComparatorInterrupt::Enabled;
        self.0.modify_int_ena(|enable| {
            enable
                .set_target0_int_ena(Enabled)
                .set_target1_int_ena(Enabled)
                .set_target2_int_ena(Enabled);
        });
    }
}

impl<P: Placement> SystimerCounter<P> {
    /// Latch the counter's current value.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `systimer_ll.h:120`
    /// (`systimer_ll_counter_snapshot`).
    #[inline(always)]
    pub fn update(&self) {
        self.0.trigger_unit0_op_timer_unit0_update();
    }

    /// Whether the latched words hold the value of the last update.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `systimer_ll.h:125`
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

impl<P: Placement> CounterLatch for SystimerCounter<P> {
    /// 16 MHz.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `esp_hw_support/port/esp32s31/systimer.c`
    /// (`systimer_ticks_to_us`: `ticks / 16`).
    const RATE: Rate = Rate::constant::<16>();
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

/// Open the system timer's clocks before the first read of its counter: the
/// bus clock, a reset pulse, then the function clock. The source selector
/// and the counter's own configuration stay as found (unit zero counts from
/// reset).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/mod.rs:77-85` (the
/// S31 ROM leaves both gates closed) and ESP-IDF 4d80c1b2
/// `components/esp_hal_systimer/esp32s31/include/hal/systimer_ll.h:24-89`
/// (`systimer_ll_enable_bus_clock`, `systimer_ll_reset_register`,
/// `systimer_ll_enable_clock`).
pub(crate) fn open_clock<P: Placement>(clock: &mut HpSysClkrstSystimer<P>) {
    clock.modify_systimer_ctrl0(|w| {
        w.set_reg_systimer_apb_clk_en(
            oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled,
        );
    });
    clock.modify_systimer_ctrl0(|w| {
        w.set_reg_systimer_rst_en(oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Asserted);
    });
    clock.modify_systimer_ctrl0(|w| {
        w.set_reg_systimer_rst_en(oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Released);
    });
    clock.modify_systimer_ctrl0(|w| {
        w.set_reg_systimer_clk_en(oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled);
    });
}

/// Comparator 0's target over the block's `memory` in `log`.
///
/// # Errors
/// The memory is another block's, and smaller.
#[cfg(any(test, feature = "test-support"))]
pub fn journal_target<A: oer_portable_machine_model::Answers, M: Copy>(
    log: &oer_portable_machine_model::JournalLog<A, M>,
    memory: oer_portable_machine_model::JournalBlock,
) -> Result<
    SystimerTarget0<
        oer_portable_machine_mmio::hook::Hooked<'_, oer_portable_machine_model::JournalLog<A, M>>,
    >,
    oer_portable_machine_mmio::HostTooSmall,
> {
    oer_portable_machine_mmio::Block::hooked(log, memory)
        .map(|words| SystimerTarget0(systimer::SystimerTarget0::new(words)))
}
