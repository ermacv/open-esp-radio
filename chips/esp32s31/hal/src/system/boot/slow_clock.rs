//! Timer group zero's frequency calculation as the family's slow-clock
//! counter: RC_SLOW counted against the crystal.
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_time.c:100-149`
//! (`rtc_clk_cal_internal`) in its order of stores, and
//! `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:883-884,907,919`
//! (the target code of RC_SLOW and the divider's field); the model's
//! `ESP_IDF_4D80C1B2_S31_RTC_CLK_CAL`.

use oer_chips_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstTimg0Calibration, timergrp0_tgrt_ctrl0::RegTimergrp0TgrtClkSrcSel},
    instances,
    timg::Timg0Calibration,
};
use oer_chips_family_boot::{
    Access,
    drivers::slow_clock::{Count, Mode, Registers},
};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// The RC_SLOW cycles a measurement counts over.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/Kconfig.rtc:14-19`
/// (`CONFIG_RTC_CLK_CAL_CYCLES`, 1024 for the internal RC by default).
pub const RC_SLOW_CYCLES: U32<15> = U32::constant::<1024>();

/// The crystal cycles after which the counter ends a count it did not
/// finish: the slow cycles shifted left by ten, the vendor's threshold for
/// every clock but the 32 kHz crystal.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:26` (`CLK_CAL_TIMEOUT_THRES`).
pub const RC_SLOW_COUNT_TIMEOUT: U32<25> = U32::constant::<{ 1024 << 10 }>();

const _: () = {
    if RC_SLOW_COUNT_TIMEOUT.get() != RC_SLOW_CYCLES.get() << 10 {
        panic!("build-time check: the count's timeout is its cycles shifted left by ten")
    }
};

/// The threshold that ends a running periodic calculation at once.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rtc_time.c:103-111`.
const END_PERIODIC: U32<25> = U32::constant::<1>();

/// Timer group zero's frequency calculation and the word that selects and
/// divides the clock it counts.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SlowClockCalibration<
    P: Placement = Fixed<{ instances::timg0::BASE }>,
    Q: Placement = Fixed<{ instances::hp_sys_clkrst::BASE }>,
> {
    calibration: Timg0Calibration<P>,
    clock: HpSysClkrstTimg0Calibration<Q>,
}

impl SlowClockCalibration {
    /// Own the bootstrap's calibration parts.
    pub(crate) fn new(calibration: Timg0Calibration, clock: HpSysClkrstTimg0Calibration) -> Self {
        Self { calibration, clock }
    }
}

impl<P: Placement, Q: Placement> Registers for SlowClockCalibration<P, Q> {
    const SLOW_CYCLES: u32 = RC_SLOW_CYCLES.get();

    fn mode(&self, _: Access<'_>) -> Mode {
        if self.calibration.read_rtccalicfg().rtc_cali_start_cycling() {
            Mode::Periodic
        } else {
            Mode::OneShot
        }
    }

    fn end_periodic(&mut self, _: Access<'_>) {
        self.calibration.modify_rtccalicfg2(|w| {
            w.set_rtc_cali_timeout_thres(END_PERIODIC);
        });
    }

    fn select(&mut self, _: Access<'_>) {
        // clk_ll_freq_calulation_set_target, then
        // clk_ll_freq_calculation_set_divider (`CLK_CAL_DIV_VAL` 1): two
        // stores, the vendor's.
        self.clock.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_src_sel(RegTimergrp0TgrtClkSrcSel::RcSlow.into());
        });
        self.clock.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_div_num(0);
        });
    }

    fn start(&mut self, _: Access<'_>) {
        self.calibration.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start_cycling();
        });
        self.calibration.modify_rtccalicfg(|w| {
            w.set_rtc_cali_max(RC_SLOW_CYCLES);
        });
        self.calibration.modify_rtccalicfg2(|w| {
            w.set_rtc_cali_timeout_thres(RC_SLOW_COUNT_TIMEOUT);
        });
        self.calibration.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start();
        });
        self.calibration.modify_rtccalicfg(|w| {
            w.set_rtc_cali_start();
        });
    }

    fn count(&self, _: Access<'_>) -> Count {
        // `rtc_time.c:135-143`: ready first, then the timeout.
        if self.calibration.read_rtccalicfg().rtc_cali_rdy() {
            Count::Ready(self.calibration.read_rtccalicfg1().rtc_cali_value().get())
        } else if self.calibration.read_rtccalicfg2().rtc_cali_timeout() {
            Count::TimedOut
        } else {
            Count::Running
        }
    }

    fn stop(&mut self, _: Access<'_>) {
        // `rtc_time.c:145-149`: the start cleared, the divider back to one,
        // the target back to RC_SLOW.
        self.calibration.modify_rtccalicfg(|w| {
            w.clear_rtc_cali_start();
        });
        self.clock.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_div_num(0);
        });
        self.clock.modify_timergrp0_tgrt_ctrl0(|w| {
            w.set_reg_timergrp0_tgrt_clk_src_sel(RegTimergrp0TgrtClkSrcSel::RcSlow.into());
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b> SlowClockCalibration<oer_portable_mmio::Host<'a>, oer_portable_mmio::Host<'b>> {
    /// The calibration's words over host memory from each instance's base.
    pub fn host(
        timg0: &'a mut [u32],
        clkrst: &'b mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self {
            calibration: Timg0Calibration::host(timg0)?,
            clock: HpSysClkrstTimg0Calibration::host(clkrst)?,
        })
    }
}
