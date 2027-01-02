#![no_std]
#![forbid(unsafe_code)]

//! The voltage monitor (`PVT`): one device, [`VoltageMonitor`], over the unit's division
//! [`registers::Loop`], and its atoms.
//!
//! Its monitor counts the delay cells that a clock's edge passes: fewer on a slow die, at a
//! low voltage. Its loop moves the codes of the harts' regulator and of the LP system's,
//! which follow it while the PMU's select says so, to bring that count between two limits. It
//! holds it there at rest; what is shorter than its filters, as a load's dips are, it does
//! not answer (HW_S31_VOLTAGE_LOOP_UNDER_LOAD_20261224).
//! Its charge pump has a limit of its own.
//!
//! An atom is one register sequence without a decision and without a wait: the order of
//! the start and of the stop, and the settles between, are the driver's.
//!
//! SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP, for every value and every atom's order.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{SignMagnitude, bits::U32};

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

use registers::Loop;

#[cfg(test)]
mod tests;

/// A number of delay cells that a clock's edge passed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DelayCells(u8);

impl DelayCells {
    /// The number.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The count above which the loop lowers the codes (`PVT_DELAY_NUM_HIGH`).
const UPPER_LIMIT: DelayCells = DelayCells(151);
/// The count below which the loop raises the codes (`PVT_DELAY_NUM_LOW`).
const LOWER_LIMIT: DelayCells = DelayCells(141);
/// The count below which the charge pump works (`PVT_DELAY_NUM_PUMP`).
const PUMP_LIMIT: DelayCells = DelayCells(134);
/// The edge that is counted (`PVT_EDG_MODE`).
const EDGE: U32<2> = U32::constant::<1>();
/// The monitors that the loop's channels 0 and 1 listen to (`PVT_CHANNEL0_SEL`, `_1_SEL`).
const CHANNELS: (U32<7>, U32<7>) = (U32::constant::<33>(), U32::constant::<37>());
/// The filters of channels 0, 1 and 2 (`PVT_CHANNEL0_CFG` to `_2_CFG`).
const FILTERS: (U32<17>, U32<17>, U32<17>) = (
    U32::constant::<0x11fff>(),
    U32::constant::<0x17fff>(),
    U32::constant::<0x10000>(),
);
/// The steps of commands 0, 1 and 2 (`PVT_CMD0` to `PVT_CMD2`).
const STEPS: (U32<11>, U32<11>, U32<11>) = (
    U32::constant::<0x24>(),
    U32::constant::<0x5>(),
    U32::constant::<0x427>(),
);
/// The loop's period, the field's whole code (`PVT_TARGET`).
const PERIOD: u16 = 0xffff;
/// The charge pump's channel code and drive (`PVT_PUMP_CHANNEL_CODE`, `PVT_PUMP_DRV`), and
/// the monitors it listens to, monitor 22 alone (`PVT_PUMP_BITMAP`).
const PUMP: (U32<5>, U32<4>, u32) = (U32::constant::<1>(), U32::constant::<0>(), 1 << 22);

/// How far the loop keeps the LP system's code from the harts': what its commands carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoopDistance {
    /// The commands' flag: the distance is below zero.
    negative: bool,
    /// The distance, in codes.
    codes: U32<5>,
}

impl LoopDistance {
    /// The loop's distance for a chip whose maker measured that the LP system's code lies `measured` codes from the harts': eight codes less,
    /// and no further than minus fifteen, the most that the commands' four bits carry.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`get_lp_hp_gap`).
    pub const fn of(measured: SignMagnitude<4>) -> Self {
        let codes = measured.value().saturating_sub(8);
        let codes = if codes < -15 { -15 } else { codes };
        Self {
            negative: codes < 0,
            // At most 15 either way: all of it lies in the field.
            codes: U32::field::<0>(codes.unsigned_abs()),
        }
    }
}

/// The voltage monitor.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct VoltageMonitor<P: Placement> {
    part: Loop<P>,
}

impl<P: Placement> VoltageMonitor<P> {
    /// The device over its division.
    pub const fn new(part: Loop<P>) -> Self {
        Self { part }
    }

    /// Open the monitors' clock and let monitor 0 count.
    ///
    /// The monitor's enable is set for good: [`Self::close`] leaves it, for the vendor
    /// warns that clearing and setting it again can stick the count at 0xff.
    pub fn open(&mut self) {
        self.part.modify_clk_cfg(|w| {
            w.set_monitor_clk_pvt_en();
        });
        self.part.modify_comb_pd_site2_unit0_vt1_conf1(|w| {
            w.set_monitor_en_vt1_pd_site2_unit0();
        });
    }

    /// Close the monitors' clock. Monitor 0 stays enabled: see [`Self::open`].
    pub fn close(&mut self) {
        self.part.modify_clk_cfg(|w| {
            w.clear_monitor_clk_pvt_en();
        });
    }

    /// Set the loop up with its timer stopped: the edge, the two limits, the channels with
    /// their filters, the commands with `distance` in each, and the period.
    pub fn set_up_loop(&mut self, distance: LoopDistance) {
        self.stop_loop();
        self.part.modify_comb_pd_site2_unit0_vt1_conf2(|w| {
            w.set_monitor_edg_mod_vt1_pd_site2_unit0(EDGE);
        });
        self.part.modify_comb_pd_site2_unit0_vt1_conf1(|w| {
            w.set_delay_limit_vt1_pd_site2_unit0(UPPER_LIMIT.0);
        });
        self.part.modify_comb_pd_site2_unit1_vt1_conf1(|w| {
            w.set_delay_limit_vt1_pd_site2_unit1(LOWER_LIMIT.0);
        });
        self.part.modify_dbias_channel_sel0(|w| {
            w.set_dbias_channel0_sel(CHANNELS.0)
                .set_dbias_channel1_sel(CHANNELS.1);
        });
        self.part.modify_dbias_channel0_sel(|w| {
            w.set_dbias_channel0_cfg(FILTERS.0);
        });
        self.part.modify_dbias_channel1_sel(|w| {
            w.set_dbias_channel1_cfg(FILTERS.1);
        });
        self.part.modify_dbias_channel2_sel(|w| {
            w.set_dbias_channel2_cfg(FILTERS.2);
        });
        self.part.modify_dbias_cmd0(|w| {
            w.set_dbias_cmd0_pvt(STEPS.0)
                .set_dbias_cmd0_offset_value(distance.codes)
                .assign_dbias_cmd0_offset_flag(distance.negative);
        });
        self.part.modify_dbias_cmd1(|w| {
            w.set_dbias_cmd1_pvt(STEPS.1)
                .set_dbias_cmd1_offset_value(distance.codes)
                .assign_dbias_cmd1_offset_flag(distance.negative);
        });
        self.part.modify_dbias_cmd2(|w| {
            w.set_dbias_cmd2_pvt(STEPS.2)
                .set_dbias_cmd2_offset_value(distance.codes)
                .assign_dbias_cmd2_offset_flag(distance.negative);
        });
        self.part.modify_dbias_timer(|w| {
            w.set_timer_target(PERIOD);
        });
    }

    /// Let the loop run.
    pub fn start_loop(&mut self) {
        self.part.modify_dbias_timer(|w| {
            w.set_timer_en();
        });
    }

    /// Stop the loop: its codes stay as they are.
    pub fn stop_loop(&mut self) {
        self.part.modify_dbias_timer(|w| {
            w.clear_timer_en();
        });
    }

    /// Set the charge pump up: its limit, its channel, the monitor it listens to and its
    /// drive.
    pub fn set_up_pump(&mut self) {
        self.part.modify_comb_pd_site2_unit2_vt1_conf1(|w| {
            w.set_delay_limit_vt1_pd_site2_unit2(PUMP_LIMIT.0);
        });
        self.part.modify_pmup_channel_cfg(|w| {
            w.set_pump_channel_code0(PUMP.0);
        });
        self.part.modify_pmup_bitmap_low0(|w| {
            w.set_pump_bitmap_low0(PUMP.2);
        });
        self.part.modify_pmup_drv_cfg(|w| {
            w.set_pump_drv0(PUMP.1);
        });
    }

    /// Power the charge pump.
    pub fn start_pump(&mut self) {
        self.part.modify_pmup_drv_cfg(|w| {
            w.set_pump_en();
        });
    }

    /// Take the charge pump's power.
    pub fn stop_pump(&mut self) {
        self.part.modify_pmup_drv_cfg(|w| {
            w.clear_pump_en();
        });
    }

    /// The delay cells that monitor 0 counted last, for a diagnostic record. Writes
    /// nothing.
    pub fn count(&self) -> DelayCells {
        DelayCells(
            self.part
                .read_comb_pd_site2_unit0_vt1_conf1()
                .delay_num_o_vt1_pd_site2_unit0(),
        )
    }
}
