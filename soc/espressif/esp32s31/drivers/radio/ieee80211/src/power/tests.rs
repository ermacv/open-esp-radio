//! The power bank's opening over the HAL's own registers, placed on a journal.

extern crate std;

use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{
    MacParts, with_mac_parts,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use std::vec::Vec;

use super::*;
use crate::Masked;

type Log = JournalLog<FromFacts, Unmarked>;

/// `body` over the parts of a MAC on a fresh journal whose words are `fill`.
fn over(fill: u32, body: impl for<'l> FnOnce(&'l Log, MacParts<'l, FromFacts, Unmarked>)) {
    let log = Log::new(FromFacts);
    log.fill(fill);
    let log = &log;
    with_mac_parts(log, |parts| body(log, parts));
}

/// The bank opens masked first, then without what stood in it, by the one sample that found it, then with its own
/// event: an old cause is not taken for a new one. Over a bank where nothing stands and over one with causes left.
#[test]
fn the_bank_opens_without_what_was_latched() {
    for fill in [0, 0x5a5a_5a5a] {
        let mut steps = Vec::new();
        over(fill, |log, MacParts { mut access, .. }| {
            let mut power = access.power_interrupts();
            power.mask_all_power_interrupts();
            power.clear_standing_power_interrupts();
            power.enable_station_tbtt_interrupt();
            steps = log.accesses();
        });
        over(fill, |log, MacParts { mut access, .. }| {
            let mut bank = PowerBank::of(&mut access);
            let open = Masked::take(&mut bank).publish(PowerEvents::StationTbtt);
            assert_eq!(log.accesses(), steps, "over {fill:#x}");
            drop(open);
        });
    }
}
