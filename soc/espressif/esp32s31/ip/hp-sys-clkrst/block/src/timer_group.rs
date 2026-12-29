//! The timer groups' clock and reset words of `HP_SYS_CLKRST`: one device a
//! group, over the PAC's `HpSysClkrstTimg0` and `HpSysClkrstTimg1` parts.
//!
//! A group's reset restores its main watchdog's flash boot protection,
//! which then resets the system unless stopped again. So group zero's
//! device has no reset, and group one's runs the group from reset once:
//! [`TimerGroup1Clock::run_from_reset`] takes the device as the split gives
//! it and gives [`TimerGroup1Running`], which has no atom, so no reset can
//! follow its watchdog's stop.
//!
//! ```compile_fail,E0599
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup1Clock;
//! fn twice(group: TimerGroup1Clock) {
//!     let running = group.run_from_reset();
//!     running.run_from_reset(); // the running group has no reset
//! }
//! ```
//!
//! SOURCE: the timer group's `ESP_IDF_4D59230D_S31_TIMG_WDT`
//! (`ip/espressif/timg/facts/sources.toml`: `WDT_FLASHBOOT_MOD_EN`
//! resets to one).

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{
        HpSysClkrstTimg0, HpSysClkrstTimg1,
        timergrp0_ctrl0::RegTimergrp0T0SrcSel,
        timergrp1_ctrl0::{RegTimergrp1T0SrcSel, RegTimergrp1WdtSrcSel},
    },
    instances,
};

#[cfg(test)]
mod tests;

/// Timer group zero's clock word.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup0Clock<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg0<P>,
}

impl<P: Placement> TimerGroup0Clock<P> {
    /// The device over its part.
    pub const fn new(word: HpSysClkrstTimg0<P>) -> Self {
        Self { word }
    }

    /// Run T0 on the crystal: its source and its clock in one store, the
    /// group's reset, bus clock, T1 and watchdog clocks kept.
    ///
    /// SOURCE: the model's `ESP_IDF_4D59230D_S31_TIMER0_LL`.
    pub fn start_timer0_clock(&mut self) {
        self.word.modify_timergrp0_ctrl0(|w| {
            w.set_reg_timergrp0_t0_src_sel(RegTimergrp0T0SrcSel::Xtal)
                .set_reg_timergrp0_t0_clk_en(ClockGate::Enabled);
        });
    }
}

/// A clock word of the timer group that lies at `P`: what is made of a group's other parts names its
/// clock word so, and the other group's does not fit.
pub trait ClocksGroup<P> {}
impl<Q: Placement> ClocksGroup<At<instances::Timg0>> for TimerGroup0Clock<Q> {}
impl<Q: Placement> ClocksGroup<At<instances::Timg1>> for TimerGroup1Clock<Q> {}

/// A test's memory of a group stands in for that one.
#[cfg(any(test, feature = "test-support"))]
mod modelled {
    use super::{ClocksGroup, Placement, TimerGroup0Clock, TimerGroup1Clock, instances};
    use oer_portable_machine_mmio::hook::{Hook, Hooked};

    impl<Q: Placement, H: Hook> ClocksGroup<Hooked<'_, H, instances::Timg0>> for TimerGroup0Clock<Q> {}
    impl<Q: Placement, H: Hook> ClocksGroup<Hooked<'_, H, instances::Timg1>> for TimerGroup1Clock<Q> {}
}

/// Timer group one's clock and reset word, as the split gives it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup1Clock<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg1<P>,
}

/// Timer group one running from its reset, its word held so that nothing
/// resets the group again.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup1Running<P: Placement = At<instances::HpSysClkrst>> {
    /// Held, never written: no other owner reaches the group's reset.
    _word: HpSysClkrstTimg1<P>,
}

impl<P: Placement> TimerGroup1Clock<P> {
    /// The device over its part.
    pub const fn new(word: HpSysClkrstTimg1<P>) -> Self {
        Self { word }
    }

    /// Run timer group one from its reset with its watchdog and T0 on the
    /// crystal: the bus clock on, the reset asserted and released, then
    /// the two sources and clocks in one store, which closes T1's clock.
    /// Nobody has T1, and behind the reset it stands
    /// (`HW_S31_TIMER_LANES_ENABLED_ONCE_20261227`). The word's own reset
    /// opens all three, and the vendor's start leaves the timers' so.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:273-301`
    /// (XTAL source and module gate),
    /// `components/soc/esp32s31/register/soc/hp_sys_clkrst_reg.h`
    /// (`TIMERGRP1_CTRL0`: APB clock, reset, watchdog gate and source) and
    /// `components/esp_hal_timg/esp32s31/include/hal/timg_ll.h`
    /// (`timg_ll_enable_bus_clock`, `timg_ll_reset_register`); the model's
    /// `ESP_IDF_4D59230D_S31_TIMER0_LL` and `ESP_IDF_4D80C1B2_S31_TIMER1_LL`
    /// (T0's source and gate, T1's gate).
    pub fn run_from_reset(mut self) -> TimerGroup1Running<P> {
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_apb_clk_en(ClockGate::Enabled);
        });
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_rst_en(Reset::Asserted);
        });
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_rst_en(Reset::Released);
        });
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_wdt_src_sel(RegTimergrp1WdtSrcSel::Xtal)
                .set_reg_timergrp1_wdt_clk_en(ClockGate::Enabled)
                .set_reg_timergrp1_t0_src_sel(RegTimergrp1T0SrcSel::Xtal)
                .set_reg_timergrp1_t0_clk_en(ClockGate::Enabled)
                .set_reg_timergrp1_t1_clk_en(ClockGate::Disabled);
        });
        TimerGroup1Running { _word: self.word }
    }
}
