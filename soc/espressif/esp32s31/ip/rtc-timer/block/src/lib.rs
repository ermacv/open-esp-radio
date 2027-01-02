#![no_std]
#![forbid(unsafe_code)]

//! The LP main timer, which counts the slow clock through a sleep, as what wakes the chip ([`WakeTimer`]): its count and its
//! first target.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_pac::{instances, rtc_timer::RtcTimerWake};

#[cfg(test)]
mod tests;

/// The timer's place in the chip: its instance's base.
pub type Placed = At<instances::RtcTimer>;

/// The slow clock, which the LP main timer counts.
pub enum SlowClock {}
/// Where the LP main timer stands, or a target of it.
pub type Count = Reading<SlowClock, u64>;
/// A span of its steps.
pub type Counts = Ticks<SlowClock, u64>;

/// The LP main timer's width: no reading and no target lies beyond it. At its rate it fills
/// it in some sixty years, so of two readings the greater is the later.
pub const COUNTER_BITS: u32 = 48;

/// The timer's count and its first target.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct WakeTimer<P: Placement = Placed> {
    timer: RtcTimerWake<P>,
}

impl<P: Placement> WakeTimer<P> {
    /// The device over its partition.
    pub const fn new(timer: RtcTimerWake<P>) -> Self {
        Self { timer }
    }

    /// Capture the count.
    pub fn capture(&mut self) {
        self.timer.trigger_update_main_timer_update();
    }

    /// The count of the last capture.
    pub fn captured(&self) -> Count {
        let high = self.timer.read_main_buf0_high().main_timer_buf0_high();
        let low = self.timer.read_main_buf0_low().main_timer_buf0_low();
        Count::new((u64::from(high) << 32) | u64::from(low))
    }

    /// Acknowledge the first target's wake status.
    pub fn acknowledge(&mut self) {
        self.timer.trigger_int_clr_soc_wakeup_int_clr();
    }

    /// Whether that status is raised.
    pub fn is_pending(&self) -> bool {
        self.timer.read_int_raw().soc_wakeup_int_raw()
    }

    /// Write the first target and enable it.
    pub fn arm(&mut self, at: Count) {
        let [a, b, c, d, e, f, ..] = at.count().to_le_bytes();
        let (low, high) = (u32::from_le_bytes([a, b, c, d]), u16::from_le_bytes([e, f]));
        self.timer.modify_tar0_high(|w| {
            w.set_main_timer_tar_high0(high);
        });
        self.timer.modify_tar0_low(|w| {
            w.set_main_timer_tar_low0(low);
        });
        self.timer.trigger_tar0_high_main_timer_tar_en0();
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> WakeTimer<oer_portable_machine_mmio::Host<'a>> {
    /// The words over host memory from the timer's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self::new(RtcTimerWake::host(words)?))
    }
}
