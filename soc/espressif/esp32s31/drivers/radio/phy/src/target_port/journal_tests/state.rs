//! The whole state a run leaves on the journal, every word and every analog register, and the
//! comparison of two such states by value.

use std::vec::Vec;

use oer_portable_machine_model::{Answers, JournalLog, Region};
use oer_soc_espressif_esp32s31_hal::analog_i2c::Address;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::{phy::devices::PhyDevices, regions};

use super::SdmStable;

/// Devices that say which analog registers were written, each with its last byte.
pub(super) trait WrittenBytes {
    fn written_bytes(&self) -> Vec<(Address, u8)>;
}

impl WrittenBytes for PhyDevices<FromFacts> {
    fn written_bytes(&self) -> Vec<(Address, u8)> {
        self.analog.space().written_bytes()
    }
}

impl WrittenBytes for PhyDevices<FromFacts, SdmStable> {
    fn written_bytes(&self) -> Vec<(Address, u8)> {
        self.analog.space().0.written_bytes()
    }
}

/// The run on `log` left what `again` writes: `again` run once more changes no word and no analog
/// register. So a level's end is held by its values: an end left out, or written with the other
/// value, leaves a word that `again` changes.
pub(super) fn leaves<A: Answers + WrittenBytes, R>(log: &JournalLog<A>, again: impl FnOnce() -> R) {
    let before = every(log);
    again();
    assert_eq!(parted(&before, &every(log)), [""; 0]);
}

/// Every word of the journal's memories, and every analog register written behind the bus with its
/// last byte.
pub(super) struct Every {
    words: Vec<(Region, Vec<u32>)>,
    analog: Vec<(Address, u8)>,
}

pub(super) fn every<A: Answers + WrittenBytes>(log: &JournalLog<A>) -> Every {
    Every {
        words: log.memories(),
        analog: log.answers().written_bytes(),
    }
}

/// Where `after` is not `before`: each word by its block's name and its offset, and each analog
/// register, with both values. The words of [`LAST_COMMAND`] are left out.
pub(super) fn parted(before: &Every, after: &Every) -> Vec<std::string::String> {
    let mut parted = Vec::new();
    let regions = |of: &Every| {
        of.words
            .iter()
            .map(|(region, _)| *region)
            .collect::<Vec<_>>()
    };
    assert_eq!(regions(before), regions(after), "the same memories");
    for ((region, one), (_, two)) in before.words.iter().zip(&after.words) {
        for (index, (one, two)) in one.iter().zip(two).enumerate() {
            if one != two && !LAST_COMMAND.contains(&(*region, index * 4)) {
                parted.push(std::format!(
                    "{}+{:#05x} {one:#010x} -> {two:#010x}",
                    region.name(),
                    index * 4
                ));
            }
        }
    }
    let byte = |of: &Every, address: Address| {
        of.analog
            .iter()
            .find(|(at, _)| *at == address)
            .map(|(_, byte)| *byte)
    };
    for (address, two) in &after.analog {
        let one = byte(before, *address);
        if one != Some(*two) {
            parted.push(std::format!("{address:?} {one:?} -> {two:#04x}"));
        }
    }
    parted
}

/// The words that hold the last command given and no state of the radio, by their block and their
/// offset: whoever gave it last changes them, and nothing reads them but the end of that command.
const LAST_COMMAND: [(Region, usize); 5] = [
    // The analog bus's two hosts, and the read's route that goes before a command of either.
    (regions::i2c_ana_mst::REGION, 0x000),
    (regions::i2c_ana_mst::REGION, 0x004),
    (regions::i2c_ana_mst::REGION, 0x01c),
    // PBUS's force test.
    (regions::fe::REGION, 0x884),
    // The TX DC measurement's start and its comparators.
    (regions::fe::REGION, 0x418),
];
