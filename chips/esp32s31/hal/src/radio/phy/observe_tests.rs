//! The probes' read-only observers of the restore slot's fields: each reads
//! its own word and writes nothing.

use oer_portable_mmio::journal::{Direction, JournalLog, Read};

use crate::radio::phy::registers::journal::{RadioMemories, with_hardware};
use crate::radio::phy::{baseband, rx_dco};

/// What the three observers read over a journal that answers every bit set
/// in the fe word at `offset` alone, every other word clear; and whether
/// anything was written.
fn observed_with_ones_at(offset: usize) -> ((u32, (u8, u8), u32), bool) {
    let answers = move |read: &Read<'_>| {
        if read.block == "fe" && read.offset == offset {
            u32::MAX
        } else {
            0
        }
    };
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let observed = with_hardware(&log, memories, |hardware| {
        let tone = baseband::observe_tone_path_0_control(&*hardware);
        (
            rx_dco::observe_control(&*hardware).get(),
            baseband::observe_tx_dc_pwdet(&*hardware),
            u32::from(tone.bits_28_31_opaque()) + u32::from(tone.selector_high()),
        )
    })
    .expect("each memory holds its block's window");
    let wrote = log
        .accesses()
        .iter()
        .any(|access| access.direction == Direction::Write);
    (observed, wrote)
}

#[test]
fn each_observer_reads_its_own_word_and_writes_nothing() {
    use oer_chips_esp32s31_pac::fe;
    // The RX DCO control's word: its two bits, nothing else.
    assert_eq!(
        observed_with_ones_at(fe::control::OFFSET),
        ((3, (0, 0), 0), false)
    );
    // TX-DC PWDET's two words: each its own byte.
    assert_eq!(
        observed_with_ones_at(fe::power_detector_table_1::OFFSET),
        ((0, (0xff, 0), 0), false)
    );
    assert_eq!(
        observed_with_ones_at(fe::power_detector_control::OFFSET),
        ((0, (0, 0xff), 0), false)
    );
    // The first tone path's control: its fields, the high nibble and the
    // selector's byte among them.
    assert_eq!(
        observed_with_ones_at(fe::tone_path_0_control::OFFSET),
        ((0, (0, 0), 0xf + 0xff), false)
    );
}

#[test]
fn the_rx_dco_observer_reads_what_the_take_down_writes_back() {
    let mut log = JournalLog::new(oer_portable_mmio::journal::AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let read = with_hardware(&log, memories, |hardware| {
        [0, 1, 2, 3].map(|value| {
            rx_dco::write_back_control(hardware, rx_dco::RxDcoControlField::for_host_test(value));
            rx_dco::observe_control(&*hardware).get()
        })
    })
    .expect("each memory holds its block's window");
    assert_eq!(read, [0, 1, 2, 3]);
}
