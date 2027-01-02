//! The atoms over host memory from the block's base.

use super::registers::{
    self, Loop, clk_cfg, comb_pd_site2_unit0_vt1_conf1, comb_pd_site2_unit0_vt1_conf2,
    comb_pd_site2_unit1_vt1_conf1, comb_pd_site2_unit2_vt1_conf1, dbias_channel_sel0,
    dbias_channel0_sel, dbias_channel1_sel, dbias_channel2_sel, dbias_cmd0, dbias_cmd1, dbias_cmd2,
    dbias_timer, pmup_bitmap_low0, pmup_channel_cfg, pmup_drv_cfg,
};
use super::{LoopDistance, VoltageMonitor};
use oer_portable_values_bounded::{SignMagnitude, bits::U32};
use std::{vec, vec::Vec};

/// The tests' instance of the block.
struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = registers::SIZE;
}

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; registers::SIZE.div_ceil(4)]
}

/// The two boards' distances as they are burnt, the vendor's commands for them as his
/// program leaves them, and the ends.
///
/// SOURCE: HW_S31_VOLTAGE_MONITOR_20261224 (the flag with 14 and with 13).
#[test]
fn the_loop_s_distance_is_eight_codes_less_than_the_measured_one_and_held_at_minus_fifteen() {
    for (negative, codes, flag, loop_codes) in [
        (true, 6, true, 14),
        (true, 5, true, 13),
        (true, 7, true, 15),
        (true, 8, true, 15),
        (true, 15, true, 15),
        (false, 0, true, 8),
        (false, 7, true, 1),
        (false, 8, false, 0),
        (false, 15, false, 7),
    ] {
        let codes = U32::new(codes).unwrap();
        let distance = LoopDistance::of(if negative {
            SignMagnitude::Minus(codes)
        } else {
            SignMagnitude::Plus(codes)
        });
        assert_eq!(
            (distance.negative, distance.codes.get()),
            (flag, loop_codes),
            "{negative} {codes:?}"
        );
    }
}

/// The words of the vendor's program on s31-b, read by the debugger with the loop
/// running, over the block's reset values.
///
/// SOURCE: HW_S31_VOLTAGE_MONITOR_20261224, `evidence/748/voltage/vendor-s31-b.log`.
#[test]
fn a_block_set_up_and_running_has_the_words_of_the_vendor_s_program() {
    let mut words = oer_portable_machine_model::Region::of::<Unit>()
        .words()
        .map(|offset| oer_ip_espressif_testing_words::PVT.at_reset(offset))
        .collect::<Vec<_>>();
    let mut monitor = VoltageMonitor::new(Loop::host(&mut words).expect("holds the block"));
    monitor.open();
    monitor.set_up_loop(LoopDistance::of(SignMagnitude::Minus(U32::constant::<6>())));
    monitor.start_loop();
    monitor.set_up_pump();
    monitor.start_pump();
    drop(monitor);
    for (name, offset, vendor) in [
        ("CLK_CFG", clk_cfg::OFFSET, 0x0000_0100),
        ("SEL0", dbias_channel_sel0::OFFSET, 0x4296_0400),
        ("channel 0", dbias_channel0_sel::OFFSET, 0x0001_1fff),
        ("channel 1", dbias_channel1_sel::OFFSET, 0x0001_7fff),
        ("channel 2", dbias_channel2_sel::OFFSET, 0x0001_0000),
        ("command 0", dbias_cmd0::OFFSET, 0x0001_7024),
        ("command 1", dbias_cmd1::OFFSET, 0x0001_7005),
        ("command 2", dbias_cmd2::OFFSET, 0x0001_7427),
        ("the timer", dbias_timer::OFFSET, 0xffff_a000),
        // Without the count and its flag, which the hardware writes.
        (
            "monitor 0",
            comb_pd_site2_unit0_vt1_conf1::OFFSET,
            0x0000_025d,
        ),
        (
            "monitor 1",
            comb_pd_site2_unit1_vt1_conf1::OFFSET,
            0x0000_0234,
        ),
        (
            "monitor 2",
            comb_pd_site2_unit2_vt1_conf1::OFFSET,
            0x0000_0218,
        ),
        (
            "the edge",
            comb_pd_site2_unit0_vt1_conf2::OFFSET,
            0x0000_0001,
        ),
        ("the pump", pmup_drv_cfg::OFFSET, 0x0000_0300),
        ("the pump's channel", pmup_channel_cfg::OFFSET, 0x0800_0000),
        ("the pump's monitors", pmup_bitmap_low0::OFFSET, 0x0040_0000),
    ] {
        assert_eq!(words[offset / 4], vendor, "{name}");
    }
}

#[test]
fn a_stopped_block_leaves_the_monitor_s_enable_alone() {
    let mut words = memory(0);
    let mut monitor = VoltageMonitor::new(Loop::host(&mut words).expect("holds the block"));
    monitor.open();
    monitor.start_loop();
    monitor.start_pump();
    monitor.stop_pump();
    monitor.stop_loop();
    monitor.close();
    drop(monitor);
    let set: Vec<(usize, u32)> = words
        .iter()
        .enumerate()
        .filter(|(_, word)| **word != 0)
        .map(|(index, word)| (index * 4, *word))
        .collect();
    assert_eq!(
        set,
        [(
            comb_pd_site2_unit0_vt1_conf1::OFFSET,
            comb_pd_site2_unit0_vt1_conf1::MONITOR_EN_VT1_PD_SITE2_UNIT0_MASK
        )]
    );
}

#[test]
fn the_count_is_the_field_the_hardware_writes() {
    let mut words = memory(0);
    // The vendor's program on s31-b: 148.
    words[comb_pd_site2_unit0_vt1_conf1::OFFSET / 4] = 0xca00_025d;
    let monitor = VoltageMonitor::new(Loop::host(&mut words).expect("holds the block"));
    assert_eq!(monitor.count().get(), 148);
}
