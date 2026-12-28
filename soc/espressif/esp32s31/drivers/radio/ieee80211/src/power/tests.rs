//! The power bank's opening over the HAL's own registers, placed on a journal.

extern crate std;

use oer_portable_machine_model::{Access, AsWritten, Direction, JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{
    MacParts, with_mac_parts,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use std::vec::Vec;

use super::*;
use crate::Masked;

type Log = JournalLog<AsWritten, Unmarked>;

/// `body` over the parts of a MAC on a fresh journal whose words are `fill`.
fn over(fill: u32, body: impl for<'l> FnOnce(&'l Log, MacParts<'l, AsWritten, Unmarked>)) {
    let mut log = Log::new(AsWritten);
    let memories = RadioMemories::new(&mut log, fill);
    let log = &log;
    with_mac_parts(log, memories, |parts| body(log, parts))
        .expect("each memory holds its block's window");
}

/// The writes `log` holds from access `from` on.
fn writes(log: &Log, from: usize) -> Vec<Access> {
    let made = log.accesses().split_off(from);
    made.into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The writes `body` makes.
fn writes_of(log: &Log, body: impl FnOnce()) -> Vec<Access> {
    let from = log.accesses().len();
    body();
    writes(log, from)
}

/// The bank opens masked first, then without what an earlier one
/// latched, then with its own event: an old cause is not taken for a new one.
#[test]
fn the_bank_opens_without_what_was_latched() {
    over(0, |log, parts| {
        let MacParts { mut access, .. } = parts;
        let power = access.power_interrupts();
        let mut steps = writes_of(log, || power.mask_all_power_interrupts());
        steps.extend(writes_of(log, || power.clear_standing_power_interrupts()));
        steps.extend(writes_of(log, || power.enable_station_tbtt_interrupt()));
        let from = log.accesses().len();
        let mut bank = PowerBank::of(&mut access);
        let open = Masked::take(&mut bank).publish(PowerEvents::StationTbtt);
        assert_eq!(writes(log, from), steps);
        drop(open);
    });
}

/// The order of an opening: the bank masked, then one sample of what stands,
/// then that sample alone cleared, then the run's own event enabled.
#[test]
fn an_opening_clears_what_it_sampled_after_the_mask() {
    over(0x5a5a_5a5a, |log, parts| {
        let MacParts { mut access, .. } = parts;
        let mut bank = PowerBank::of(&mut access);
        let masked = Masked::take(&mut bank);
        let from = log.accesses().len();
        let open = masked.publish(PowerEvents::StationTbtt);
        let made = log.accesses().split_off(from);
        let [_, mask, sample, clear, _, enable] = made.as_slice() else {
            panic!("the mask, the sample, its clear and the enable: {made:?}");
        };
        assert_eq!((mask.direction, mask.value), (Direction::Write, 0));
        assert_eq!(sample.direction, Direction::Read);
        assert_ne!(sample.offset, mask.offset);
        assert_eq!(
            (clear.direction, clear.value),
            (Direction::Write, sample.value)
        );
        assert_eq!(enable.offset, mask.offset);
        assert_ne!(enable.value, 0);
        drop(open);
    });
}
