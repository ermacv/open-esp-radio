//! The probes' read-only observers of the fields a calibration changes and
//! writes back: each reads its own word and writes nothing.

use core::cell::Cell;

use oer_portable_machine_model::{Answers, Direction, JournalLog, Read, Write};

use crate::radio::phy::registers::journal::{RadioMemories, with_hardware};
use crate::radio::phy::{front_end_baseband, receive_dc_offset};
use oer_soc_espressif_esp32s31_testing_models::regions;

/// What the three observers read over a journal that answers every bit set
/// in the fe word at `offset` alone, every other word clear; and whether
/// anything was written.
fn observed_with_ones_at(offset: usize) -> ((u32, (u8, u8), u32), bool) {
    let answers = move |read: &Read| {
        if read.region == regions::fe::REGION
            && Some(read.offset) == oer_portable_values_address_space::Offset::of_usize(offset)
        {
            u32::MAX
        } else {
            0
        }
    };
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let observed = with_hardware(&log, memories, |hardware| {
        let tone = front_end_baseband(hardware).read_tone_path_0_control();
        (
            receive_dc_offset(hardware).observe_control().get(),
            front_end_baseband(hardware).observe_txdc_power_detector(),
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
    use oer_ip_espressif_fe_block::registers as fe;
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

/// FE's word at `offset`, its bits all read set until it is written; every
/// other word as written.
struct OnesUntilWritten {
    offset: usize,
    written: Cell<bool>,
}

impl Answers for OnesUntilWritten {
    fn written(&self, write: &Write) {
        if write.region == regions::fe::REGION
            && Some(write.offset)
                == oer_portable_values_address_space::Offset::of_usize(self.offset)
        {
            self.written.set(true);
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        if read.region == regions::fe::REGION
            && Some(read.offset) == oer_portable_values_address_space::Offset::of_usize(self.offset)
            && !self.written.get()
        {
            u32::MAX
        } else {
            read.written()
        }
    }
}

/// The observer reads what the set-up's clear and the take-down's write
/// leave, each from a word whose bits all read set until it is written.
#[test]
fn the_rx_dco_observer_reads_what_the_set_up_and_the_take_down_write() {
    use oer_ip_espressif_fe_block::registers as fe;
    for take_down in [false, true] {
        let mut log = JournalLog::new(OnesUntilWritten {
            offset: fe::control::OFFSET,
            written: Cell::new(false),
        });
        let memories = RadioMemories::new(&mut log, 0);
        let read = with_hardware(&log, memories, |hardware| {
            let before = receive_dc_offset(hardware).observe_control().get();
            if take_down {
                receive_dc_offset(hardware).leave_control();
            } else {
                receive_dc_offset(hardware).clear_control();
            }
            (before, receive_dc_offset(hardware).observe_control().get())
        })
        .expect("each memory holds its block's window");
        assert_eq!(read, (3, 0), "take-down: {take_down}");
    }
}

/// The view keeps every entry but the word's reads, each at its index;
/// the word's write and another word's read stay.
#[test]
fn the_view_leaves_out_the_tone_word_s_reads_alone() {
    use oer_ip_espressif_fe_block::tones::{Attenuation, Selector};
    use oer_portable_machine_model::{AsWritten, Entry};
    use oer_soc_espressif_esp32s31_testing_models::phy::baseband::without_tone_word_reads;
    let mut log = JournalLog::<AsWritten, u8>::marked(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    with_hardware(log, memories, |hardware| {
        let word = front_end_baseband(hardware).read_tone_control();
        log.mark(1);
        front_end_baseband(hardware).configure_power_control_tone(
            Selector::new(oer_portable_values_bounded::bits::U32::constant::<0x80>()),
            Attenuation::from_quarters(0x30),
        );
        front_end_baseband(hardware).write_back_tone_control(word);
        let _other = front_end_baseband(hardware).observe_txdc_power_detector();
    })
    .expect("each memory holds its block's window");
    let entries = log.entries();
    let view = without_tone_word_reads(&entries);
    let left: std::vec::Vec<usize> = (0..entries.len())
        .filter(|at| !view.iter().any(|(kept, _)| kept.get() == *at))
        .collect();
    // The capture's read, the tone's read of the word before its
    // write, and the write back's own.
    assert_eq!(left, [0, 14, 18], "{entries:?}");
    assert!(view.iter().all(|(at, entry)| entries[at.get()] == *entry));
    assert!(view.iter().any(|(_, entry)| *entry == Entry::Mark(1)));
    assert_eq!(view.len() + left.len(), entries.len());
    // A read at the word's offset in another region is another
    // word's: it stays.
    let Entry::Access(read) = entries[0] else {
        panic!("the capture's read first: {entries:?}");
    };
    let elsewhere = [Entry::<u8>::Access(oer_portable_machine_model::Access {
        region: oer_soc_espressif_esp32s31_testing_models::regions::wifi_bb::REGION,
        ..read
    })];
    assert_eq!(
        without_tone_word_reads(&elsewhere),
        [(oer_portable_machine_model::EntryIndex::new(0), elsewhere[0])]
    );
}
