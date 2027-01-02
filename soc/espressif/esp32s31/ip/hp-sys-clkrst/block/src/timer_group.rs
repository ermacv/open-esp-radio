//! The timer groups' clock and reset words of `HP_SYS_CLKRST`: one device a
//! group, over the PAC's `HpSysClkrstTimg0` and `HpSysClkrstTimg1` parts.
//!
//! A group is shut while nobody uses it, its watchdog stopped before
//! (HW_S31_TIMER_GROUPS_SHUT_BEHIND_THEIR_WATCHDOGS_STOP_20261229). Its two uses are:
//!
//! - **a stretch**, the stop of its main watchdog or a count of its frequency counter: an open
//!   group is a guard ([`TimerGroup0Open`], [`TimerGroup1Open`]), whose end shuts every clock of the group;
//! - **its timer 0**, whose taker opens it ([`TimerGroup0Clock::run_timer`],
//!   [`TimerGroup1Clock::run_timer`]) and shuts it once it has the timer's words back
//!   ([`TimerGroup0Running::shut`], [`TimerGroup1Running::shut`]).
//!
//! A group's reset restores its main watchdog's flash boot protection,
//! which then resets the system unless stopped again. So group zero's
//! device has no reset, and group one's is reset once, before its watchdog's stop:
//! [`TimerGroup1Found::from_reset`] takes the device as the split gives
//! it and gives [`TimerGroup1Clock`], which has no reset.
//!
//! ```compile_fail,E0599
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::TimerGroup1Found;
//! fn twice(group: TimerGroup1Found) {
//!     let group = group.from_reset(|_open| {});
//!     group.from_reset(|_open| {}); // the watchdog behind it is stopped
//! }
//! ```
//!
//! SOURCE: the timer group's `ESP_IDF_4D59230D_S31_TIMG_WDT`
//! (`ip/espressif/timg/facts/sources.toml`: `WDT_FLASHBOOT_MOD_EN`
//! resets to one).

use core::{borrow::BorrowMut, marker::PhantomData};

use oer_portable_machine_mmio::{At, Placement, StandsByStates, StandsOn};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{
        HpSysClkrstTimg0, HpSysClkrstTimg1,
        timergrp0_ctrl0::RegTimergrp0T0SrcSel,
        timergrp1_ctrl0::{RegTimergrp1T0SrcSel, RegTimergrp1WdtSrcSel},
    },
    instances,
    ownership::gates,
};

#[cfg(test)]
mod tests;

/// Timer group zero's clock word.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup0Clock<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg0<P>,
}

/// Timer group zero with its bus clock and its watchdog's clock open. The end shuts every clock of the group.
///
/// `W` is its word: the word itself, or a borrow of it from who needs the device again.
#[must_use = "the group is shut with its guard"]
pub struct TimerGroup0Open<P: Placement, W: BorrowMut<HpSysClkrstTimg0<P>>> {
    word: W,
    place: PhantomData<fn() -> P>,
}

/// Timer group zero open for one who has its word for good.
pub type TimerGroup0Kept<P = At<instances::HpSysClkrst>> = TimerGroup0Open<P, HpSysClkrstTimg0<P>>;
/// Timer group zero open on a borrow of its device.
pub type TimerGroup0Lent<'g, P = At<instances::HpSysClkrst>> =
    TimerGroup0Open<P, &'g mut HpSysClkrstTimg0<P>>;

/// Timer group zero with its timer 0 on, its word held.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup0Running<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg0<P>,
}

impl<P: Placement, W: BorrowMut<HpSysClkrstTimg0<P>>> TimerGroup0Open<P, W> {
    /// The bus clock and the watchdog's in one store: the watchdog takes its stop over by its
    /// own clock. That clock's source, the timers' clocks and the group's reset are kept.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_TIMG_LL_H_L38 (`timg_ll_enable_bus_clock`); ESP-IDF 4d80c1b2
    /// `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:273-301` (the watchdog's gate).
    fn of(mut word: W) -> Self {
        word.borrow_mut().modify_timergrp0_ctrl0(|w| {
            w.set_reg_timergrp0_apb_clk_en(ClockGate::Enabled)
                .set_reg_timergrp0_wdt_clk_en(ClockGate::Enabled);
        });
        Self {
            word,
            place: PhantomData,
        }
    }
}

impl<P: Placement, W: BorrowMut<HpSysClkrstTimg0<P>>> Drop for TimerGroup0Open<P, W> {
    fn drop(&mut self) {
        self.word.borrow_mut().modify_timergrp0_ctrl0(|w| {
            w.set_reg_timergrp0_apb_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_wdt_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_t0_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_t1_clk_en(ClockGate::Disabled);
        });
    }
}

impl<P: Placement> TimerGroup0Clock<P> {
    /// The device over its part.
    pub const fn new(word: HpSysClkrstTimg0<P>) -> Self {
        Self { word }
    }

    /// The group open as long as the guard lives.
    pub fn open(&mut self) -> TimerGroup0Lent<'_, P> {
        TimerGroup0Open::of(&mut self.word)
    }

    /// The same for who has no use of the device behind it.
    pub fn into_open(self) -> TimerGroup0Kept<P> {
        TimerGroup0Open::of(self.word)
    }

    /// Run timer 0 from the crystal: its source, its clock and the
    /// group's bus clock in one store. T1's clock, which nobody has, and the watchdog's, which is stopped, are shut; the
    /// group's reset is kept.
    ///
    /// SOURCE: the model's `ESP_IDF_4D59230D_S31_TIMER0_LL`.
    pub fn run_timer(mut self) -> TimerGroup0Running<P> {
        self.word.modify_timergrp0_ctrl0(|w| {
            w.set_reg_timergrp0_apb_clk_en(ClockGate::Enabled)
                .set_reg_timergrp0_t0_src_sel(RegTimergrp0T0SrcSel::Xtal)
                .set_reg_timergrp0_t0_clk_en(ClockGate::Enabled)
                .set_reg_timergrp0_t1_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_wdt_clk_en(ClockGate::Disabled);
        });
        TimerGroup0Running { word: self.word }
    }
}

impl<P: Placement> TimerGroup0Running<P> {
    /// Shut every clock of the group. Who has the timer's words gives them back first: they were
    /// opened by this value ([`StandsByStates`]).
    pub fn shut(mut self) -> TimerGroup0Clock<P> {
        self.word.modify_timergrp0_ctrl0(|w| {
            w.set_reg_timergrp0_apb_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_wdt_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_t0_clk_en(ClockGate::Disabled)
                .set_reg_timergrp0_t1_clk_en(ClockGate::Disabled);
        });
        TimerGroup0Clock { word: self.word }
    }
}

/// Timer group one's clock and reset word, as the split gives it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup1Found<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg1<P>,
}

/// Timer group one's clock word behind the group's one reset, the group shut.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup1Clock<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg1<P>,
}

/// Timer group one with its bus clock and its watchdog's clock open. The end shuts every clock of the group.
#[must_use = "the group is shut with its guard"]
pub struct TimerGroup1Open<'g, P: Placement> {
    word: &'g mut HpSysClkrstTimg1<P>,
}

/// Timer group one with its timer 0 on, its word held.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct TimerGroup1Running<P: Placement = At<instances::HpSysClkrst>> {
    word: HpSysClkrstTimg1<P>,
}

impl<P: Placement> Drop for TimerGroup1Open<'_, P> {
    fn drop(&mut self) {
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_apb_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_wdt_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_t0_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_t1_clk_en(ClockGate::Disabled);
        });
    }
}

impl<P: Placement> TimerGroup1Found<P> {
    /// The device over its part.
    pub const fn new(word: HpSysClkrstTimg1<P>) -> Self {
        Self { word }
    }

    /// Reset timer group one, and lend it open to `stop`, which stops the watchdog that the reset gives its
    /// flash boot protection back; then shut it.
    ///
    /// The bus clock on, the reset asserted and released, then the watchdog's source and clock in one store,
    /// which shuts both timers' clocks: the word's own reset opens all three.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:273-301`
    /// (XTAL source and module gate),
    /// `components/soc/esp32s31/register/soc/hp_sys_clkrst_reg.h`
    /// (`TIMERGRP1_CTRL0`: APB clock, reset, watchdog gate and source) and
    /// `components/esp_hal_timg/esp32s31/include/hal/timg_ll.h`
    /// (`timg_ll_enable_bus_clock`, `timg_ll_reset_register`).
    pub fn from_reset(mut self, stop: impl FnOnce(&TimerGroup1Open<'_, P>)) -> TimerGroup1Clock<P> {
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_apb_clk_en(ClockGate::Enabled);
        });
        let open = TimerGroup1Open {
            word: &mut self.word,
        };
        for reset in [Reset::Asserted, Reset::Released] {
            open.word.modify_timergrp1_ctrl0(|w| {
                w.set_reg_timergrp1_rst_en(reset);
            });
        }
        open.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_wdt_src_sel(RegTimergrp1WdtSrcSel::Xtal)
                .set_reg_timergrp1_wdt_clk_en(ClockGate::Enabled)
                .set_reg_timergrp1_t0_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_t1_clk_en(ClockGate::Disabled);
        });
        stop(&open);
        drop(open);
        TimerGroup1Clock { word: self.word }
    }
}

impl<P: Placement> TimerGroup1Clock<P> {
    /// Run timer 0 from the crystal, as [`TimerGroup0Clock::run_timer`].
    ///
    /// SOURCE: the model's `ESP_IDF_4D59230D_S31_TIMER0_LL` and `ESP_IDF_4D80C1B2_S31_TIMER1_LL`.
    pub fn run_timer(mut self) -> TimerGroup1Running<P> {
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_apb_clk_en(ClockGate::Enabled)
                .set_reg_timergrp1_t0_src_sel(RegTimergrp1T0SrcSel::Xtal)
                .set_reg_timergrp1_t0_clk_en(ClockGate::Enabled)
                .set_reg_timergrp1_t1_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_wdt_clk_en(ClockGate::Disabled);
        });
        TimerGroup1Running { word: self.word }
    }
}

impl<P: Placement> TimerGroup1Running<P> {
    /// Shut every clock of the group. Who has the timer's words gives them back first: they were
    /// opened by this value ([`StandsByStates`]).
    pub fn shut(mut self) -> TimerGroup1Clock<P> {
        self.word.modify_timergrp1_ctrl0(|w| {
            w.set_reg_timergrp1_apb_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_wdt_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_t0_clk_en(ClockGate::Disabled)
                .set_reg_timergrp1_t1_clk_en(ClockGate::Disabled);
        });
        TimerGroup1Clock { word: self.word }
    }
}

// Each group's word shows its own group's bus clock open, and no other's.
impl<P: Placement, W: BorrowMut<HpSysClkrstTimg0<P>>> StandsOn<gates::Timg0, TimerGroup0Open<P, W>>
    for At<instances::Timg0>
{
}
impl<P: Placement> StandsOn<gates::Timg1, TimerGroup1Open<'_, P>> for At<instances::Timg1> {}
// With its timer 0 taken a group is open until its taker shuts it. The timer lies in an interrupt's
// entry and with a level's task, where no proof can be lent, so its words go by value: `ShutAlarm` of
// the root has them out of their shut state and back, and shuts the group for all of them alone.
impl<P: Placement> StandsOn<gates::Timg0, TimerGroup0Running<P>> for At<instances::Timg0> {}
impl<P: Placement> StandsByStates<gates::Timg0, TimerGroup0Running<P>> for At<instances::Timg0> {}
impl<P: Placement> StandsOn<gates::Timg1, TimerGroup1Running<P>> for At<instances::Timg1> {}
impl<P: Placement> StandsByStates<gates::Timg1, TimerGroup1Running<P>> for At<instances::Timg1> {}
