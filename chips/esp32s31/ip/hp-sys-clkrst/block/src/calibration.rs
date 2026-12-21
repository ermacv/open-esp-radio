//! The frequency counter's target: the word of `HP_SYS_CLKRST` that selects
//! and divides the clock timer group zero counts. One device,
//! [`CalibrationClock`], over the PAC's `HpSysClkrstTimg0Calibration`
//! partition; its one writer is the slow clock's measurement.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:114-117,146-149`
//! and `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:883-884,907,919`
//! (the target code of RC_SLOW and the divider's field); the model's
//! `ESP_IDF_4D80C1B2_S31_RTC_CLK_CAL`.

use oer_chips_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstTimg0Calibration, timergrp0_tgrt_ctrl0::RegTimergrp0TgrtClkSrcSel},
    instances,
};
use oer_portable_mmio::{Fixed, Placement};

/// The divider's field for RC_SLOW, counted undivided
/// (`CLK_CAL_DIV_VAL` 1, written as one less).
///
/// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:30-31` and `clk_tree_ll.h:919`.
const UNDIVIDED: u16 = 0;

/// The frequency counter's target word.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CalibrationClock<P: Placement = Fixed<{ instances::hp_sys_clkrst::BASE }>> {
    word: HpSysClkrstTimg0Calibration<P>,
}

impl<P: Placement> CalibrationClock<P> {
    /// The device over its partition.
    pub const fn new(word: HpSysClkrstTimg0Calibration<P>) -> Self {
        Self { word }
    }

    /// Select RC_SLOW as the counter's target, undivided: the target, then
    /// the divider, two stores, the vendor's
    /// (`clk_ll_freq_calulation_set_target`, then
    /// `clk_ll_freq_calculation_set_divider`). The selection holds while
    /// [`RcSlowSelected`] lives.
    pub fn select_rc_slow(&mut self) -> RcSlowSelected<'_, P> {
        self.word.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_src_sel(RegTimergrp0TgrtClkSrcSel::RcSlow.into());
        });
        self.word.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_div_num(UNDIVIDED);
        });
        RcSlowSelected { clock: self }
    }
}

/// RC_SLOW selected as the counter's target, the word lent to it. Its end
/// writes the divider, then the target: two stores, no wait.
#[must_use = "dropping the selection takes it down at once"]
pub struct RcSlowSelected<'a, P: Placement> {
    clock: &'a mut CalibrationClock<P>,
}

impl<P: Placement> RcSlowSelected<'_, P> {
    /// Run `body` with RC_SLOW selected, then take the selection down: the
    /// selection is held for `body`'s whole run and ends with this call.
    pub fn during<T>(self, body: impl FnOnce() -> T) -> T {
        body()
    }
}

impl<P: Placement> Drop for RcSlowSelected<'_, P> {
    fn drop(&mut self) {
        // REDUNDANT: the take-down writes the divider and the target the
        // set-up wrote. ESP-IDF 4d80c1b2 `rtc_time.c:114-117` sets the
        // target to `cal_clk_sel` (here `CLK_CAL_RC_SLOW`) and the divider
        // to `CLK_CAL_DIV_VAL(CLK_CAL_RC_SLOW)`, 1 (`rtc_time.c:30-31`);
        // `rtc_time.c:146-149` writes the divider 1 and the target
        // `CLK_CAL_RC_SLOW` back. Whether the counter needs the two stores
        // when nothing changed is not known: no stand run has shown it
        // without them.
        self.clock.word.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_div_num(UNDIVIDED);
        });
        self.clock.word.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_src_sel(RegTimergrp0TgrtClkSrcSel::RcSlow.into());
        });
    }
}
