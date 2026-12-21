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

//! The timer groups: timer group zero's frequency counter and each
//! group's main watchdog.
//!
//! The frequency counter, [`FrequencyCounter`], is one device over the
//! PAC's `Timg0Calibration` partition. It counts the crystal's
//! cycles over a number of the cycles of the clock its target word selects
//! (that word lies in `HP_SYS_CLKRST`, another block's). Its atoms:
//! the calculation's [`Mode`] as found, the end of a running periodic
//! calculation, a [`Count`]'s sample, and [`FrequencyCounter::start`], which
//! gives the running count as [`Counting`], whose end clears the start.
//! How many cycles to count and after how many the counter gives up are
//! its caller's.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`) in its order of stores; the model's
//! `ESP_IDF_4D80C1B2_S31_RTC_CLK_CAL`.
//!
//! The main watchdogs, [`MainWatchdog0`] and [`MainWatchdog1`], are one
//! device a group with one atom, the stop (the `watchdog` module).

#[cfg(test)]
extern crate std;

use oer_chips_esp32s31_pac::{instances, timg::Timg0Calibration};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;
mod watchdog;

pub use watchdog::{MainWatchdog0, MainWatchdog1};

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

/// Timer group zero's frequency counter.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FrequencyCounter<P: Placement = Fixed<{ instances::timg0::BASE }>> {
    words: Timg0Calibration<P>,
}

impl<P: Placement> FrequencyCounter<P> {
    /// The counter over its partition.
    pub const fn new(words: Timg0Calibration<P>) -> Self {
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
