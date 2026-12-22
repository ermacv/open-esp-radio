#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Espressif's timer group: two timers, a main watchdog and a frequency
//! counter. The unit names no chip: a chip's register model makes each
//! instance a type, binds what [`registers::Outputs`] asks of it, and says
//! which divisions of it have an owner.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`): each
//!   register's fields and each division's type with its accessors, over
//!   whatever place its instance has.
//! - A timer's states, [`Timer0`](registers::Timer0)'s and
//!   [`Timer1`](registers::Timer1)'s, are the `timer` module's: stopped,
//!   armed and running, each storing the whole configuration word. The
//!   [`Divider`] of the timer's clock is the caller's.
//! - The main watchdog, [`MainWatchdog`], has one atom, the stop (the
//!   `watchdog` module).
//! - The frequency counter, [`FrequencyCounter`], counts the crystal's
//!   cycles over a number of the cycles of the clock its target word selects
//!   (that word lies in the chip's clock keeper). Its atoms: the
//!   calculation's [`Mode`] as found, the end of a running periodic
//!   calculation, a [`Count`]'s sample, and [`FrequencyCounter::start`],
//!   which gives the running count as [`Counting`], whose end clears the
//!   start. How many cycles to count and after how many the counter gives up
//!   are its caller's.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`) in its order of stores; the unit's
//! `ESP_IDF_4D80C1B2_S31_RTC_CLK_CAL`.
//!
//! What the types refuse. A timer's part cannot acknowledge what its
//! handler serves:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_timg_block::registers::Timer0;
//! # use oer_portable_machine_mmio::Host;
//! fn clear(mut timer: Timer0<Host<'_>>) {
//!     timer.trigger_int_clr_timers_t0_int_clr();
//! }
//! ```
//!
//! The handler's part cannot change the timer's enable:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_timg_block::registers::Timer0Interrupt;
//! # use oer_portable_machine_mmio::Host;
//! fn enable(mut interrupt: Timer0Interrupt<Host<'_>>) {
//!     interrupt.modify_int_ena_timers(|_| {});
//! }
//! ```
//!
//! and of the clear word it has its own strobe alone:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_timg_block::registers::Timer0Interrupt;
//! # use oer_portable_machine_mmio::Host;
//! fn clear(mut interrupt: Timer0Interrupt<Host<'_>>) {
//!     interrupt.trigger_int_clr_timers_t1_int_clr();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_timg_block::registers::Timer0Interrupt;
//! # use oer_portable_machine_mmio::Host;
//! fn clear(mut interrupt: Timer0Interrupt<Host<'_>>) {
//!     interrupt.trigger_int_clr_timers_wdt_int_clr();
//! }
//! ```
//!
//! A store of the configuration word that leaves a field out, here the
//! alarm's enable:
//!
//! ```compile_fail,E0063
//! # use oer_ip_espressif_timg_block::registers::t0config::*;
//! let word = Whole {
//!     t_divcnt_rst: TDivcntRst::Reset,
//!     t_divider: 40,
//!     t_autoreload: TAutoreload::Disabled,
//!     t_increase: TIncrease::Increment,
//!     t_en: TEn::Disabled,
//! };
//! ```
//!
//! An interrupt handler's part at an instance that binds no output:
//!
//! ```compile_fail,E0277
//! # use oer_ip_espressif_timg_block::registers::Timer0Interrupt;
//! # use oer_portable_machine_mmio::{At, Instance, InterruptSource};
//! struct Unbound;
//! impl Instance for Unbound {
//!     const BASE: usize = 0x1000;
//! }
//! fn serves(_: impl InterruptSource) {}
//! fn bind(part: Timer0Interrupt<At<Unbound>>) {
//!     serves(part);
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use registers::Calibration;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;
mod timer;
mod watchdog;

pub use timer::Divider;
pub use watchdog::MainWatchdog;

/// The threshold that ends a running periodic calculation at once.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:103-111`.
const END_PERIODIC: U32<25> = U32::constant::<1>();

/// How the counter calculates, as found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// A periodic calculation runs.
    Periodic,
    /// One-shot calculations, none of which runs unasked.
    OneShot,
}

/// One sample of the counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Count {
    /// The count is ready with the crystal cycles it counted.
    Ready(U32<25>),
    /// The counter's own timeout ended the count.
    TimedOut,
    /// The count runs.
    Running,
}

/// The group's frequency counter.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FrequencyCounter<P: Placement> {
    words: Calibration<P>,
}

impl<P: Placement> FrequencyCounter<P> {
    /// The counter over its division.
    pub const fn new(words: Calibration<P>) -> Self {
        Self { words }
    }

    /// How the counter calculates: the start-cycling bit as the earlier
    /// stage left it.
    pub fn mode(&self) -> Mode {
        if self.words.read_rtccalicfg().rtc_cali_start_cycling() {
            Mode::Periodic
        } else {
            Mode::OneShot
        }
    }

    /// Lower the counter's timeout to one crystal cycle, which ends a
    /// running periodic calculation at once.
    pub fn end_periodic(&mut self) {
        self.words.modify_rtccalicfg2(|w| {
            w.set_rtc_cali_timeout_thres(END_PERIODIC);
        });
    }

    /// Sample the counter: ready first, then its timeout.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:107-108,135-143`.
    pub fn count(&self) -> Count {
        if self.words.read_rtccalicfg().rtc_cali_rdy() {
            Count::Ready(self.words.read_rtccalicfg1().rtc_cali_value())
        } else if self.words.read_rtccalicfg2().rtc_cali_timeout() {
            Count::TimedOut
        } else {
            Count::Running
        }
    }

    /// Start one count over `cycles` of the target's clock, ended by the
    /// counter after `timeout` crystal cycles: the periodic calculation
    /// off, the cycles, the timeout, then the start's rising edge. The
    /// count runs while [`Counting`] lives; its end clears the start.
    pub fn start(&mut self, cycles: U32<15>, timeout: U32<25>) -> Counting<'_, P> {
        self.words.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start_cycling();
        });
        self.words.modify_rtccalicfg(|w| {
            w.set_rtc_cali_max(cycles);
        });
        self.words.modify_rtccalicfg2(|w| {
            w.set_rtc_cali_timeout_thres(timeout);
        });
        self.words.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start();
        });
        self.words.modify_rtccalicfg(|w| {
            w.set_rtc_cali_start();
        });
        Counting { counter: self }
    }
}

/// A running count, the counter lent to it. Its end clears the start:
/// one store, no wait.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:145`.
#[must_use = "dropping the count ends it at once"]
pub struct Counting<'a, P: Placement> {
    counter: &'a mut FrequencyCounter<P>,
}

impl<P: Placement> Counting<'_, P> {
    /// Sample the running count.
    pub fn count(&self) -> Count {
        self.counter.count()
    }
}

impl<P: Placement> Drop for Counting<'_, P> {
    fn drop(&mut self) {
        self.counter.words.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start();
        });
    }
}
