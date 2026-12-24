//! The atoms over host memory from the block's base.

use super::{LoopDistance, VoltageMonitor};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_knowledge::supply::CodeDistance;
use oer_soc_espressif_esp32s31_pac::{instances, pvt::PvtLoop};
use std::{vec, vec::Vec};

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::pvt::SIZE.div_ceil(4)]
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
            CodeDistance::Minus(codes)
        } else {
            CodeDistance::Plus(codes)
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
    let mut words = memory(0);
    for (offset, reset) in [(0x28, 0x100), (0x34, 0x8102_0400), (0x64, 0x7fff_a000)] {
        words[offset / 4] = reset;
    }
    for offset in [0xd8, 0xdc, 0xe0] {
        words[offset / 4] = 0x50;
    }
    let mut monitor = VoltageMonitor::new(PvtLoop::host(&mut words).expect("holds the block"));
    monitor.open();
    monitor.set_up_loop(LoopDistance::of(CodeDistance::Minus(U32::constant::<6>())));
    monitor.start_loop();
    monitor.set_up_pump();
    monitor.start_pump();
    drop(monitor);
    for (name, offset, vendor) in [
        ("CLK_CFG", 0x30, 0x0000_0100),
        ("SEL0", 0x34, 0x4296_0400),
        ("channel 0", 0x3c, 0x0001_1fff),
        ("channel 1", 0x40, 0x0001_7fff),
        ("channel 2", 0x44, 0x0001_0000),
        ("command 0", 0x50, 0x0001_7024),
        ("command 1", 0x54, 0x0001_7005),
        ("command 2", 0x58, 0x0001_7427),
        ("the timer", 0x64, 0xffff_a000),
        // Without the count and its flag, which the hardware writes.
        ("monitor 0", 0xd8, 0x0000_025d),
        ("monitor 1", 0xdc, 0x0000_0234),
        ("monitor 2", 0xe0, 0x0000_0218),
        ("the edge", 0x198, 0x0000_0001),
        ("the pump", 0x28, 0x0000_0300),
        ("the pump's channel", 0x2c, 0x0800_0000),
        ("the pump's monitors", 0x14, 0x0040_0000),
    ] {
        assert_eq!(words[offset / 4], vendor, "{name}");
    }
}

#[test]
fn a_stopped_block_leaves_the_monitor_s_enable_alone() {
    let mut words = memory(0);
    let mut monitor = VoltageMonitor::new(PvtLoop::host(&mut words).expect("holds the block"));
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
    assert_eq!(set, [(0xd8, 1)]);
}

#[test]
fn the_count_is_the_field_the_hardware_writes() {
    let mut words = memory(0);
    // The vendor's program on s31-b: 148.
    words[0xd8 / 4] = 0xca00_025d;
    let monitor = VoltageMonitor::new(PvtLoop::host(&mut words).expect("holds the block"));
    assert_eq!(monitor.count().get(), 148);
}
